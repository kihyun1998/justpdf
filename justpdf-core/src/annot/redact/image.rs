use std::ops::Range;

use crate::color::{Color, ColorSpace, cmyk_to_rgb, rgb_to_cmyk};
use crate::content::interpret::{ContentResources, Matrix};
use crate::content::path::Point;
use crate::content::{ContentOp, Operand, content_op};
use crate::image::{
    DecodedImage, ImageFormat, ccitt_columns, decode_image, image_info, read_sample,
    resolved_without_data,
};
use crate::object::{IndirectRef, PdfDict, PdfObject};
use crate::parser::PdfDocument;
use crate::writer::encode::make_stream;
use crate::writer::modify::DocumentModifier;

use super::{Area, RedactInfo, is_flat, turn};
use crate::annot::types::AnnotColor;

const OPAQUE: AnnotColor = AnnotColor::Gray(1.0);
const PAINTED: AnnotColor = AnnotColor::Gray(0.0);

const KEPT_ENTRIES: [&[u8]; 5] = [b"Intent", b"Interpolate", b"Matte", b"OC", b"StructParent"];

const MAX_COMPONENTS: usize = 32;

const MAX_MISSING_DATA: usize = 1 << 27;

const MAX_OVERDRAW: usize = 1 << 27;

pub(super) fn unit_square(placement: &Matrix) -> [Point; 4] {
    [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].map(|(x, y)| placement.transform_point(x, y))
}

pub(super) struct OverwrittenImage {
    object: PdfObject,
    mask: Option<(&'static [u8], PdfObject)>,
    pub(super) cost: usize,
}

impl OverwrittenImage {
    pub(super) fn of_xobject(
        doc: &PdfDocument,
        entry: &IndirectRef,
        placement: &Matrix,
        redactions: &[RedactInfo],
    ) -> Option<Self> {
        let PdfObject::Stream { dict, data } = doc.resolve_uncached(entry).ok()? else {
            return None;
        };
        let Samples {
            mut image,
            is_stencil,
            mut cost,
        } = decoded(doc, &dict, &data)?;
        let mut mask = if is_stencil {
            None
        } else {
            own_mask(doc, &dict, &mut image)?
        };
        cost += overwrite(
            &mut image,
            placement,
            redactions,
            is_stencil.then_some(&PAINTED),
        )?;
        if let Some(mask) = &mut mask {
            cost += mask.samples.cost;
            let image = &mut mask.samples.image;
            cost += overwrite(image, placement, redactions, Some(&mask.shown))?;
        }
        Some(Self {
            object: stored(&image, &dict, is_stencil)?,
            mask: match mask {
                Some(mask) => Some((
                    mask.key,
                    stored(&mask.samples.image, &mask.dict, mask.samples.is_stencil)?,
                )),
                None => None,
            },
            cost,
        })
    }

    pub(super) fn add_to(self, modifier: &mut DocumentModifier) -> IndirectRef {
        let mut object = self.object;
        if let (Some((key, mask)), PdfObject::Stream { dict, .. }) = (self.mask, &mut object) {
            let mask = modifier.add_object(mask);
            dict.insert(key.to_vec(), PdfObject::Reference(mask));
        }
        modifier.add_object(object)
    }
}

struct Mask {
    key: &'static [u8],
    dict: PdfDict,
    samples: Samples,
    shown: AnnotColor,
}

struct Samples {
    image: DecodedImage,
    is_stencil: bool,
    cost: usize,
}

fn own_mask(doc: &PdfDocument, dict: &PdfDict, image: &mut DecodedImage) -> Option<Option<Mask>> {
    if let Some(opacity) = image.soft_mask.take() {
        return Some(Some(Mask {
            key: b"SMask",
            dict: PdfDict::new(),
            samples: one_component(image, 8, opacity),
            shown: OPAQUE,
        }));
    }
    let entry = |key: &[u8]| match dict.get(key) {
        Some(PdfObject::Reference(r)) => doc.resolve(r).unwrap_or(PdfObject::Null),
        Some(direct) => direct.clone(),
        None => PdfObject::Null,
    };
    if let PdfObject::Stream { dict, data } = entry(b"SMask") {
        if data.is_empty() {
            return Some(None);
        }
        let samples = decoded(doc, &dict, &data)?;
        return Some(Some(Mask {
            key: b"SMask",
            dict,
            samples,
            shown: OPAQUE,
        }));
    }
    match entry(b"Mask") {
        PdfObject::Stream { mut dict, data } => {
            let gray = PdfObject::Name(b"DeviceGray".to_vec());
            dict.insert(b"ColorSpace".to_vec(), gray);
            let samples = decoded(doc, &dict, &data)?;
            Some(Some(Mask {
                key: b"Mask",
                dict,
                samples,
                shown: PAINTED,
            }))
        }
        PdfObject::Array(key) => Some(colour_key_mask(doc, &key, image)),
        _ => Some(None),
    }
}

fn colour_key_mask(doc: &PdfDocument, key: &[PdfObject], image: &DecodedImage) -> Option<Mask> {
    let limits: Option<Vec<i64>> = key
        .iter()
        .map(|limit| resolved_without_data(Some(limit), doc).as_i64())
        .collect();
    let limits = limits.filter(|limits| limits.len() == 2 * image.components as usize)?;
    let (limits, _) = limits.as_chunks::<2>();
    let (width, height) = (image.width as usize, image.height as usize);
    let (row_bytes, mask_row_bytes) = (row_bytes(image), width.div_ceil(8));
    let mut data = vec![0_u8; mask_row_bytes * height];
    for y in 0..height {
        for x in 0..width {
            let is_hidden = limits.iter().enumerate().all(|(c, &[low, high])| {
                let sample = (x * limits.len() + c) * image.bpc as usize;
                let value = read_sample(&image.data, y * row_bytes * 8 + sample, image.bpc);
                (low..=high).contains(&i64::from(value))
            });
            data[y * mask_row_bytes + x / 8] |= u8::from(is_hidden) << (7 - x % 8);
        }
    }
    Some(Mask {
        key: b"Mask",
        dict: PdfDict::new(),
        samples: one_component(image, 1, data),
        shown: PAINTED,
    })
}

fn one_component(size_of: &DecodedImage, bpc: u32, data: Vec<u8>) -> Samples {
    Samples {
        cost: data.len(),
        image: DecodedImage {
            width: size_of.width,
            height: size_of.height,
            components: 1,
            bpc,
            data,
            source_format: ImageFormat::Raw,
            color_space: ColorSpace::DeviceGray,
            decode: None,
            soft_mask: None,
        },
        is_stencil: bpc == 1,
    }
}

pub(super) fn overwritten_inline_image(
    doc: &PdfDocument,
    op: &ContentOp,
    placement: &Matrix,
    redactions: &[RedactInfo],
    resources: &dyn ContentResources,
) -> Option<ContentOp> {
    let [
        Operand::InlineImage {
            dict: entries,
            data,
        },
    ] = op.operands.as_slice()
    else {
        return None;
    };
    if data.is_empty() {
        return None;
    }
    let mut dict = PdfDict::new();
    let mut space = None;
    for (key, value) in entries {
        let Some(key) = full_key(key) else {
            continue;
        };
        let mut object = pdf_object(value);
        if key == b"ColorSpace" {
            space = Some(value);
            if let PdfObject::Name(name) = &object
                && ColorSpace::from_pdf_object(&object).num_components() == 0
            {
                object = resources.resource(b"ColorSpace", name)?;
            }
        }
        dict.insert(key.to_vec(), object);
    }

    let Samples {
        mut image,
        is_stencil,
        ..
    } = decoded(doc, &dict, data)?;
    overwrite(
        &mut image,
        placement,
        redactions,
        is_stencil.then_some(&PAINTED),
    )?;
    let PdfObject::Stream { dict: new, data } = stored(&image, &dict, is_stencil)? else {
        return None;
    };
    let number = |value: u32| Operand::Integer(i64::from(value));
    let mut written = vec![
        (b"W".to_vec(), number(image.width)),
        (b"H".to_vec(), number(image.height)),
        (b"BPC".to_vec(), number(image.bpc)),
        (b"F".to_vec(), Operand::Name(b"Fl".to_vec())),
    ];
    if is_stencil {
        written.push((b"IM".to_vec(), Operand::Bool(true)));
    } else {
        let space = match space {
            Some(space) if new.get(b"ColorSpace") == dict.get(b"ColorSpace") => space.clone(),
            _ => Operand::Name(new.get_name(b"ColorSpace")?.to_vec()),
        };
        written.push((b"CS".to_vec(), space));
    }
    if let Some(decode) = &image.decode {
        let limits = decode.iter().map(|&limit| Operand::Real(limit)).collect();
        written.push((b"D".to_vec(), Operand::Array(limits)));
    }
    written.extend(
        entries
            .iter()
            .filter(|(key, _)| matches!(key.as_slice(), b"I" | b"Interpolate" | b"Intent"))
            .cloned(),
    );
    let image = Operand::InlineImage {
        dict: written,
        data,
    };
    Some(content_op("BI", vec![image]))
}

// ISO 32000-1 Table 93
fn full_key(key: &[u8]) -> Option<&'static [u8]> {
    Some(match key {
        b"BitsPerComponent" | b"BPC" => b"BitsPerComponent",
        b"ColorSpace" | b"CS" => b"ColorSpace",
        b"Decode" | b"D" => b"Decode",
        b"DecodeParms" | b"DP" => b"DecodeParms",
        b"Filter" | b"F" => b"Filter",
        b"Height" | b"H" => b"Height",
        b"ImageMask" | b"IM" => b"ImageMask",
        b"Width" | b"W" => b"Width",
        _ => return None,
    })
}

fn pdf_object(operand: &Operand) -> PdfObject {
    match operand {
        Operand::Integer(value) => PdfObject::Integer(*value),
        Operand::Real(value) => PdfObject::Real(*value),
        Operand::Bool(value) => PdfObject::Bool(*value),
        Operand::Name(name) => PdfObject::Name(name.clone()),
        Operand::String(string) => PdfObject::String(string.clone()),
        Operand::Array(items) => PdfObject::Array(items.iter().map(pdf_object).collect()),
        Operand::Dict(entries) => {
            let mut dict = PdfDict::new();
            for (key, value) in entries {
                dict.insert(key.clone(), pdf_object(value));
            }
            PdfObject::Dict(dict)
        }
        Operand::Null | Operand::InlineImage { .. } => PdfObject::Null,
    }
}

fn decoded(doc: &PdfDocument, dict: &PdfDict, data: &[u8]) -> Option<Samples> {
    let info = image_info(dict, doc)?;
    let mut image = if info.is_mask {
        let mut dict = dict.clone();
        let gray = PdfObject::Name(b"DeviceGray".to_vec());
        dict.insert(b"ColorSpace".to_vec(), gray);
        decode_image(data, &dict, doc).ok()?
    } else {
        decode_image(data, dict, doc).ok()?
    };

    let is_bilevel = match image.source_format {
        ImageFormat::Raw if image.color_space.num_components() == 0 => return None,
        ImageFormat::CcittFax if ccitt_columns(dict, doc) != Some(image.width) => return None,
        ImageFormat::CcittFax | ImageFormat::Jbig2 => true,
        _ => info.is_mask,
    };
    if is_bilevel && image.components != 1 {
        return None;
    }
    let decoded_len = image.data.len();
    if is_bilevel && image.bpc == 8 {
        image.data = packed(&image.data, image.width as usize);
        image.bpc = 1;
    }
    let len = row_bytes(&image) * image.height as usize;
    if len.saturating_sub(image.data.len()) > MAX_MISSING_DATA {
        return None;
    }
    image.data.resize(len, 0);
    image.decode = image
        .decode
        .filter(|limits| limits.len() == 2 * image.components as usize);
    Some(Samples {
        image,
        is_stencil: info.is_mask,
        cost: decoded_len.max(len),
    })
}

fn packed(samples: &[u8], width: usize) -> Vec<u8> {
    let pack = |samples: &[u8]| {
        let bits = samples.iter().enumerate();
        bits.fold(0, |byte, (i, &sample)| byte | (sample >> 7) << (7 - i))
    };
    samples
        .chunks(width)
        .flat_map(|row| row.chunks(8).map(pack))
        .collect()
}

fn row_bytes(image: &DecodedImage) -> usize {
    (image.width as usize * image.components as usize * image.bpc as usize).div_ceil(8)
}

fn stored(image: &DecodedImage, source: &PdfDict, is_stencil: bool) -> Option<PdfObject> {
    let (mut dict, data) = make_stream(&image.data, true);
    let mut set = |key: &[u8], value: PdfObject| dict.insert(key.to_vec(), value);
    set(b"Type", PdfObject::Name(b"XObject".to_vec()));
    set(b"Subtype", PdfObject::Name(b"Image".to_vec()));
    set(b"Width", PdfObject::Integer(i64::from(image.width)));
    set(b"Height", PdfObject::Integer(i64::from(image.height)));
    set(
        b"BitsPerComponent",
        PdfObject::Integer(i64::from(image.bpc)),
    );
    if is_stencil {
        set(b"ImageMask", PdfObject::Bool(true));
    } else {
        let components = image.components as usize;
        let space = source
            .get(b"ColorSpace")
            .filter(|_| image.color_space.num_components() == components);
        let space = match (space, components) {
            (Some(space), _) => space.clone(),
            (None, 1) => PdfObject::Name(b"DeviceGray".to_vec()),
            (None, 3) => PdfObject::Name(b"DeviceRGB".to_vec()),
            (None, 4) => PdfObject::Name(b"DeviceCMYK".to_vec()),
            _ => return None,
        };
        set(b"ColorSpace", space);
    }
    if let Some(decode) = &image.decode {
        let limits = decode.iter().map(|&limit| PdfObject::Real(limit)).collect();
        set(b"Decode", PdfObject::Array(limits));
    }
    for key in KEPT_ENTRIES {
        if let Some(value) = source.get(key) {
            set(key, value.clone());
        }
    }
    Some(PdfObject::Stream { dict, data })
}

fn overwrite(
    image: &mut DecodedImage,
    placement: &Matrix,
    redactions: &[RedactInfo],
    color: Option<&AnnotColor>,
) -> Option<usize> {
    let size = (image.width as usize, image.height as usize);
    let row_bytes = row_bytes(image);
    let most = size.0 * size.1 + MAX_OVERDRAW;
    let mut overwritten = 0;
    for info in redactions {
        let mut pixel = None;
        for area in &info.areas {
            for (row, columns) in covered_pixels(size, placement, area) {
                overwritten += columns.len() + 1;
                if columns.is_empty() {
                    continue;
                }
                let pixel =
                    pixel.get_or_insert_with(|| Pixel::new(image, color.unwrap_or(&info.color)));
                pixel.fill(&mut image.data[row * row_bytes..][..row_bytes], columns);
            }
            if overwritten > most {
                return None;
            }
        }
    }
    Some(overwritten)
}

struct Pixel {
    bits: Vec<bool>,
    eight: Vec<u8>,
}

impl Pixel {
    fn new(image: &DecodedImage, color: &AnnotColor) -> Self {
        let bits: Vec<bool> = pixel_samples(image, color)
            .into_iter()
            .flat_map(|sample| (0..image.bpc).rev().map(move |bit| sample >> bit & 1 == 1))
            .collect();
        let byte = |bits: &[bool]| bits.iter().fold(0, |byte, &bit| byte << 1 | u8::from(bit));
        let eight = bits.repeat(8).chunks(8).map(byte).collect();
        Self { bits, eight }
    }

    fn fill(&self, row: &mut [u8], columns: Range<usize>) {
        let first = columns.start.next_multiple_of(8).min(columns.end);
        let last = (columns.end / 8 * 8).max(first);
        let size = self.bits.len();
        for eight in row[first * size / 8..last * size / 8].chunks_exact_mut(size) {
            eight.copy_from_slice(&self.eight);
        }
        for column in (columns.start..first).chain(last..columns.end) {
            for (at, &bit) in (column * size..).zip(&self.bits) {
                let mask = 0x80 >> (at % 8);
                if bit {
                    row[at / 8] |= mask;
                } else {
                    row[at / 8] &= !mask;
                }
            }
        }
    }
}

fn covered_pixels(
    (width, height): (usize, usize),
    placement: &Matrix,
    area: &Area,
) -> Vec<(usize, Range<usize>)> {
    let Some(corners) = in_pixels((width, height), placement, area) else {
        return (0..height).map(|row| (row, 0..width)).collect();
    };
    let next = corners.iter().cycle().skip(1);
    let sides: Vec<(Point, Point)> = corners.iter().copied().zip(next.copied()).collect();
    let rows = cells(corners.iter().map(|corner| corner.1), height);
    rows.map(|row| {
        let (top, bottom) = (row as f64, (row + 1) as f64);
        let across = sides.iter().flat_map(|&(from, to)| {
            let inside = (top..=bottom).contains(&from.1).then_some(from.0);
            let crossings = [top, bottom].map(|line| {
                let crosses = (from.1 < line) != (to.1 < line);
                crosses.then(|| from.0 + (line - from.1) / (to.1 - from.1) * (to.0 - from.0))
            });
            inside.into_iter().chain(crossings.into_iter().flatten())
        });
        (row, cells(across, width))
    })
    .collect()
}

fn in_pixels(size: (usize, usize), placement: &Matrix, area: &Area) -> Option<Vec<Point>> {
    let square = unit_square(placement);
    let [origin, right, _, up] = square;
    if is_flat(&square) {
        return None;
    }
    let surface = turn(origin, right, up);
    let to_pixels = |&corner: &Point| {
        let across = turn(origin, corner, up) / surface;
        let upwards = turn(origin, right, corner) / surface;
        (
            on_edge(across * size.0 as f64),
            on_edge((1.0 - upwards) * size.1 as f64),
        )
    };
    let corners: Vec<Point> = area.corners.iter().map(to_pixels).collect();
    let is_finite = corners.iter().all(|(x, y)| x.is_finite() && y.is_finite());
    is_finite.then_some(corners)
}

fn on_edge(position: f64) -> f64 {
    let edge = position.round();
    if (position - edge).abs() < 1e-6 {
        edge
    } else {
        position
    }
}

fn cells(positions: impl Iterator<Item = f64>, count: usize) -> Range<usize> {
    let (low, high) = positions.fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), at| {
        (low.min(at), high.max(at))
    });
    let first = on_edge(low).floor();
    let end = on_edge(high).ceil().max(first + 1.0);
    let within = |cell: f64| cell.clamp(0.0, count as f64) as usize;
    within(first)..within(end)
}

fn pixel_samples(image: &DecodedImage, color: &AnnotColor) -> Vec<u32> {
    let n = image.components as usize;
    let max = (1_u32 << image.bpc) - 1;
    let space = image.sample_space(n);
    let decode = image.decode_ranges(&space, n, f64::from(max));
    let (limits, _) = decode.as_chunks::<2>();
    let rgb = match *color {
        AnnotColor::Gray(gray) => [gray; 3],
        AnnotColor::Rgb(r, g, b) => [r, g, b],
        AnnotColor::Cmyk(c, m, y, k) => cmyk_to_rgb(c, m, y, k),
    };
    let components = match &space {
        ColorSpace::DeviceGray | ColorSpace::CalGray { .. } => {
            vec![0.3 * rgb[0] + 0.59 * rgb[1] + 0.11 * rgb[2]]
        }
        ColorSpace::DeviceRGB | ColorSpace::CalRGB { .. } => rgb.to_vec(),
        ColorSpace::DeviceCMYK => match *color {
            AnnotColor::Cmyk(c, m, y, k) => vec![c, m, y, k],
            _ => rgb_to_cmyk(rgb[0], rgb[1], rgb[2]).to_vec(),
        },
        ColorSpace::Lab { .. } => rgb_to_lab(rgb).to_vec(),
        _ => return nearest_samples(&space, limits, max, rgb),
    };
    let to_sample = |(component, &[low, high]): (f64, &[f64; 2])| {
        ((component - low) / (high - low) * f64::from(max)).round() as u32
    };
    components
        .into_iter()
        .zip(limits)
        .map(to_sample)
        .map(|sample| sample.min(max))
        .collect()
}

fn nearest_samples(space: &ColorSpace, limits: &[[f64; 2]], max: u32, rgb: [f64; 3]) -> Vec<u32> {
    let mut nearest = vec![max; limits.len()];
    if limits.len() > MAX_COMPONENTS {
        return nearest;
    }
    let distance = |samples: &[u32]| {
        let components = samples
            .iter()
            .zip(limits)
            .map(|(&sample, [low, high])| low + f64::from(sample) / f64::from(max) * (high - low))
            .collect::<Vec<f64>>();
        if let ColorSpace::Indexed { hival, .. } = space
            && components[0].round() > f64::from(*hival)
        {
            return f64::INFINITY;
        }
        let shown = Color { components }.to_rgb(space);
        let apart = shown.iter().zip(rgb).map(|(a, b)| (a - b) * (a - b));
        apart.sum::<f64>()
    };
    let (steps, rounds) = if limits.len() == 1 { (255, 1) } else { (8, 2) };
    let steps = max.min(steps);
    let mut least = distance(&nearest);
    for component in (0..limits.len()).cycle().take(rounds * limits.len()) {
        for step in 0..=steps {
            let mut samples = nearest.clone();
            samples[component] = (u64::from(max) * u64::from(step) / u64::from(steps)) as u32;
            let apart = distance(&samples);
            if apart < least {
                (nearest, least) = (samples, apart);
            }
        }
    }
    nearest
}

// IEC 61966-2-1 and ISO 32000-1 §8.6.5.4
fn rgb_to_lab(rgb: [f64; 3]) -> [f64; 3] {
    let [r, g, b] = rgb.map(|v| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    let of_white = |weights: [f64; 3]| {
        let value = weights[0] * r + weights[1] * g + weights[2] * b;
        let value = value / weights.iter().sum::<f64>();
        if value > (6.0_f64 / 29.0).powi(3) {
            value.cbrt()
        } else {
            value * 841.0 / 108.0 + 4.0 / 29.0
        }
    };
    let x = of_white([0.4124, 0.3576, 0.1805]);
    let y = of_white([0.2126, 0.7152, 0.0722]);
    let z = of_white([0.0193, 0.1192, 0.9505]);
    [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}
