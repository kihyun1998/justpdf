//! `image::decode_image` decodes `JPXDecode` images through justjp2: every
//! component on the image's grid, as 8-bit samples.

use std::io::Write;

use justpdf_core::PdfDocument;
use justpdf_core::error::JustPdfError;
use justpdf_core::image::{DecodedImage, decode_image};
use justpdf_core::object::{IndirectRef, PdfDict, PdfObject};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/jpx/");

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{FIXTURES}{name}")).unwrap()
}

fn doc() -> PdfDocument {
    let objs: [&[u8]; 5] = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>",
        b"1",
        b"true",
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
    decode_with(data, &[(b"ColorSpace", PdfObject::Name(cs.to_vec()))])
}

fn decode_with(data: &[u8], entries: &[(&[u8], PdfObject)]) -> Result<DecodedImage, JustPdfError> {
    let mut d = PdfDict::new();
    d.insert(b"Type".to_vec(), PdfObject::Name(b"XObject".to_vec()));
    d.insert(b"Subtype".to_vec(), PdfObject::Name(b"Image".to_vec()));
    d.insert(b"Width".to_vec(), PdfObject::Integer(1));
    d.insert(b"Height".to_vec(), PdfObject::Integer(1));
    d.insert(b"Filter".to_vec(), PdfObject::Name(b"JPXDecode".to_vec()));
    for (key, value) in entries {
        d.insert(key.to_vec(), value.clone());
    }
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

// ---- Opacity and the file's own colour space (#230) -----------------------

/// `cdef_alpha.jp2`, sRGB and an opacity channel, with its enumerated colour
/// space set to `space`.
fn rgba_in_space(space: u32) -> Vec<u8> {
    let mut data = fixture("cdef_alpha.jp2");
    let colr = data.windows(4).position(|w| w == b"colr").unwrap();
    let at = colr + 7;
    assert_eq!(data[at..at + 4], 16u32.to_be_bytes());
    data[at..at + 4].copy_from_slice(&space.to_be_bytes());
    data
}

/// The codestream of `cdef_alpha.jp2`: four channels, none marked as opacity.
fn rgba_codestream() -> Vec<u8> {
    let data = fixture("cdef_alpha.jp2");
    let jp2c = data.windows(4).position(|w| w == b"jp2c").unwrap();
    data[jp2c + 4..].to_vec()
}

/// OpenJPEG's decode of `cdef_alpha.jp2`: its colours, interleaved, and its
/// opacity.
fn rgba_reference() -> (Vec<u8>, Vec<u8>) {
    let channel = |c| pgx(&format!("cdef_alpha_{c}.pgx")).samples;
    let [r, g, b, a] = [0, 1, 2, 3].map(channel);
    let color = (0..r.len()).flat_map(|i| [r[i], g[i], b[i]].map(|v| v as u8));
    (color.collect(), a.iter().map(|&v| v as u8).collect())
}

fn device(name: &[u8]) -> (&'static [u8], PdfObject) {
    (b"ColorSpace", PdfObject::Name(name.to_vec()))
}

fn smask_in_data(code: i64) -> (&'static [u8], PdfObject) {
    (b"SMaskInData", PdfObject::Integer(code))
}

#[test]
fn an_opacity_channel_is_kept_out_of_the_colours_and_used_when_smask_in_data_says_so() {
    let (color, opacity) = rgba_reference();
    let jp2 = fixture("cdef_alpha.jp2");
    let codestream = rgba_codestream();
    let rgb = || device(b"DeviceRGB");
    for (name, data, entries, has_mask) in [
        ("jp2", &jp2, vec![rgb()], false),
        ("jp2, 0", &jp2, vec![rgb(), smask_in_data(0)], false),
        ("jp2, 1", &jp2, vec![rgb(), smask_in_data(1)], true),
        ("jp2, no space", &jp2, vec![], false),
        ("jp2, no space, 1", &jp2, vec![smask_in_data(1)], true),
        ("codestream", &codestream, vec![rgb()], false),
        (
            "codestream, 1",
            &codestream,
            vec![rgb(), smask_in_data(1)],
            true,
        ),
        (
            "codestream, no space, 1",
            &codestream,
            vec![smask_in_data(1)],
            true,
        ),
    ] {
        let image = decode_with(data, &entries).unwrap();
        assert_eq!(image.components, 3, "{name}");
        assert!(image.data == color, "{name}: colours");
        assert!(image.to_rgb8() == color, "{name}: RGB");
        assert!(
            image.soft_mask == has_mask.then(|| opacity.clone()),
            "{name}: opacity"
        );
    }
}

#[test]
fn an_indirect_smask_in_data_is_followed() {
    let one = PdfObject::Reference(IndirectRef {
        obj_num: 4,
        gen_num: 0,
    });
    let image = decode_with(&fixture("cdef_alpha.jp2"), &[(b"SMaskInData", one)]).unwrap();
    assert!(image.soft_mask.is_some());
}

#[test]
fn four_channels_nothing_describes_are_cmyk() {
    let image = decode_with(&rgba_codestream(), &[]).unwrap();
    assert_eq!((image.components, image.soft_mask), (4, None));
}

#[test]
fn colours_preblended_with_black_are_divided_by_their_opacity() {
    let (color, opacity) = rgba_reference();
    let image = decode_with(&fixture("cdef_alpha.jp2"), &[smask_in_data(2)]).unwrap();
    for (i, (&got, &blended)) in image.data.iter().zip(&color).enumerate() {
        let want = match opacity[i / 3] {
            0 => blended,
            a => (f64::from(blended) * 255.0 / f64::from(a))
                .round()
                .min(255.0) as u8,
        };
        assert_eq!(got, want, "sample {i} at opacity {}", opacity[i / 3]);
    }
    assert!(image.soft_mask == Some(opacity));
}

#[test]
fn sycc_is_converted_to_rgb_whatever_the_dictionary_says() {
    let (ycc, _) = rgba_reference();
    let clamped = |v: f64| v.round().clamp(0.0, 255.0) as u8;
    let want: Vec<u8> = ycc
        .chunks(3)
        .flat_map(|p| {
            let [y, cb, cr] = [
                f64::from(p[0]),
                f64::from(p[1]) - 128.0,
                f64::from(p[2]) - 128.0,
            ];
            [
                clamped(y + 1.402 * cr),
                clamped(y - 0.344136 * cb - 0.714136 * cr),
                clamped(y + 1.772 * cb),
            ]
        })
        .collect();
    let sycc = rgba_in_space(18);
    for entries in [vec![], vec![device(b"DeviceRGB")]] {
        let image = decode_with(&sycc, &entries).unwrap();
        for (i, (got, want)) in image.to_rgb8().iter().zip(&want).enumerate() {
            assert!(got.abs_diff(*want) <= 1, "sample {i}: {got}, want {want}");
        }
    }
}

#[test]
fn the_files_own_colour_space_says_how_many_channels_are_colours() {
    let channels = |space, entries: &[_]| {
        let image = decode_with(&rgba_in_space(space), entries).unwrap();
        (image.components, image.is_gray())
    };
    assert_eq!(channels(16, &[]), (3, false));
    assert_eq!(channels(17, &[]), (1, true));
    assert_eq!(channels(17, &[device(b"DeviceRGB")]), (3, false));
    assert_eq!(channels(99, &[]), (3, false));
    assert_eq!(channels(16, &[device(b"DeviceGray")]), (3, false));
}

// ---- /Decode (#489) --------------------------------------------------------

/// ISO 32000-1 §7.4.9: "Decode shall be ignored, except in the case where the
/// image is treated as a mask".
#[test]
fn decode_counts_only_for_an_image_mask() {
    let (_, _, gray) = pnm(&fixture("gray_lossless.pgm"));
    let (_, _, rgb) = pnm(&fixture("rgb_lossless.ppm"));
    let in_rgb = |samples: &[u8], of: fn(u8) -> u8| -> Vec<u8> {
        samples.iter().flat_map(|&v| [of(v); 3]).collect()
    };
    let as_stored = in_rgb(&gray, |v| v);
    let inverted = in_rgb(&gray, |v| 255 - v);
    let decode = |channels: usize| -> (&'static [u8], PdfObject) {
        let ranges = [1, 0].repeat(channels);
        let values = ranges.into_iter().map(PdfObject::Integer).collect();
        (b"Decode", PdfObject::Array(values))
    };
    let image_mask = |value: PdfObject| -> (&'static [u8], PdfObject) { (b"ImageMask", value) };
    let by_reference = PdfObject::Reference(IndirectRef {
        obj_num: 5,
        gen_num: 0,
    });
    let gray_image = || vec![device(b"DeviceGray"), decode(1)];
    for (name, fixture_name, entries, want) in [
        (
            "RGB",
            "rgb_lossless.j2k",
            vec![device(b"DeviceRGB"), decode(3)],
            &rgb,
        ),
        ("gray", "gray_lossless.jp2", gray_image(), &as_stored),
        (
            "/ImageMask false",
            "gray_lossless.jp2",
            [gray_image(), vec![image_mask(PdfObject::Bool(false))]].concat(),
            &as_stored,
        ),
        (
            "/ImageMask true",
            "gray_lossless.jp2",
            [gray_image(), vec![image_mask(PdfObject::Bool(true))]].concat(),
            &inverted,
        ),
        (
            "/ImageMask 5 0 R",
            "gray_lossless.jp2",
            [gray_image(), vec![image_mask(by_reference)]].concat(),
            &inverted,
        ),
    ] {
        let image = decode_with(&fixture(fixture_name), &entries).unwrap();
        assert!(image.to_rgb8() == *want, "{name}");
    }
}
