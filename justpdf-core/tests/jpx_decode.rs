//! `image::decode_image` decodes `JPXDecode` images through justjp2: every
//! component on the image's grid, as 8-bit samples.

use std::io::Write;

use justpdf_core::PdfDocument;
use justpdf_core::error::JustPdfError;
use justpdf_core::image::{DecodedImage, decode_image};
use justpdf_core::object::{PdfDict, PdfObject};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/jpx/");

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{FIXTURES}{name}")).unwrap()
}

fn doc() -> PdfDocument {
    let objs: [&[u8]; 3] = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>",
    ];
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        writeln!(out, "{} 0 obj", i + 1).unwrap();
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    write!(out, "xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).unwrap();
    for off in offsets {
        writeln!(out, "{off:010} 00000 n ").unwrap();
    }
    write!(
        out,
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        objs.len() + 1
    )
    .unwrap();
    PdfDocument::from_bytes(out).unwrap()
}

fn decode_jpx(data: &[u8], cs: &[u8]) -> Result<DecodedImage, JustPdfError> {
    let mut d = PdfDict::new();
    d.insert(b"Type".to_vec(), PdfObject::Name(b"XObject".to_vec()));
    d.insert(b"Subtype".to_vec(), PdfObject::Name(b"Image".to_vec()));
    d.insert(b"Width".to_vec(), PdfObject::Integer(1));
    d.insert(b"Height".to_vec(), PdfObject::Integer(1));
    d.insert(b"ColorSpace".to_vec(), PdfObject::Name(cs.to_vec()));
    d.insert(b"Filter".to_vec(), PdfObject::Name(b"JPXDecode".to_vec()));
    decode_image(data, &d, &doc())
}

/// The samples of a binary PGM or PPM file of maxval 255.
fn pnm(data: &[u8]) -> (u32, u32, Vec<u8>) {
    let mut fields = Vec::new();
    let mut i = 0;
    while fields.len() < 4 {
        if data[i] == b'#' {
            while data[i] != b'\n' {
                i += 1;
            }
        } else if data[i].is_ascii_whitespace() {
            i += 1;
        } else {
            let start = i;
            while !data[i].is_ascii_whitespace() {
                i += 1;
            }
            fields.push(String::from_utf8(data[start..i].to_vec()).unwrap());
        }
    }
    assert_eq!(fields[3], "255");
    let (w, h) = (fields[1].parse().unwrap(), fields[2].parse().unwrap());
    (w, h, data[i + 1..].to_vec())
}

/// One component of a PGX file: `PG ML <sign><depth> <w> <h>`, big-endian.
struct Pgx {
    width: usize,
    depth: u32,
    signed: bool,
    samples: Vec<i32>,
}

fn pgx(name: &str) -> Pgx {
    let data = fixture(name);
    let end = data.iter().position(|&b| b == b'\n').unwrap();
    let header = String::from_utf8(data[..end].to_vec()).unwrap();
    let f: Vec<&str> = header.split_whitespace().collect();
    let signed = f[2] == "-";
    let depth: u32 = f[3].parse().unwrap();
    let (w, h): (usize, usize) = (f[4].parse().unwrap(), f[5].parse().unwrap());
    let bytes = if depth > 8 { 2 } else { 1 };
    let body = &data[end + 1..];
    assert_eq!(body.len(), w * h * bytes);
    let samples = body
        .chunks(bytes)
        .map(|b| {
            let u = b.iter().fold(0u32, |v, &x| v << 8 | u32::from(x));
            if signed && u >> (bytes * 8 - 1) & 1 == 1 {
                u as i32 - (1 << (bytes * 8))
            } else {
                u as i32
            }
        })
        .collect();
    Pgx {
        width: w,
        depth,
        signed,
        samples,
    }
}

fn to_8_bits(v: i32, depth: u32, signed: bool) -> u8 {
    let max = (1i64 << depth) - 1;
    let v = i64::from(v) + if signed { 1 << (depth - 1) } else { 0 };
    ((v * 255 + max / 2) / max) as u8
}

#[test]
fn a_reversible_rgb_codestream_decodes_to_openjpegs_samples() {
    let image = decode_jpx(&fixture("rgb_lossless.j2k"), b"DeviceRGB").unwrap();
    let (w, h, samples) = pnm(&fixture("rgb_lossless.ppm"));
    assert_eq!((image.width, image.height, image.components), (w, h, 3));
    assert_eq!(image.bpc, 8);
    assert_eq!(image.data, samples);
}

#[test]
fn an_irreversible_rgb_codestream_decodes_within_1_of_openjpegs_samples() {
    let image = decode_jpx(&fixture("rgb_lossy.j2k"), b"DeviceRGB").unwrap();
    let (_, _, samples) = pnm(&fixture("rgb_lossy.ppm"));
    assert_eq!(image.data.len(), samples.len());
    for (a, b) in image.data.iter().zip(&samples) {
        assert!(a.abs_diff(*b) <= 1, "{a} against {b}");
    }
}

#[test]
fn a_jp2_file_decodes_to_openjpegs_samples() {
    let image = decode_jpx(&fixture("gray_lossless.jp2"), b"DeviceGray").unwrap();
    let (w, h, samples) = pnm(&fixture("gray_lossless.pgm"));
    assert_eq!((image.width, image.height, image.components), (w, h, 1));
    assert_eq!(image.data, samples);
}

/// Each pixel (x, y) of an image area at (x0, y0) takes, from a component
/// sub-sampled by (dx, dy), the sample at grid point
/// (floor((x0 + x) / dx), floor((y0 + y) / dy)), no less than its first.
fn assert_upsampled(fixture_name: &str, origin: (u32, u32), steps: &[(u32, u32)]) {
    let image = decode_jpx(&fixture(&format!("{fixture_name}.j2k")), b"DeviceRGB").unwrap();
    let n = steps.len();
    assert_eq!(image.components as usize, n);
    for (c, &(dx, dy)) in steps.iter().enumerate() {
        let comp = pgx(&format!("{fixture_name}_{c}.pgx"));
        let (first_x, first_y) = (origin.0.div_ceil(dx), origin.1.div_ceil(dy));
        for y in 0..image.height {
            for x in 0..image.width {
                let sx = ((origin.0 + x) / dx).max(first_x) - first_x;
                let sy = ((origin.1 + y) / dy).max(first_y) - first_y;
                let want = comp.samples[sy as usize * comp.width + sx as usize] as u8;
                let got = image.data[((y * image.width + x) as usize) * n + c];
                assert_eq!(got, want, "component {c} at ({x}, {y})");
            }
        }
    }
}

#[test]
fn sub_sampled_components_are_repeated_over_the_image_grid() {
    assert_upsampled("sub_420", (0, 0), &[(1, 1), (2, 2), (2, 2)]);
}

#[test]
fn sub_sampled_components_of_an_offset_image_area_line_up_on_the_reference_grid() {
    assert_upsampled("sub_offset_cprl", (5, 3), &[(1, 1), (2, 2), (3, 2)]);
    let image = decode_jpx(&fixture("sub_offset_cprl.j2k"), b"DeviceRGB").unwrap();
    assert_eq!((image.width, image.height), (61, 45));
    let third = pgx("sub_offset_cprl_2.pgx");
    let at = |x: u32, y: u32| image.data[((y * image.width + x) as usize) * 3 + 2];
    // Grid x 5 lies left of the first sample (x 6); grid x 9 is the second.
    assert_eq!(at(0, 0), third.samples[0] as u8);
    assert_eq!(at(1, 0), third.samples[0] as u8);
    assert_eq!(at(4, 0), third.samples[1] as u8);
    assert_eq!(at(3, 0), third.samples[0] as u8);
}

#[test]
fn each_depth_and_sign_is_scaled_to_8_bits() {
    let image = decode_jpx(&fixture("depths.j2k"), b"DeviceCMYK").unwrap();
    let steps = [(1, 1), (1, 1), (2, 1), (1, 2)];
    let want_depths = [(12, false), (8, true), (4, false), (16, true)];
    assert_eq!(image.components, 4);
    for (c, &(dx, dy)) in steps.iter().enumerate() {
        let comp = pgx(&format!("depths_{c}.pgx"));
        assert_eq!((comp.depth, comp.signed), want_depths[c]);
        for y in 0..image.height {
            for x in 0..image.width {
                let v = comp.samples[(y / dy) as usize * comp.width + (x / dx) as usize];
                let got = image.data[((y * image.width + x) as usize) * 4 + c];
                assert_eq!(
                    got,
                    to_8_bits(v, comp.depth, comp.signed),
                    "component {c} at ({x}, {y})"
                );
            }
        }
    }
    assert_eq!(to_8_bits(4095, 12, false), 255);
    assert_eq!(to_8_bits(-128, 8, true), 0);
    assert_eq!(to_8_bits(127, 8, true), 255);
    assert_eq!(to_8_bits(15, 4, false), 255);
    assert_eq!(to_8_bits(-32768, 16, true), 0);
}

/// `rgb_lossless.j2k` with its image and tile size set to `size` square.
fn rgb_claiming(size: u32) -> Vec<u8> {
    let mut data = fixture("rgb_lossless.j2k");
    assert_eq!(data[2..4], [0xFF, 0x51]);
    for at in [8, 12, 24, 28] {
        data[at..at + 4].copy_from_slice(&size.to_be_bytes());
    }
    data
}

#[test]
fn a_codestream_needing_more_than_the_limit_is_refused_before_it_allocates() {
    let err = decode_jpx(&rgb_claiming(50_000), b"DeviceRGB").unwrap_err();
    match err {
        JustPdfError::StreamDecode { filter, detail } => {
            assert_eq!(filter, "JPXDecode");
            assert!(detail.contains("2147483647"), "{detail}");
        }
        other => panic!("{other:?}"),
    }
}
