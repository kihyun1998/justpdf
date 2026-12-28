//! An image's pixels as both renderers draw them: its samples or its stencil,
//! and its own `/SMask` and `/Mask`; and an inline image's dictionary.

use justpdf_core::PdfDocument;
use justpdf_core::content::Operand;
use justpdf_core::image::{self, DecodedImage};
use justpdf_core::object::{PdfDict, PdfObject};

use crate::error::{RenderError, Result};
use crate::graphics_state::Matrix;
use crate::optional_content::operand_to_pdf_object;
use crate::resources::ResourceScopes;

pub(crate) struct ImagePixels {
    pub width: u32,
    pub height: u32,
    /// Straight RGBA, not multiplied by the alpha.
    pub rgba: Vec<u8>,
    /// Whether the image has an `/SMask` or `/Mask` entry or an opacity channel
    /// (`/SMaskInData`) of its own, which a stencil has not.
    pub has_own_mask: bool,
}

impl ImagePixels {
    /// The matrix from pixels, the first row at the top, to the unit square.
    pub fn to_unit_square(&self) -> Matrix {
        Matrix {
            a: 1.0 / self.width as f64,
            b: 0.0,
            c: 0.0,
            d: -1.0 / self.height as f64,
            e: 0.0,
            f: 1.0,
        }
    }
}

/// The pixels of the image with dictionary `dict` and raw stream bytes
/// `data`; a stencil's painted samples are `fill`, the others transparent.
/// The mask is the opacity the image's own data holds, else the `/SMask`, else
/// the `/Mask` of an image without an `/SMask` stream. The image and its mask
/// are brought to the larger width and height of the two by nearest pixel, or
/// to the image's own where `image::rgba_len` refuses that size. An `/SMask`
/// without data, or a mask that does not decode, is left out.
pub(crate) fn image_pixels(
    dict: &PdfDict,
    data: &[u8],
    fill: [u8; 3],
    doc: &PdfDocument,
) -> Result<ImagePixels> {
    if image::image_info(dict, doc).is_some_and(|info| info.is_mask) {
        let stencil = Coverage::stencil(dict, data, doc)?;
        let [r, g, b] = fill;
        let mut rgba = vec![0; stencil.alpha.len() * 4];
        for (pixel, &alpha) in rgba.chunks_exact_mut(4).zip(&stencil.alpha) {
            if alpha != 0 {
                pixel.copy_from_slice(&[r, g, b, alpha]);
            }
        }
        return Ok(ImagePixels {
            width: stencil.width,
            height: stencil.height,
            rgba,
            has_own_mask: false,
        });
    }

    let mut decoded = image::decode_image(data, dict, doc).map_err(RenderError::Core)?;
    let in_data = decoded.soft_mask.take().map(|alpha| Coverage {
        width: decoded.width,
        height: decoded.height,
        alpha,
    });
    let has_own_mask =
        in_data.is_some() || dict.get(b"SMask").is_some() || dict.get(b"Mask").is_some();
    let mask = in_data.or_else(|| match mask_stream(dict, b"SMask", doc) {
        Some((_, data)) if data.is_empty() => None,
        Some((dict, data)) => Coverage::soft(&dict, &data, doc).ok(),
        None => mask_stream(dict, b"Mask", doc)
            .and_then(|(dict, data)| Coverage::stencil(&dict, &data, doc).ok()),
    });

    let own = (decoded.width, decoded.height);
    let largest = mask
        .as_ref()
        .map_or(own, |m| (own.0.max(m.width), own.1.max(m.height)));
    let size = match image::rgba_len(largest.0, largest.1) {
        Some(_) => largest,
        None => own,
    };

    let rgb = decoded.to_rgb8();
    let mut rgba = vec![255; size.0 as usize * size.1 as usize * 4];
    for_each_nearest(&mut rgba, size, own, |pixel, i| {
        pixel[..3].copy_from_slice(&rgb[i * 3..][..3]);
    });
    if let Some(mask) = mask {
        for_each_nearest(&mut rgba, size, (mask.width, mask.height), |pixel, i| {
            pixel[3] = mask.alpha[i];
        });
    }
    Ok(ImagePixels {
        width: size.0,
        height: size.1,
        rgba,
        has_own_mask,
    })
}

/// How much of each pixel a mask lets through, 0 to 255.
struct Coverage {
    width: u32,
    height: u32,
    alpha: Vec<u8>,
}

impl Coverage {
    /// An image mask: a sample that decodes to 0 paints (ISO 32000-1
    /// §8.9.6.2). Its colour space, which a mask does not have, is ignored.
    fn stencil(dict: &PdfDict, data: &[u8], doc: &PdfDocument) -> Result<Self> {
        let mut dict = dict.clone();
        let gray = PdfObject::Name(b"DeviceGray".to_vec());
        dict.insert(b"ColorSpace".to_vec(), gray);
        let decoded = image::decode_image(data, &dict, doc).map_err(RenderError::Core)?;
        Ok(Self::of(&decoded, |gray| if gray < 128 { 255 } else { 0 }))
    }

    /// A soft-mask image: its luminosity.
    fn soft(dict: &PdfDict, data: &[u8], doc: &PdfDocument) -> Result<Self> {
        let decoded = image::decode_image(data, dict, doc).map_err(RenderError::Core)?;
        Ok(Self::of(&decoded, |gray| gray))
    }

    fn of(decoded: &DecodedImage, alpha: impl Fn(u8) -> u8) -> Self {
        let of_samples = |image: &DecodedImage| -> Vec<u8> {
            let rgb = image.to_rgb8();
            rgb.chunks_exact(3)
                .map(|rgb| {
                    let [r, g, b] = [rgb[0], rgb[1], rgb[2]].map(f32::from);
                    alpha((0.2126 * r + 0.7152 * g + 0.0722 * b).round() as u8)
                })
                .collect()
        };
        let (width, height) = (decoded.width, decoded.height);
        let alpha = match (decoded.components, decoded.bpc) {
            (1, 1 | 2 | 4 | 8) => {
                let per_byte = 8 / decoded.bpc;
                let of_bytes = of_samples(&DecodedImage {
                    width: 256 * per_byte,
                    height: 1,
                    data: (0..=255).collect(),
                    color_space: decoded.color_space.clone(),
                    decode: decoded.decode.clone(),
                    soft_mask: None,
                    ..*decoded
                });
                spread_bytes(decoded, &of_bytes, per_byte as usize)
            }
            _ => of_samples(decoded),
        };
        Self {
            width,
            height,
            alpha,
        }
    }
}

/// One value per pixel of `image`, whose rows are whole bytes of `per_byte`
/// pixels each: `of_bytes` holds the `per_byte` values of each byte. Missing
/// bytes read as 0.
fn spread_bytes(image: &DecodedImage, of_bytes: &[u8], per_byte: usize) -> Vec<u8> {
    let (width, height) = (image.width as usize, image.height as usize);
    let mut out = vec![of_bytes[0]; width * height];
    let rows = image.data.chunks(width.div_ceil(per_byte));
    for (pixels, row) in out.chunks_exact_mut(width).zip(rows) {
        for (pixels, &byte) in pixels.chunks_mut(per_byte).zip(row) {
            let values = &of_bytes[byte as usize * per_byte..];
            for (pixel, value) in pixels.iter_mut().zip(values) {
                *pixel = *value;
            }
        }
    }
    out
}

/// Calls `f` for each pixel of `rgba`, a `to` grid, with the index of the pixel
/// of the `from` grid it falls in.
fn for_each_nearest(
    rgba: &mut [u8],
    to: (u32, u32),
    from: (u32, u32),
    f: impl Fn(&mut [u8], usize),
) {
    let pixels = rgba.chunks_exact_mut(4);
    if from == to {
        return pixels.enumerate().for_each(|(i, pixel)| f(pixel, i));
    }
    let nearest = |i: u32, from: u32, to: u32| (i as u64 * from as u64 / to as u64) as usize;
    let columns: Vec<usize> = (0..to.0).map(|x| nearest(x, from.0, to.0)).collect();
    let sources = (0..to.1).flat_map(|y| {
        let row = nearest(y, from.1, to.1) * from.0 as usize;
        columns.iter().map(move |column| row + column)
    });
    for (pixel, i) in pixels.zip(sources) {
        f(pixel, i);
    }
}

/// The stream `dict`'s `key` refers to.
fn mask_stream(dict: &PdfDict, key: &[u8], doc: &PdfDocument) -> Option<(PdfDict, Vec<u8>)> {
    let PdfObject::Reference(r) = dict.get(key)? else {
        return None;
    };
    match doc.resolve(r).ok()? {
        PdfObject::Stream { dict, data } => Some((dict, data)),
        _ => None,
    }
}

/// The entries of an inline image as an image dictionary: the keys of ISO
/// 32000-1 Table 93 under their full names, the others left out, and a named
/// `/ColorSpace` replaced by the resource of that name. The abbreviated colour
/// space and filter names of Table 94 stay, since `image::decode_image` reads
/// them.
pub(crate) fn inline_image_dict(
    entries: &[(Vec<u8>, Operand)],
    resources: &ResourceScopes,
    doc: &PdfDocument,
) -> PdfDict {
    let mut dict = PdfDict::new();
    for (key, value) in entries {
        let key: &[u8] = match key.as_slice() {
            b"BitsPerComponent" | b"BPC" => b"BitsPerComponent",
            b"ColorSpace" | b"CS" => b"ColorSpace",
            b"Decode" | b"D" => b"Decode",
            b"DecodeParms" | b"DP" => b"DecodeParms",
            b"Filter" | b"F" => b"Filter",
            b"Height" | b"H" => b"Height",
            b"ImageMask" | b"IM" => b"ImageMask",
            b"Width" | b"W" => b"Width",
            _ => continue,
        };
        let mut value = operand_to_pdf_object(value);
        if key == b"ColorSpace"
            && let PdfObject::Name(name) = &value
            && !is_device_space(name)
            && let Ok(Some(found)) = resources.lookup(doc, b"ColorSpace", name)
        {
            value = found.object;
        }
        dict.insert(key.to_vec(), value);
    }
    dict
}

fn is_device_space(name: &[u8]) -> bool {
    matches!(
        name,
        b"DeviceGray" | b"G" | b"DeviceRGB" | b"RGB" | b"DeviceCMYK" | b"CMYK"
    )
}
