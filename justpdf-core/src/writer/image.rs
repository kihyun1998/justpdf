use ::image::metadata::Orientation;

use crate::error::{JustPdfError, Result};
use crate::image::rgba_len;
use crate::object::{IndirectRef, PdfDict, PdfObject};
use crate::writer::PdfWriter;
use crate::writer::encode::{encode_flate, make_stream};
use crate::writer::jpeg::JpegHeader;

pub(crate) struct EmbeddedImage {
    pub(crate) xobject: IndirectRef,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

impl EmbeddedImage {
    pub(crate) fn resource_name(&self) -> String {
        format!("Im{}", self.xobject.obj_num)
    }
}

pub(crate) fn embed(writer: &mut PdfWriter, data: &[u8]) -> Result<EmbeddedImage> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        png(writer, data)
    } else if data.starts_with(&[0xFF, 0xD8]) {
        jpeg(writer, data)
    } else {
        Err(JustPdfError::InvalidImage {
            detail: "neither a JPEG nor a PNG".into(),
        })
    }
}

pub(crate) fn jpeg(writer: &mut PdfWriter, data: &[u8]) -> Result<EmbeddedImage> {
    let header = JpegHeader::parse(data)?;
    let (width, height) = (u32::from(header.width), u32::from(header.height));
    let color_space: &[u8] = match header.components {
        1 => b"DeviceGray",
        3 => b"DeviceRGB",
        _ => b"DeviceCMYK",
    };
    let mut dict = image_dict(width, height, color_space, b"DCTDecode");
    dict.insert(b"Length".to_vec(), PdfObject::Integer(data.len() as i64));
    if header.components == 4 && header.has_adobe_marker {
        let inverted = [1, 0].repeat(4).into_iter().map(PdfObject::Integer);
        dict.insert(b"Decode".to_vec(), PdfObject::Array(inverted.collect()));
    }
    let image = writer.add_object(PdfObject::Stream {
        dict,
        data: data.to_vec(),
    });

    let Some(matrix) = upright_matrix(header.orientation) else {
        return Ok(EmbeddedImage {
            xobject: image,
            width,
            height,
        });
    };
    let swaps_sides = matrix[0] == 0;
    Ok(EmbeddedImage {
        xobject: add_form(writer, image, matrix),
        width: if swaps_sides { height } else { width },
        height: if swaps_sides { width } else { height },
    })
}

pub(crate) fn png(writer: &mut PdfWriter, data: &[u8]) -> Result<EmbeddedImage> {
    const MOST_BYTES_FROM_ONE_DEFLATED: u64 = 1032;
    let invalid = |error: png::DecodingError| JustPdfError::InvalidImage {
        detail: format!("PNG cannot be read: {error}"),
    };
    let mut decoder = png::Decoder::new(data);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(invalid)?;

    let info = reader.info();
    let (width, height) = info.size();
    let raw_len = info.raw_row_length() as u64 * u64::from(height);
    let has_data_for_its_size = raw_len <= data.len() as u64 * MOST_BYTES_FROM_ONE_DEFLATED;
    if rgba_len(width, height).is_none() || !has_data_for_its_size {
        return Err(JustPdfError::InvalidImage {
            detail: format!("PNG size {width} x {height} is empty or too large for its data"),
        });
    }

    let mut samples = zeroed(reader.output_buffer_size())?;
    let frame = reader.next_frame(&mut samples).map_err(invalid)?;
    samples.truncate(frame.buffer_size());
    let has_alpha = matches!(
        frame.color_type,
        png::ColorType::GrayscaleAlpha | png::ColorType::Rgba
    );
    let color_space: &[u8] = match frame.color_type {
        png::ColorType::Grayscale | png::ColorType::GrayscaleAlpha => b"DeviceGray",
        _ => b"DeviceRGB",
    };
    if !has_alpha {
        return flate(writer, (width, height), color_space, &samples, None);
    }
    let channels = frame.color_type.samples();
    let colors = channels - 1;
    let mut alpha = zeroed(samples.len() / channels)?;
    for (pixel, alpha) in alpha.iter_mut().enumerate() {
        let start = pixel * channels;
        *alpha = samples[start + colors];
        samples.copy_within(start..start + colors, pixel * colors);
    }
    samples.truncate(alpha.len() * colors);
    let soft_mask = flate(writer, (width, height), b"DeviceGray", &alpha, None)?;
    flate(
        writer,
        (width, height),
        color_space,
        &samples,
        Some(soft_mask.xobject),
    )
}

fn zeroed(length: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| JustPdfError::InvalidImage {
            detail: "image does not fit in memory".into(),
        })?;
    bytes.resize(length, 0);
    Ok(bytes)
}

pub(crate) fn flate(
    writer: &mut PdfWriter,
    (width, height): (u32, u32),
    color_space: &[u8],
    samples: &[u8],
    soft_mask: Option<IndirectRef>,
) -> Result<EmbeddedImage> {
    let mut dict = image_dict(width, height, color_space, b"FlateDecode");
    if let Some(soft_mask) = soft_mask {
        dict.insert(b"SMask".to_vec(), PdfObject::Reference(soft_mask));
    }
    let data = encode_flate(samples)?;
    Ok(EmbeddedImage {
        xobject: writer.add_object(PdfObject::Stream { dict, data }),
        width,
        height,
    })
}

fn image_dict(width: u32, height: u32, color_space: &[u8], filter: &[u8]) -> PdfDict {
    let mut dict = PdfDict::new();
    dict.insert(b"Type".to_vec(), PdfObject::Name(b"XObject".to_vec()));
    dict.insert(b"Subtype".to_vec(), PdfObject::Name(b"Image".to_vec()));
    dict.insert(b"Width".to_vec(), PdfObject::Integer(i64::from(width)));
    dict.insert(b"Height".to_vec(), PdfObject::Integer(i64::from(height)));
    dict.insert(
        b"ColorSpace".to_vec(),
        PdfObject::Name(color_space.to_vec()),
    );
    dict.insert(b"BitsPerComponent".to_vec(), PdfObject::Integer(8));
    dict.insert(b"Filter".to_vec(), PdfObject::Name(filter.to_vec()));
    dict
}

fn upright_matrix(orientation: Orientation) -> Option<[i64; 6]> {
    match orientation {
        Orientation::NoTransforms => None,
        Orientation::FlipHorizontal => Some([-1, 0, 0, 1, 1, 0]),
        Orientation::Rotate180 => Some([-1, 0, 0, -1, 1, 1]),
        Orientation::FlipVertical => Some([1, 0, 0, -1, 0, 1]),
        Orientation::Rotate90FlipH => Some([0, -1, -1, 0, 1, 1]),
        Orientation::Rotate90 => Some([0, -1, 1, 0, 0, 1]),
        Orientation::Rotate270FlipH => Some([0, 1, 1, 0, 0, 0]),
        Orientation::Rotate270 => Some([0, 1, -1, 0, 1, 0]),
    }
}

fn add_form(writer: &mut PdfWriter, image: IndirectRef, matrix: [i64; 6]) -> IndirectRef {
    let integers =
        |values: &[i64]| PdfObject::Array(values.iter().copied().map(PdfObject::Integer).collect());
    let mut xobjects = PdfDict::new();
    xobjects.insert(b"Im".to_vec(), PdfObject::Reference(image));
    let mut resources = PdfDict::new();
    resources.insert(b"XObject".to_vec(), PdfObject::Dict(xobjects));

    let (mut dict, data) = make_stream(b"/Im Do", false);
    dict.insert(b"Type".to_vec(), PdfObject::Name(b"XObject".to_vec()));
    dict.insert(b"Subtype".to_vec(), PdfObject::Name(b"Form".to_vec()));
    dict.insert(b"BBox".to_vec(), integers(&[0, 0, 1, 1]));
    dict.insert(b"Matrix".to_vec(), integers(&matrix));
    dict.insert(b"Resources".to_vec(), PdfObject::Dict(resources));
    writer.add_object(PdfObject::Stream { dict, data })
}
