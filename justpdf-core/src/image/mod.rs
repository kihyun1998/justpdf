use crate::color::{Color, ColorSpace};
use crate::error::{JustPdfError, Result};
use crate::object::{PdfDict, PdfObject};
use crate::parser::PdfDocument;
use crate::stream;
use crate::stream::ccitt::CcittParams;
use crate::stream::{ChainLimit, DecodeLimit, dct};

/// Information about a PDF image XObject.
#[derive(Debug, Clone)]
pub struct ImageInfo {
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Bits per component: 1 for an image mask, 8 when `/BitsPerComponent`
    /// is absent or 0, else its value (`u32::MAX` for a negative one).
    /// `decode_image` refuses a value outside 1..=16, except for JPX.
    pub bits_per_component: u32,
    /// Color space name.
    pub color_space: Vec<u8>,
    /// Number of color components.
    pub num_components: u32,
    /// Filter used to encode the image data.
    pub filter: Option<Vec<u8>>,
    /// Whether this is an image mask.
    pub is_mask: bool,
    /// Whether there is a soft mask.
    pub has_smask: bool,
}

/// Extract image info from an image XObject dictionary, whose entries may be
/// references into `doc`. `None` where `/Width` or `/Height` is missing.
pub fn image_info(dict: &PdfDict, doc: &PdfDocument) -> Option<ImageInfo> {
    let entry = |key: &[u8]| resolved_without_data(dict.get(key), doc);
    let width = entry(b"Width").as_i64()? as u32;
    let height = entry(b"Height").as_i64()? as u32;

    let is_mask = entry(b"ImageMask").as_bool().unwrap_or(false);

    let bits_per_component = if is_mask {
        1
    } else {
        match entry(b"BitsPerComponent").as_i64() {
            None | Some(0) => 8,
            Some(bits) => u32::try_from(bits).unwrap_or(u32::MAX),
        }
    };

    let color_space = color_space_name(dict, doc).unwrap_or_else(|| {
        let default: &[u8] = if is_mask { b"DeviceGray" } else { b"DeviceRGB" };
        default.to_vec()
    });

    let num_components = named_components(&color_space).unwrap_or(3);

    let last_filter = match entry(b"Filter") {
        PdfObject::Array(filters) => resolved_without_data(filters.last(), doc),
        filter => filter,
    };
    let filter = last_filter.as_name().map(<[u8]>::to_vec);

    let has_smask = dict.get(b"SMask").is_some();

    Some(ImageInfo {
        width,
        height,
        bits_per_component,
        color_space,
        num_components,
        filter,
        is_mask,
        has_smask,
    })
}

/// Decoded image data with metadata.
#[derive(Debug, Clone)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    /// Number of color components.
    pub components: u32,
    /// Bits per component.
    pub bpc: u32,
    /// Raw pixel data (decoded).
    pub data: Vec<u8>,
    /// The image format the data came from.
    pub source_format: ImageFormat,
    /// The image's colour space, resolved; the samples are in it.
    pub color_space: ColorSpace,
    /// The image's `/Decode` array, when given, up to two values per component.
    /// `None` for a JPX image that is not an image mask, whose `/Decode` is
    /// ignored (ISO 32000-1 §7.4.9).
    pub decode: Option<Vec<f64>>,
    /// The opacity the image's own data holds, one byte per pixel: the opacity
    /// channel of a JPX image whose `/SMaskInData` is not 0 (ISO 32000-1
    /// §11.6.5.3). It is not among `components` or `data`.
    pub soft_mask: Option<Vec<u8>>,
}

impl DecodedImage {
    /// The image as 8-bit RGB, `width × height × 3` bytes. Samples are
    /// unpacked by `bpc` (1, 2, 4, 8 or 16, each row starting on a byte
    /// boundary), mapped through `/Decode` (ISO 32000-2 §8.9.5.2), and
    /// converted from the colour space. A colour space whose component count
    /// differs from the buffer's is replaced by the device space with that
    /// many components. Missing samples read as 0.
    pub fn to_rgb8(&self) -> Vec<u8> {
        let (w, h) = (self.width as usize, self.height as usize);
        let n = self.components.max(1) as usize;
        let mut out = vec![0u8; w * h * 3];
        let space = self.sample_space(n);

        if self.bpc == 8 && self.decode.is_none() {
            let pixels = (w * h).min(self.data.len() / n);
            match (&space, n) {
                (ColorSpace::DeviceGray, 1) => {
                    for (px, &g) in out.chunks_exact_mut(3).zip(&self.data[..pixels]) {
                        px.copy_from_slice(&[g, g, g]);
                    }
                    return out;
                }
                (ColorSpace::DeviceRGB, 3) => {
                    out[..pixels * 3].copy_from_slice(&self.data[..pixels * 3]);
                    return out;
                }
                (ColorSpace::DeviceCMYK, 4) => {
                    for (px, cmyk) in out.chunks_exact_mut(3).zip(self.data.chunks_exact(4)) {
                        let [c, m, y, k] =
                            [cmyk[0], cmyk[1], cmyk[2], cmyk[3]].map(|v| v as f64 / 255.0);
                        px.copy_from_slice(&[
                            ((1.0 - c) * (1.0 - k) * 255.0) as u8,
                            ((1.0 - m) * (1.0 - k) * 255.0) as u8,
                            ((1.0 - y) * (1.0 - k) * 255.0) as u8,
                        ]);
                    }
                    return out;
                }
                _ => {}
            }
        }

        let bpc = self.bpc.clamp(1, 16);
        let max = ((1u32 << bpc) - 1) as f64;
        let decode = self.decode_ranges(&space, n, max);
        let decoded =
            |c: usize, raw: f64| decode[2 * c] + raw * (decode[2 * c + 1] - decode[2 * c]) / max;
        let to_rgb = |components: &[f64]| -> [u8; 3] {
            let rgb = match (&space, components) {
                (ColorSpace::DeviceGray, &[g]) => [g, g, g],
                (ColorSpace::DeviceRGB, &[r, g, b]) => [r, g, b],
                (ColorSpace::DeviceCMYK, &[c, m, y, k]) => crate::color::cmyk_to_rgb(c, m, y, k),
                _ => Color {
                    components: components.to_vec(),
                }
                .to_rgb(&space),
            };
            rgb.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8)
        };
        let row_bytes = (w * n * bpc as usize).div_ceil(8);

        // One component of at most 8 bits: one conversion per sample value.
        if n == 1 && bpc <= 8 {
            let table: Vec<[u8; 3]> = (0..=max as u32)
                .map(|v| to_rgb(&[decoded(0, v as f64)]))
                .collect();
            for y in 0..h {
                let row = y * row_bytes;
                for x in 0..w {
                    let v = if bpc == 8 {
                        self.data.get(row + x).copied().unwrap_or(0) as u32
                    } else {
                        read_sample(&self.data, row * 8 + x * bpc as usize, bpc)
                    };
                    out[(y * w + x) * 3..][..3].copy_from_slice(&table[v as usize]);
                }
            }
            return out;
        }

        // Each component's decoded value per raw sample, for at most 8 bits.
        let tables: Option<Vec<Vec<f64>>> = (bpc <= 8).then(|| {
            (0..n)
                .map(|c| (0..=max as u32).map(|v| decoded(c, v as f64)).collect())
                .collect()
        });
        let mut components = vec![0.0; n];
        for y in 0..h {
            let row = y * row_bytes;
            for x in 0..w {
                for (c, value) in components.iter_mut().enumerate() {
                    let raw = if bpc == 8 {
                        self.data.get(row + x * n + c).copied().unwrap_or(0) as u32
                    } else {
                        read_sample(&self.data, row * 8 + (x * n + c) * bpc as usize, bpc)
                    };
                    *value = match &tables {
                        Some(t) => t[c][raw as usize],
                        None => decoded(c, raw as f64),
                    };
                }
                out[(y * w + x) * 3..][..3].copy_from_slice(&to_rgb(&components));
            }
        }
        out
    }

    /// Whether the samples are gray already: one component in a gray space
    /// (DeviceGray, CalGray, or ICCBased standing in for one).
    pub fn is_gray(&self) -> bool {
        let n = self.components.max(1) as usize;
        matches!(
            self.sample_space(n),
            ColorSpace::DeviceGray | ColorSpace::CalGray { .. }
        )
    }

    /// The space the samples convert from: the colour space (through its
    /// substitute for ICCBased), or the device space with `n` components
    /// when the counts differ.
    pub(crate) fn sample_space(&self, n: usize) -> ColorSpace {
        let space = self
            .color_space
            .substitute()
            .unwrap_or_else(|| self.color_space.clone());
        if space.num_components() == n {
            return space;
        }
        match n {
            1 => ColorSpace::DeviceGray,
            4 => ColorSpace::DeviceCMYK,
            _ => ColorSpace::DeviceRGB,
        }
    }

    /// `/Decode` as `[min, max]` per component, else the default: `[0, max]`
    /// for an Indexed index, `[0, 100]` and its `/Range` for Lab, `[0, 1]`
    /// otherwise.
    pub(crate) fn decode_ranges(&self, space: &ColorSpace, n: usize, max: f64) -> Vec<f64> {
        match &self.decode {
            Some(d) if d.len() >= 2 * n => d[..2 * n].to_vec(),
            _ => match space {
                ColorSpace::Indexed { .. } => vec![0.0, max],
                ColorSpace::Lab { range, .. } => [&[0.0, 100.0], &range[..]].concat(),
                _ => [0.0, 1.0].repeat(n),
            },
        }
    }
}

/// The `bpc`-bit sample starting at bit `bit` of `data`, most significant bit
/// first; 0 past the end.
pub(crate) fn read_sample(data: &[u8], bit: usize, bpc: u32) -> u32 {
    let byte = bit / 8;
    match bpc {
        8 => data.get(byte).copied().unwrap_or(0) as u32,
        16 => {
            let hi = data.get(byte).copied().unwrap_or(0) as u32;
            let lo = data.get(byte + 1).copied().unwrap_or(0) as u32;
            (hi << 8) | lo
        }
        _ if bit % 8 + bpc as usize <= 8 => {
            let shift = 8 - bpc as usize - bit % 8;
            let mask = (1u32 << bpc) - 1;
            (data.get(byte).copied().unwrap_or(0) as u32 >> shift) & mask
        }
        _ => (bit..bit + bpc as usize).fold(0, |value, b| {
            let byte = data.get(b / 8).copied().unwrap_or(0);
            (value << 1) | ((byte >> (7 - b % 8)) & 1) as u32
        }),
    }
}

/// The original encoding format of the image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    /// Raw/uncompressed or FlateDecode.
    Raw,
    /// JPEG (DCTDecode).
    Jpeg,
    /// JPEG2000 (JPXDecode).
    Jpeg2000,
    /// JBIG2.
    Jbig2,
    /// CCITT Fax.
    CcittFax,
}

/// The byte length of a `width` × `height` image as RGBA: `None` when
/// either side is 0 or the length would exceed `i32::MAX`. `decode_image`
/// refuses an image this returns `None` for.
pub fn rgba_len(width: u32, height: u32) -> Option<usize> {
    if width == 0 || height == 0 {
        return None;
    }
    let len = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    (len <= i32::MAX as usize).then_some(len)
}

/// `StreamDecode` for an image `rgba_len` refuses.
fn check_size(width: u32, height: u32) -> Result<()> {
    match rgba_len(width, height) {
        Some(_) => Ok(()),
        None => Err(JustPdfError::StreamDecode {
            filter: "image".into(),
            detail: format!("image size {width} x {height} is empty or too large"),
        }),
    }
}

/// The most bytes one JPX decode may allocate: `i32::MAX`, the ceiling
/// `rgba_len` puts on an image's RGBA buffer.
const JPX_LIMIT: u64 = i32::MAX as u64;

/// `JPX_LIMIT` for one JBIG2 decode, its `/JBIG2Globals` included.
const JBIG2_LIMIT: usize = i32::MAX as usize;

/// `EnumCS` values of a JP2 file (ITU-T T.800 Table I.10; 12 is ITU-T T.801's,
/// named in ISO 32000-1 §7.4.9).
const JP2_CMYK: u32 = 12;
const JP2_SRGB: u32 = 16;
const JP2_GRAY: u32 = 17;
const JP2_SYCC: u32 = 18;

fn jpx_color_channels(image: &justjp2::Image) -> Option<usize> {
    match image.color.as_ref()? {
        justjp2::ColorSpec::Enumerated(JP2_GRAY) => Some(1),
        justjp2::ColorSpec::Enumerated(JP2_SRGB | JP2_SYCC) => Some(3),
        justjp2::ColorSpec::Enumerated(JP2_CMYK) => Some(4),
        justjp2::ColorSpec::Enumerated(_) => None,
        justjp2::ColorSpec::Icc(profile) => match profile.get(16..20)? {
            b"GRAY" => Some(1),
            b"RGB " | b"Lab " => Some(3),
            b"CMYK" => Some(4),
            _ => None,
        },
    }
}

/// The components of a decoded JPEG 2000 image that hold its colour, and the
/// one that holds its opacity where `/SMaskInData` says there is one. The
/// colour channels are as many as the image dictionary's colour space has
/// (`space_channels`, 0 without one) where every channel is one of its, else as
/// many as the file's own colour specification has, else as the dictionary's,
/// else 1, 3 or 4 by how many channels there are (ISO 32000-1 §7.4.9).
fn jpx_channels(
    image: &justjp2::Image,
    space_channels: usize,
    smask_in_data: i64,
) -> (Vec<usize>, Option<usize>) {
    let is_opacity = |&c: &usize| {
        matches!(
            image.components[c].channel_type,
            justjp2::ChannelType::Opacity | justjp2::ChannelType::PremultipliedOpacity
        )
    };
    let (opacity, mut color): (Vec<usize>, Vec<usize>) =
        (0..image.components.len()).partition(is_opacity);
    let declared = Some(space_channels)
        .filter(|&n| n == color.len())
        .or_else(|| jpx_color_channels(image))
        .or(Some(space_channels))
        .filter(|n| (1..=color.len()).contains(n));
    let unmarked_opacity = usize::from(smask_in_data != 0 && opacity.is_empty());
    let count = declared.unwrap_or(match color.len().saturating_sub(unmarked_opacity) {
        0..=2 => 1,
        3 => 3,
        _ => 4,
    });
    let rest = color.split_off(count.min(color.len()));
    let soft_mask = opacity
        .into_iter()
        .chain(rest)
        .next()
        .filter(|_| smask_in_data != 0);
    (color, soft_mask)
}

/// Converts 8-bit sYCC pixels to sRGB (IEC 61966-2-1 Amendment 1).
fn sycc_to_rgb(pixels: &mut [u8]) {
    for pixel in pixels.chunks_exact_mut(3) {
        let [y, cb, cr] = [pixel[0], pixel[1], pixel[2]].map(f32::from);
        let (cb, cr) = (cb - 128.0, cr - 128.0);
        let rgb = [
            y + 1.402 * cr,
            y - 0.344_136 * cb - 0.714_136 * cr,
            y + 1.772 * cb,
        ];
        pixel.copy_from_slice(&rgb.map(|v| v.round() as u8));
    }
}

/// Divides each pixel's `n` samples by its opacity, undoing a preblending with
/// a background of 0 (`/SMaskInData` 2). A pixel of opacity 0 stays.
fn undo_preblending(pixels: &mut [u8], n: usize, opacity: &[u8]) {
    for (pixel, &a) in pixels.chunks_exact_mut(n).zip(opacity) {
        if a != 0 {
            let a = u32::from(a);
            for v in pixel {
                *v = ((u32::from(*v) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

fn jpx_image(
    image: &justjp2::Image,
    space_channels: usize,
    smask_in_data: i64,
) -> Result<DecodedImage> {
    let (color, opacity) = jpx_channels(image, space_channels, smask_in_data);
    let mut data = jpx_samples(image, &color)?;
    let soft_mask = opacity.map(|c| jpx_samples(image, &[c])).transpose()?;
    let sycc = image.color == Some(justjp2::ColorSpec::Enumerated(JP2_SYCC));
    if sycc && color.len() == 3 {
        sycc_to_rgb(&mut data);
    }
    if let (Some(opacity), 2) = (&soft_mask, smask_in_data) {
        undo_preblending(&mut data, color.len(), opacity);
    }
    Ok(DecodedImage {
        width: image.width,
        height: image.height,
        components: color.len() as u32,
        bpc: 8,
        data,
        source_format: ImageFormat::Jpeg2000,
        color_space: ColorSpace::Unknown(Vec::new()),
        decode: None,
        soft_mask,
    })
}

/// The given components of a decoded JPEG 2000 image as 8-bit samples,
/// interleaved, one pixel for each point of its image area. A sub-sampled component repeats its sample
/// over the grid points it covers (ITU-T T.800 B-1), the first one also
/// over points left of or above its first sample. A signed sample is offset
/// by `2^(precision−1)`, and a sample of `precision` bits is scaled from
/// `0..=2^precision − 1` to `0..=255`, rounding. `StreamDecode` when the
/// buffer would pass `JPX_LIMIT` bytes.
fn jpx_samples(image: &justjp2::Image, channels: &[usize]) -> Result<Vec<u8>> {
    let (w, h) = (image.width as usize, image.height as usize);
    let n = channels.len();
    let len = w
        .checked_mul(h)
        .and_then(|p| p.checked_mul(n))
        .filter(|&len| len as u64 <= JPX_LIMIT)
        .ok_or_else(|| JustPdfError::StreamDecode {
            filter: "JPXDecode".into(),
            detail: format!("{} x {} pixels of {n} components is too large", w, h),
        })?;
    let mut data = vec![0u8; len];
    for (c, comp) in channels.iter().map(|&c| &image.components[c]).enumerate() {
        let index = |origin: u32, step: u32, first: u32, i: usize| {
            let at = (u64::from(origin) + i as u64) / u64::from(step.max(1));
            (at.max(u64::from(first)) - u64::from(first)) as usize
        };
        let columns: Vec<usize> = (0..w)
            .map(|x| index(image.x0, comp.dx, comp.x0, x))
            .collect();
        let precision = comp.precision.clamp(1, 32);
        let max = (1u64 << precision) - 1;
        let offset = if comp.signed {
            1i64 << (precision - 1)
        } else {
            0
        };
        for y in 0..h {
            let row = index(image.y0, comp.dy, comp.y0, y) * comp.width as usize;
            for (x, &col) in columns.iter().enumerate() {
                let v = (i64::from(comp.data[row + col]) + offset).clamp(0, max as i64) as u64;
                data[(y * w + x) * n + c] = ((v * 255 + max / 2) / max) as u8;
            }
        }
    }
    Ok(data)
}

/// Decode an image XObject's raw stream data: every filter of `/Filter`
/// in order, the image codec last; `doc` resolves `/JBIG2Globals`, and
/// `/Filter` and `/DecodeParms` as [`PdfDocument::decode_stream`] does. An image
/// whose size `rgba_len` refuses is `StreamDecode`: the dictionary's size,
/// checked before decoding, or for DCT the JPEG header's and for JPX and
/// JBIG2 the codec's. So is an image other than JPX whose
/// `/BitsPerComponent` is outside 1..=16.
///
/// A JPX image's samples are its colour channels, sYCC ones converted to RGB
/// whatever `/ColorSpace` says; its opacity channel is `soft_mask`, or left out
/// where `/SMaskInData` is 0.
///
/// The chain's output may not pass the image's limit,
/// `max(((W × nc × bpc + 7) / 8) × H, raw_data.len(), 100 MiB)` bytes, at
/// least `W × H` when the chain holds `CCITTFaxDecode` (one byte a pixel):
/// `nc` is 1 for a gray, 3 for an RGB and 4 for any other `/ColorSpace`, and
/// a `/BitsPerComponent` outside 1..=16 counts as 8. A filter with another
/// decoding filter or a predictor still after it may output three times that. An
/// image whose size `rgba_len` refuses gets the limit of
/// `stream::decode_stream` instead. Past the limit the call fails with
/// `DecodeLimitExceeded`.
pub fn decode_image(raw_data: &[u8], dict: &PdfDict, doc: &PdfDocument) -> Result<DecodedImage> {
    let dict = &*doc.with_direct_filters(dict)?;
    let info = image_info(dict, doc).ok_or_else(|| JustPdfError::StreamDecode {
        filter: "image".into(),
        detail: "missing Width or Height in image dict".into(),
    })?;

    let filter = info.filter.as_deref();
    if filter != Some(b"JPXDecode") && !(1..=16).contains(&info.bits_per_component) {
        return Err(JustPdfError::StreamDecode {
            filter: "image".into(),
            detail: format!(
                "/BitsPerComponent {} outside 1..=16",
                info.bits_per_component
            ),
        });
    }
    let color_space = match dict.get(b"ColorSpace") {
        Some(cs) => ColorSpace::resolve(cs, doc),
        None if info.is_mask => ColorSpace::DeviceGray,
        None => ColorSpace::Unknown(Vec::new()),
    };
    let raw_components = match color_space.num_components() {
        0 => info.num_components,
        n => n as u32,
    };

    let limit = decode_limit(raw_data, dict, &info, doc);

    let decoded: Result<DecodedImage> = match filter {
        Some(b"DCTDecode") | Some(b"DCT") => {
            let codec_input = stream::decode_within(raw_data, dict, limit)?;
            let (w, h) = dct::jpeg_dimensions(&codec_input)?;
            check_size(w, h)?;
            let decoded = dct::decode(&codec_input)?;
            Ok(DecodedImage {
                width: decoded.width,
                height: decoded.height,
                components: decoded.color_type.components() as u32,
                bpc: 8,
                data: decoded.data,
                source_format: ImageFormat::Jpeg,
                color_space: ColorSpace::Unknown(Vec::new()),
                decode: None,
                soft_mask: None,
            })
        }
        Some(b"JPXDecode") => {
            let codec_input = stream::decode_within(raw_data, dict, limit)?;
            let jp2_image = justjp2::decode_with_limit(&codec_input, JPX_LIMIT).map_err(|e| {
                JustPdfError::StreamDecode {
                    filter: "JPXDecode".into(),
                    detail: format!("JPEG2000 decode error: {e}"),
                }
            })?;
            if jp2_image.components.is_empty()
                || jp2_image.components.iter().any(|c| c.data.is_empty())
            {
                return Err(JustPdfError::StreamDecode {
                    filter: "JPXDecode".into(),
                    detail: "empty JPEG2000 image".into(),
                });
            }
            check_size(jp2_image.width, jp2_image.height)?;
            let smask_in_data = resolved_without_data(dict.get(b"SMaskInData"), doc)
                .as_i64()
                .unwrap_or(0);
            jpx_image(&jp2_image, color_space.num_components(), smask_in_data)
        }
        Some(b"JBIG2Decode") => {
            let codec_input = stream::decode_within(raw_data, dict, limit)?;
            let pages = match jbig2_globals(dict, doc)? {
                Some(globals) => justbig2::decode_embedded_with_globals_and_limit(
                    &codec_input,
                    &globals,
                    JBIG2_LIMIT,
                ),
                None => justbig2::decode_embedded_with_limit(&codec_input, JBIG2_LIMIT),
            }
            .map_err(|e| JustPdfError::StreamDecode {
                filter: "JBIG2Decode".into(),
                detail: format!("JBIG2 decode error: {e}"),
            })?;
            let page = pages
                .into_iter()
                .next()
                .ok_or_else(|| JustPdfError::StreamDecode {
                    filter: "JBIG2Decode".into(),
                    detail: "no pages decoded from JBIG2 stream".into(),
                })?;
            // JBIG2: 1BPP packed, MSB-first, stride-aligned rows
            // Expand to 1-byte-per-pixel grayscale
            // JBIG2 convention: 1=black→0x00, 0=white→0xFF
            let w = page.width;
            let h = page.height;
            check_size(w, h)?;
            let pixel_count = w as usize * h as usize;
            let mut data = Vec::with_capacity(pixel_count);
            for y in 0..h {
                for x in 0..w {
                    let byte_idx = (y * page.stride + x / 8) as usize;
                    let bit_idx = 7 - (x % 8);
                    let bit = if byte_idx < page.data.len() {
                        (page.data[byte_idx] >> bit_idx) & 1
                    } else {
                        0
                    };
                    data.push(if bit != 0 { 0x00 } else { 0xFF });
                }
            }
            Ok(DecodedImage {
                width: w,
                height: h,
                components: 1,
                bpc: 8,
                data,
                source_format: ImageFormat::Jbig2,
                color_space: ColorSpace::Unknown(Vec::new()),
                decode: None,
                soft_mask: None,
            })
        }
        Some(b"CCITTFaxDecode") | Some(b"CCF") => {
            // CCITT data is decoded by the stream decoder into 1-byte-per-pixel data
            // (black 0x00 / white 0xFF, reversed when /BlackIs1 is true). We pass it
            // through as 8bpc grayscale.
            check_size(info.width, info.height)?;
            let mut decoded = stream::decode_within(raw_data, dict, limit)?.into_owned();
            let pixel_count = info.width as usize * info.height as usize;
            if decoded.len() < pixel_count {
                decoded.resize(pixel_count, 0);
            }
            Ok(DecodedImage {
                width: info.width,
                height: info.height,
                components: 1,
                bpc: 8,
                data: decoded,
                source_format: ImageFormat::CcittFax,
                color_space: ColorSpace::Unknown(Vec::new()),
                decode: None,
                soft_mask: None,
            })
        }
        _ => {
            check_size(info.width, info.height)?;
            let decoded = stream::decode_within(raw_data, dict, limit)?.into_owned();
            Ok(DecodedImage {
                width: info.width,
                height: info.height,
                components: raw_components,
                bpc: info.bits_per_component,
                data: decoded,
                source_format: ImageFormat::Raw,
                color_space: ColorSpace::Unknown(Vec::new()),
                decode: None,
                soft_mask: None,
            })
        }
    };
    let mut image = decoded?;
    image.color_space = color_space;
    let decode_counts = image.source_format != ImageFormat::Jpeg2000 || info.is_mask;
    if decode_counts
        && let PdfObject::Array(values) = resolved_without_data(dict.get(b"Decode"), doc)
    {
        image.decode = Some(
            values
                .iter()
                .take(2 * image.components.max(1) as usize)
                .filter_map(|value| resolved_without_data(Some(value), doc).as_f64())
                .collect(),
        );
    }
    Ok(image)
}

pub(crate) fn resolved_without_data(entry: Option<&PdfObject>, doc: &PdfDocument) -> PdfObject {
    match entry {
        Some(PdfObject::Reference(r)) => doc.resolve_without_data(r).unwrap_or(PdfObject::Null),
        Some(value) => value.clone(),
        None => PdfObject::Null,
    }
}

fn decode_limit(
    raw_data: &[u8],
    dict: &PdfDict,
    info: &ImageInfo,
    doc: &PdfDocument,
) -> ChainLimit {
    if rgba_len(info.width, info.height).is_none() {
        return ChainLimit::uniform(DecodeLimit::of_stream(raw_data.len()));
    }
    let (width, height) = (info.width as u64, info.height as u64);
    let components = color_space_name(dict, doc)
        .and_then(|name| named_components(&name))
        .map_or(4, u64::from);
    let bpc = match info.bits_per_component {
        bits @ 1..=16 => u64::from(bits),
        _ => 8,
    };
    let mut bytes = (width * components * bpc).div_ceil(8) * height;
    let ccitt = stream::get_filters(dict)
        .iter()
        .any(|f| matches!(f.as_slice(), b"CCITTFaxDecode" | b"CCF"));
    if ccitt {
        bytes = bytes.max(width * height);
    }
    let bytes = usize::try_from(bytes).unwrap_or(usize::MAX);
    ChainLimit::tripled_before_last(DecodeLimit::at_least(bytes.max(raw_data.len())))
}

fn color_space_name(dict: &PdfDict, doc: &PdfDocument) -> Option<Vec<u8>> {
    let entry = dict
        .get(b"ColorSpace")
        .filter(|entry| !matches!(entry, PdfObject::Array(_)));
    resolved_without_data(entry, doc)
        .as_name()
        .map(<[u8]>::to_vec)
}

fn named_components(name: &[u8]) -> Option<u32> {
    match name {
        b"DeviceGray" | b"CalGray" | b"G" => Some(1),
        b"DeviceRGB" | b"CalRGB" | b"RGB" => Some(3),
        b"DeviceCMYK" | b"CMYK" => Some(4),
        _ => None,
    }
}

fn filter_parms(dict: &PdfDict, names: &[&[u8]]) -> Option<PdfDict> {
    let index = stream::get_filters(dict)
        .iter()
        .rposition(|f| names.contains(&f.as_slice()))?;
    stream::get_decode_params(dict)
        .into_iter()
        .nth(index)
        .flatten()
}

pub(crate) fn ccitt_columns(dict: &PdfDict, doc: &PdfDocument) -> Option<u32> {
    let dict = doc.with_direct_filters(dict).ok()?;
    let parms = filter_parms(&dict, &[b"CCITTFaxDecode", b"CCF"]);
    Some(CcittParams::from_dict(parms.as_ref()).columns)
}

/// The decoded `/JBIG2Globals` stream named by the `JBIG2Decode` filter's
/// `/DecodeParms`, or `None` when it names none.
fn jbig2_globals(dict: &PdfDict, doc: &PdfDocument) -> Result<Option<Vec<u8>>> {
    let parms = filter_parms(dict, &[b"JBIG2Decode"]);
    let Some(globals) = parms.as_ref().and_then(|p| p.get(b"JBIG2Globals")) else {
        return Ok(None);
    };
    let unreadable = |detail: String| JustPdfError::StreamDecode {
        filter: "JBIG2Decode".into(),
        detail,
    };
    let PdfObject::Reference(r) = globals else {
        return Err(unreadable("/JBIG2Globals is not a stream reference".into()));
    };
    match doc.resolve(r) {
        Ok(PdfObject::Stream { dict, data }) => Ok(Some(doc.decode_stream(&dict, &data)?)),
        Ok(_) => Err(unreadable(format!(
            "/JBIG2Globals {} {} R is not a stream",
            r.obj_num, r.gen_num
        ))),
        Err(e) => Err(unreadable(format!(
            "/JBIG2Globals {} {} R: {e}",
            r.obj_num, r.gen_num
        ))),
    }
}

/// The JPEG bytes of a DCTDecode image stream: the filters before `DCTDecode`
/// applied, the JPEG itself not decoded.
pub fn extract_jpeg_bytes(raw_data: &[u8], dict: &PdfDict) -> Result<Vec<u8>> {
    let filters = stream::get_filters(dict);
    if matches!(
        filters.last().map(Vec::as_slice),
        Some(b"DCTDecode" | b"DCT")
    ) {
        stream::decode_stream(raw_data, dict)
    } else {
        Err(JustPdfError::StreamDecode {
            filter: "image".into(),
            detail: "not a JPEG image".into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::writer::DocumentBuilder;

    fn empty_doc() -> PdfDocument {
        PdfDocument::from_bytes(DocumentBuilder::new().build().unwrap()).unwrap()
    }

    #[test]
    fn test_image_info_basic() {
        let mut dict = PdfDict::new();
        dict.insert(b"Type".to_vec(), PdfObject::Name(b"XObject".to_vec()));
        dict.insert(b"Subtype".to_vec(), PdfObject::Name(b"Image".to_vec()));
        dict.insert(b"Width".to_vec(), PdfObject::Integer(100));
        dict.insert(b"Height".to_vec(), PdfObject::Integer(200));
        dict.insert(b"BitsPerComponent".to_vec(), PdfObject::Integer(8));
        dict.insert(
            b"ColorSpace".to_vec(),
            PdfObject::Name(b"DeviceRGB".to_vec()),
        );

        let info = image_info(&dict, &empty_doc()).unwrap();
        assert_eq!(info.width, 100);
        assert_eq!(info.height, 200);
        assert_eq!(info.bits_per_component, 8);
        assert_eq!(info.num_components, 3);
        assert!(!info.is_mask);
    }

    #[test]
    fn test_image_info_mask() {
        let mut dict = PdfDict::new();
        dict.insert(b"Width".to_vec(), PdfObject::Integer(50));
        dict.insert(b"Height".to_vec(), PdfObject::Integer(50));
        dict.insert(b"ImageMask".to_vec(), PdfObject::Bool(true));

        let info = image_info(&dict, &empty_doc()).unwrap();
        assert!(info.is_mask);
        assert_eq!(info.bits_per_component, 1);
    }

    #[test]
    fn test_image_info_jpeg() {
        let mut dict = PdfDict::new();
        dict.insert(b"Width".to_vec(), PdfObject::Integer(640));
        dict.insert(b"Height".to_vec(), PdfObject::Integer(480));
        dict.insert(b"BitsPerComponent".to_vec(), PdfObject::Integer(8));
        dict.insert(
            b"ColorSpace".to_vec(),
            PdfObject::Name(b"DeviceRGB".to_vec()),
        );
        dict.insert(b"Filter".to_vec(), PdfObject::Name(b"DCTDecode".to_vec()));

        let info = image_info(&dict, &empty_doc()).unwrap();
        assert_eq!(info.filter, Some(b"DCTDecode".to_vec()));
    }

    #[test]
    fn test_image_info_missing_dims() {
        let dict = PdfDict::new();
        assert!(image_info(&dict, &empty_doc()).is_none());
    }

    #[test]
    fn test_image_info_cmyk() {
        let mut dict = PdfDict::new();
        dict.insert(b"Width".to_vec(), PdfObject::Integer(100));
        dict.insert(b"Height".to_vec(), PdfObject::Integer(100));
        dict.insert(
            b"ColorSpace".to_vec(),
            PdfObject::Name(b"DeviceCMYK".to_vec()),
        );

        let info = image_info(&dict, &empty_doc()).unwrap();
        assert_eq!(info.num_components, 4);
    }
}
