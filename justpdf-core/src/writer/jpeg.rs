use ::image::metadata::Orientation;

use crate::error::{JustPdfError, Result};
use crate::stream::dct::jpeg_dimensions;

const SOF0: u8 = 0xC0;
const SOF2: u8 = 0xC2;
const DHT: u8 = 0xC4;
const JPG: u8 = 0xC8;
const SOF15: u8 = 0xCF;
const SOI: u8 = 0xD8;
const EOI: u8 = 0xD9;
const SOS: u8 = 0xDA;
const DHP: u8 = 0xDE;
const APP1: u8 = 0xE1;
const APP14: u8 = 0xEE;

pub(crate) struct JpegHeader {
    pub(crate) width: u16,
    pub(crate) height: u16,
    pub(crate) components: u8,
    pub(crate) has_adobe_marker: bool,
    pub(crate) orientation: Orientation,
}

impl JpegHeader {
    pub(crate) fn parse(data: &[u8]) -> Result<Self> {
        let mut frame = None;
        let mut has_adobe_marker = false;
        let mut orientation = None;
        let mut segments = Segments::of(data)?;
        loop {
            let (marker, body) = segments.next_segment()?;
            match marker {
                DHP | SOF0..=SOF15 if !matches!(marker, DHT | JPG) => {
                    if let Some(kind) = unsupported_kind(marker) {
                        return Err(invalid(format!("{kind} JPEG is not supported")));
                    }
                    if frame.replace(Frame::parse(body)?).is_some() {
                        return Err(invalid("JPEG has more than one frame"));
                    }
                }
                APP1 if orientation.is_none() => {
                    orientation = body
                        .strip_prefix(b"Exif\0\0")
                        .map(Orientation::from_exif_chunk);
                }
                APP14 => has_adobe_marker |= body.starts_with(b"Adobe"),
                SOS => break,
                _ => {}
            }
        }
        let frame = frame.ok_or_else(|| invalid("JPEG has no frame header before its scan"))?;
        jpeg_dimensions(data).map_err(|error| invalid(error.to_string()))?;
        Ok(Self {
            width: frame.width,
            height: frame.height,
            components: frame.components,
            has_adobe_marker,
            orientation: orientation.flatten().unwrap_or(Orientation::NoTransforms),
        })
    }
}

struct Frame {
    width: u16,
    height: u16,
    components: u8,
}

impl Frame {
    fn parse(body: &[u8]) -> Result<Self> {
        let Some((&[precision, h0, h1, w0, w1, components], _)) = body.split_first_chunk() else {
            return Err(invalid("JPEG frame header is cut short"));
        };
        let (width, height) = (u16::from_be_bytes([w0, w1]), u16::from_be_bytes([h0, h1]));
        if precision != 8 {
            return Err(invalid(format!("{precision}-bit JPEG is not supported")));
        }
        if height == 0 {
            return Err(invalid("JPEG frame has a height of 0"));
        }
        if !matches!(components, 1 | 3 | 4) {
            return Err(invalid(format!(
                "JPEG with {components} components is not supported"
            )));
        }
        Ok(Self {
            width,
            height,
            components,
        })
    }
}

fn unsupported_kind(marker: u8) -> Option<&'static str> {
    match marker {
        SOF0..=SOF2 => None,
        0xC3 | 0xC7 => Some("lossless"),
        0xC5 | 0xC6 | DHP => Some("hierarchical"),
        _ => Some("arithmetic-coded"),
    }
}

struct Segments<'a> {
    rest: &'a [u8],
}

impl<'a> Segments<'a> {
    fn of(data: &'a [u8]) -> Result<Self> {
        data.strip_prefix(&[0xFF, SOI])
            .map(|rest| Self { rest })
            .ok_or_else(|| invalid("not a JPEG: it does not start with an SOI marker"))
    }

    fn next_segment(&mut self) -> Result<(u8, &'a [u8])> {
        loop {
            let marker = self.next_marker()?;
            if marker == EOI {
                return Err(invalid("JPEG ends before its scan"));
            }
            if marker == 0 {
                continue;
            }
            let (length, rest) = self.rest.split_first_chunk().ok_or_else(cut_short)?;
            let length = usize::from(u16::from_be_bytes(*length));
            let body_length = length
                .checked_sub(2)
                .ok_or_else(|| invalid("JPEG segment has an invalid length"))?;
            let (body, rest) = rest.split_at_checked(body_length).ok_or_else(cut_short)?;
            self.rest = rest;
            return Ok((marker, body));
        }
    }

    fn next_marker(&mut self) -> Result<u8> {
        let start = self.rest.iter().position(|byte| *byte == 0xFF);
        let marked = &self.rest[start.ok_or_else(cut_short)?..];
        let code = marked.iter().position(|byte| *byte != 0xFF);
        let (marker, rest) = marked[code.ok_or_else(cut_short)?..]
            .split_first()
            .ok_or_else(cut_short)?;
        self.rest = rest;
        Ok(*marker)
    }
}

fn cut_short() -> JustPdfError {
    invalid("JPEG is cut short before its scan")
}

fn invalid(detail: impl Into<String>) -> JustPdfError {
    JustPdfError::InvalidImage {
        detail: detail.into(),
    }
}
