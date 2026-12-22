use crate::error::{JustPdfError, Result};
use crate::object::{PdfDict, PdfObject};
use crate::stream;
use crate::stream::dct;

/// Information about a PDF image XObject.
#[derive(Debug, Clone)]
pub struct ImageInfo {
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Bits per component (1, 2, 4, 8, 16).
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

/// Extract image info from an image XObject dictionary.
pub fn image_info(dict: &PdfDict) -> Option<ImageInfo> {
    let width = dict.get_i64(b"Width")? as u32;
    let height = dict.get_i64(b"Height")? as u32;

    let is_mask = dict
        .get(b"ImageMask")
        .and_then(|o| o.as_bool())
        .unwrap_or(false);

    let bits_per_component = if is_mask {
        1
    } else {
        dict.get_i64(b"BitsPerComponent").unwrap_or(8) as u32
    };

    let color_space = dict
        .get(b"ColorSpace")
        .and_then(|o| o.as_name())
        .unwrap_or(if is_mask { b"DeviceGray" } else { b"DeviceRGB" })
        .to_vec();

    let num_components = match color_space.as_slice() {
        b"DeviceGray" | b"CalGray" | b"G" => 1,
        b"DeviceRGB" | b"CalRGB" | b"RGB" => 3,
        b"DeviceCMYK" | b"CMYK" => 4,
        _ => 3, // default assumption
    };

    let filter = match dict.get(b"Filter") {
        Some(PdfObject::Name(n)) => Some(n.clone()),
        Some(PdfObject::Array(arr)) => arr.last().and_then(|o| o.as_name()).map(|n| n.to_vec()),
        _ => None,
    };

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

/// The RGBA buffer length of an image, or `None` when a side is 0 or it would
/// exceed `i32::MAX` bytes.
fn rgba_len(width: u32, height: u32) -> Option<usize> {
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

/// A decoded JPEG 2000 image as 8-bit samples, interleaved, one pixel for
/// each point of its image area. A sub-sampled component repeats its sample
/// over the grid points it covers (ITU-T T.800 B-1), the first one also
/// over points left of or above its first sample. A signed sample is offset
/// by `2^(precision−1)`, and a sample of `precision` bits is scaled from
/// `0..=2^precision − 1` to `0..=255`, rounding. `StreamDecode` when the
/// buffer would pass `JPX_LIMIT` bytes.
fn jpx_samples(image: &justjp2::Image) -> Result<Vec<u8>> {
    let (w, h) = (image.width as usize, image.height as usize);
    let n = image.components.len();
    let len = w
        .checked_mul(h)
        .and_then(|p| p.checked_mul(n))
        .filter(|&len| len as u64 <= JPX_LIMIT)
        .ok_or_else(|| JustPdfError::StreamDecode {
            filter: "JPXDecode".into(),
            detail: format!("{} x {} pixels of {n} components is too large", w, h),
        })?;
    let mut data = vec![0u8; len];
    for (c, comp) in image.components.iter().enumerate() {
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

/// Decode an image XObject's stream data.
pub fn decode_image(raw_data: &[u8], dict: &PdfDict) -> Result<DecodedImage> {
    let info = image_info(dict).ok_or_else(|| JustPdfError::StreamDecode {
        filter: "image".into(),
        detail: "missing Width or Height in image dict".into(),
    })?;

    let filter = info.filter.as_deref();

    match filter {
        Some(b"DCTDecode") | Some(b"DCT") => {
            let decoded = dct::decode(raw_data)?;
            Ok(DecodedImage {
                width: decoded.width,
                height: decoded.height,
                components: decoded.color_type.components() as u32,
                bpc: 8,
                data: decoded.data,
                source_format: ImageFormat::Jpeg,
            })
        }
        Some(b"JPXDecode") => {
            let jp2_image = justjp2::decode_with_limit(raw_data, JPX_LIMIT).map_err(|e| {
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
            Ok(DecodedImage {
                width: jp2_image.width,
                height: jp2_image.height,
                components: jp2_image.components.len() as u32,
                bpc: 8,
                data: jpx_samples(&jp2_image)?,
                source_format: ImageFormat::Jpeg2000,
            })
        }
        Some(b"JBIG2Decode") => {
            let pages = justbig2::decode_embedded_with_limit(raw_data, JBIG2_LIMIT).map_err(|e| {
                JustPdfError::StreamDecode {
                    filter: "JBIG2Decode".into(),
                    detail: format!("JBIG2 decode error: {e}"),
                }
            })?;
            let page = pages.into_iter().next().ok_or_else(|| {
                JustPdfError::StreamDecode {
                    filter: "JBIG2Decode".into(),
                    detail: "no pages decoded from JBIG2 stream".into(),
                }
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
            })
        }
        Some(b"CCITTFaxDecode") | Some(b"CCF") => {
            // CCITT data is decoded by the stream decoder into 1-byte-per-pixel data
            // (0x00=white, 0xFF=black). We pass it through as 8bpc grayscale.
            let decoded = stream::decode_stream(raw_data, dict)?;
            Ok(DecodedImage {
                width: info.width,
                height: info.height,
                components: 1,
                bpc: 8,
                data: decoded,
                source_format: ImageFormat::CcittFax,
            })
        }
        _ => {
            // Raw or FlateDecode (already decoded by stream decoder)
            let decoded = stream::decode_stream(raw_data, dict)?;
            Ok(DecodedImage {
                width: info.width,
                height: info.height,
                components: info.num_components,
                bpc: info.bits_per_component,
                data: decoded,
                source_format: ImageFormat::Raw,
            })
        }
    }
}

/// Extract raw JPEG bytes from a DCTDecode image stream (passthrough, no decoding).
pub fn extract_jpeg_bytes(raw_data: &[u8], dict: &PdfDict) -> Result<Vec<u8>> {
    let filter = match dict.get(b"Filter") {
        Some(PdfObject::Name(n)) => n.clone(),
        Some(PdfObject::Array(arr)) => arr.last().and_then(|o| o.as_name()).unwrap_or(b"").to_vec(),
        _ => Vec::new(),
    };

    if filter == b"DCTDecode" || filter == b"DCT" {
        Ok(raw_data.to_vec())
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

        let info = image_info(&dict).unwrap();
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

        let info = image_info(&dict).unwrap();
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

        let info = image_info(&dict).unwrap();
        assert_eq!(info.filter, Some(b"DCTDecode".to_vec()));
    }

    #[test]
    fn test_image_info_missing_dims() {
        let dict = PdfDict::new();
        assert!(image_info(&dict).is_none());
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

        let info = image_info(&dict).unwrap();
        assert_eq!(info.num_components, 4);
    }
}
