//! What `compress_pdf` keeps of an image's dictionary when it re-encodes the
//! image as a JPEG, by recompression and by grayscale conversion (#421).

#[path = "common/fixture.rs"]
mod fixture;
#[path = "common/pdf.rs"]
mod pdf;

use justpdf_core::PdfDocument;
use justpdf_core::object::{IndirectRef, PdfDict, PdfObject, parse_object};
use justpdf_core::tokenizer::Tokenizer;
use justpdf_core::writer::{CompressOptions, CompressStats, compress_pdf};

const STAGES: [(Stage, &str); 2] = [
    (Stage::Recompress, "/DeviceRGB"),
    (Stage::Grayscale, "/DeviceGray"),
];

#[derive(Debug, Clone, Copy, PartialEq)]
enum Stage {
    Recompress,
    Grayscale,
}

const RGB_IMAGE: &str = "/Type /XObject /Subtype /Image /Width 64 /Height 64 \
     /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /ASCIIHexDecode";

fn red_samples() -> String {
    format!("{}>", "FF0000".repeat(64 * 64))
}

fn dict(source: &str) -> PdfDict {
    match parse_object(&mut Tokenizer::new(source.as_bytes())).unwrap() {
        PdfObject::Dict(dict) => dict,
        other => panic!("not a dictionary: {other:?}"),
    }
}

type Image = (PdfDict, Vec<u8>);

fn image_of(file: Vec<u8>) -> Image {
    let image = IndirectRef {
        obj_num: 5,
        gen_num: 0,
    };
    match PdfDocument::from_bytes(file)
        .unwrap()
        .resolve(&image)
        .unwrap()
    {
        PdfObject::Stream { mut dict, data } => {
            dict.remove(b"Length");
            (dict, data)
        }
        other => panic!("object 5 is {other:?}"),
    }
}

fn run(
    stage: Stage,
    entries: &str,
    data: &str,
    others: &[(u32, &str)],
) -> (Image, Image, CompressStats) {
    let image = format!(
        "<< {entries} /Length {} >>\nstream\n{data}\nendstream",
        data.len()
    );
    let mut objects = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] \
             /Resources << /XObject << /Im0 5 0 R >> >> /Contents 4 0 R >>",
        ),
        (
            4,
            "<< /Length 31 >>\nstream\nq 100 0 0 100 0 0 cm /Im0 Do Q\nendstream",
        ),
        (5, &image),
    ];
    objects.extend_from_slice(others);
    let file = pdf::pdf(&objects);
    let options = CompressOptions {
        jpeg_quality: (stage == Stage::Recompress).then_some(75),
        grayscale: stage == Stage::Grayscale,
        structural: false,
        compress_streams: false,
        ..CompressOptions::preset_low()
    };
    let (output, stats) = compress_pdf(&file, &options).unwrap();
    (image_of(file), image_of(output), stats)
}

fn assert_reencoded(stage: Stage, stats: &CompressStats) {
    let reencoded = match stage {
        Stage::Recompress => stats.images_recompressed,
        Stage::Grayscale => stats.images_grayscaled,
    };
    assert_eq!(reencoded, 1, "{stage:?}");
}

fn assert_left_alone(entries: &str, data: &str, others: &[(u32, &str)]) {
    for (stage, _) in STAGES {
        let (before, after, stats) = run(stage, entries, data, others);
        assert_eq!(after.0, before.0, "{stage:?}");
        assert!(after.1 == before.1, "{stage:?}: the data changed");
        let skipped = usize::from(stage == Stage::Recompress);
        assert_eq!(
            (
                stats.images_recompressed,
                stats.images_grayscaled,
                stats.images_skipped
            ),
            (0, 0, skipped),
            "{stage:?}"
        );
    }
}

#[test]
fn a_reencoded_image_keeps_the_keys_that_do_not_describe_its_samples() {
    let kept = "/OC 6 0 R /Interpolate true /Intent /Perceptual /Metadata 7 0 R \
         /Alternates [<< /Image 8 0 R >>] /StructParent 3 /Name /Im0 /ID (web) \
         /ImageMask false /Custom 1";
    let entries = format!("{RGB_IMAGE} {kept}");
    for (stage, color_space) in STAGES {
        let (_, (after, data), stats) = run(stage, &entries, &red_samples(), &[]);
        assert_reencoded(stage, &stats);
        assert_eq!(
            after,
            dict(&format!(
                "<< /Type /XObject /Subtype /Image /Width 64 /Height 64 \
                 /ColorSpace {color_space} /BitsPerComponent 8 /Filter /DCTDecode {kept} >>"
            )),
            "{stage:?}"
        );
        assert!(data.starts_with(&[0xFF, 0xD8]), "{stage:?}: not a JPEG");
    }
}

#[test]
fn a_reencoded_image_keeps_its_stencil_mask() {
    let entries = format!("{RGB_IMAGE} /Mask 9 0 R");
    let stencil = "<< /Type /XObject /Subtype /Image /ImageMask true /Width 8 /Height 1 \
         /BitsPerComponent 1 /Length 1 >>\nstream\n0\nendstream";
    for (stage, _) in STAGES {
        let (before, (after, _), stats) = run(stage, &entries, &red_samples(), &[(9, stencil)]);
        assert_reencoded(stage, &stats);
        assert!(before.0.get_ref(b"Mask").is_some());
        assert_eq!(after.get(b"Mask"), before.0.get(b"Mask"), "{stage:?}");
    }
}

#[test]
fn an_image_with_a_colour_key_mask_is_left_alone() {
    let color_key = "[0 10 0 10 0 10]";
    assert_left_alone(
        &format!("{RGB_IMAGE} /Mask {color_key} /OC 6 0 R /Interpolate true"),
        &red_samples(),
        &[],
    );
    assert_left_alone(
        &format!("{RGB_IMAGE} /Mask 9 0 R"),
        &red_samples(),
        &[(9, color_key)],
    );
}

#[test]
fn a_stencil_or_an_image_with_a_soft_mask_is_left_alone() {
    let stencil_samples = format!("{}>", "0F".repeat(64 * 64));
    assert_left_alone(
        "/Subtype /Image /ImageMask true /Width 512 /Height 64 /Filter /ASCIIHexDecode",
        &stencil_samples,
        &[],
    );
    assert_left_alone(&format!("{RGB_IMAGE} /SMask 9 0 R"), &red_samples(), &[]);
    assert_left_alone(
        "/Subtype /Image /ImageMask 9 0 R /Width 512 /Height 64 /BitsPerComponent 1 \
         /Filter /ASCIIHexDecode",
        &stencil_samples,
        &[(9, "true")],
    );
}

#[test]
fn a_referenced_decode_is_applied_before_it_is_removed() {
    let red_to_black: [(&str, &[(u32, &str)]); 2] = [
        ("9 0 R", &[(9, "[1 0 0 1 0 1]")]),
        ("[9 0 R 8 0 R 0 1 0 1]", &[(8, "0"), (9, "1")]),
    ];
    for (decode, others) in red_to_black {
        let entries = format!("{RGB_IMAGE} /Decode {decode}");
        for (stage, _) in STAGES {
            let (_, (after, data), stats) = run(stage, &entries, &red_samples(), others);
            assert_reencoded(stage, &stats);
            assert_eq!(after.get(b"Decode"), None, "{stage:?}: {decode}");
            let pixel = image::load_from_memory(&data).unwrap().to_rgb8()[(32, 32)].0;
            assert!(
                pixel.iter().all(|&c| c < 8),
                "{stage:?}: {decode}: {pixel:?}"
            );
        }
    }
}

#[test]
fn an_image_whose_filters_are_references_is_decoded_before_it_is_reencoded() {
    let first_row = [[255, 0, 0].repeat(32), [0, 0, 255].repeat(32)].concat();
    let row_like_the_one_above = [vec![2], vec![0; 64 * 3]].concat();
    let rows = [vec![2], first_row, row_like_the_one_above.repeat(63)].concat();
    let entries = "/Type /XObject /Subtype /Image /Width 64 /Height 64 /ColorSpace /DeviceRGB \
         /BitsPerComponent 8 /Filter [9 0 R 10 0 R] /DecodeParms 8 0 R";
    let others = [
        (8, "[null 11 0 R]"),
        (9, "/ASCIIHexDecode"),
        (10, "/FlateDecode"),
        (11, "<< /Predictor 12 /Colors 3 /Columns 64 >>"),
    ];
    let data = hex_of_stored_flate(&rows);
    for (stage, _) in STAGES {
        let (_, (after, jpeg), stats) = run(stage, entries, &data, &others);
        assert_reencoded(stage, &stats);
        assert_eq!(after.get(b"DecodeParms"), None, "{stage:?}");
        let pixels = image::load_from_memory(&jpeg).unwrap().to_rgb8();
        let expected = match stage {
            Stage::Recompress => [[255, 0, 0], [0, 0, 255]],
            Stage::Grayscale => [[76; 3], [29; 3]],
        };
        for y in [4, 60] {
            for (x, want) in [(8, expected[0]), (56, expected[1])] {
                let got = pixels[(x, y)].0;
                assert!(
                    got.iter().zip(want).all(|(&g, w)| g.abs_diff(w) < 8),
                    "{stage:?} ({x}, {y}): {got:?}, expected {want:?}"
                );
            }
        }
    }
}

fn hex_of_stored_flate(bytes: &[u8]) -> String {
    use std::io::Write;
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::none());
    encoder.write_all(bytes).unwrap();
    let stored = encoder.finish().unwrap();
    stored
        .iter()
        .map(|b| format!("{b:02X}"))
        .chain([">".into()])
        .collect()
}

#[test]
fn an_image_whose_data_is_in_an_external_file_is_left_alone() {
    assert_left_alone(
        &format!("{RGB_IMAGE} /F (samples.bin) /FFilter /DCTDecode"),
        &red_samples(),
        &[],
    );
}

const JPX_FILTERS: &str = "/ColorSpace /DeviceRGB /Filter [/ASCIIHexDecode /JPXDecode]";

fn jpx_29_by_23() -> String {
    fixture::fixture("jpx/rgb_lossless.j2k")
        .iter()
        .map(|b| format!("{b:02X}"))
        .chain([">".into()])
        .collect()
}

#[test]
fn a_reencoded_image_is_as_large_as_its_new_samples() {
    let entries = format!("/Subtype /Image /Width 1 /Height 1 {JPX_FILTERS}");
    for (stage, _) in STAGES {
        let (_, (after, _), stats) = run(stage, &entries, &jpx_29_by_23(), &[]);
        assert_reencoded(stage, &stats);
        let size = (after.get_i64(b"Width"), after.get_i64(b"Height"));
        assert_eq!(size, (Some(29), Some(23)), "{stage:?}");
    }
}

#[test]
fn a_jpeg_2000_image_with_its_opacity_in_the_data_is_left_alone() {
    let data = jpx_29_by_23();
    let entries = format!("/Subtype /Image /Width 29 /Height 23 {JPX_FILTERS}");
    for (stage, _) in STAGES {
        let ignored = format!("{entries} /SMaskInData 0");
        assert_reencoded(stage, &run(stage, &ignored, &data, &[]).2);
    }
    for in_data in ["1", "2", "9 0 R"] {
        assert_left_alone(
            &format!("{entries} /SMaskInData {in_data}"),
            &data,
            &[(9, "1")],
        );
    }
}

#[test]
fn a_reencoded_image_drops_the_keys_that_describe_the_old_data() {
    let entries =
        format!("{RGB_IMAGE} /DecodeParms << /Predictor 1 >> /Decode [1 0 1 0 1 0] /DL 12288");
    for (stage, _) in STAGES {
        let (_, (after, _), stats) = run(stage, &entries, &red_samples(), &[]);
        assert_reencoded(stage, &stats);
        for key in ["DecodeParms", "Decode", "DL"] {
            assert_eq!(after.get(key.as_bytes()), None, "{stage:?}: /{key}");
        }
    }
}

#[test]
fn the_decode_of_a_jpeg_2000_image_is_not_applied() {
    let entries = format!("/Subtype /Image /Width 29 /Height 23 {JPX_FILTERS}");
    let inverting = format!("{entries} /Decode [1 0 1 0 1 0]");
    for (stage, _) in STAGES {
        let (_, plain, _) = run(stage, &entries, &jpx_29_by_23(), &[]);
        let (_, after, stats) = run(stage, &inverting, &jpx_29_by_23(), &[]);
        assert_reencoded(stage, &stats);
        assert!(after == plain, "{stage:?}: {:?}", after.0);
    }
}

#[test]
fn an_image_whose_size_and_depth_are_references_is_reencoded_as_if_they_were_direct() {
    let by_reference = RGB_IMAGE
        .replace("/Width 64", "/Width 8 0 R")
        .replace("/Height 64", "/Height 8 0 R")
        .replace("/BitsPerComponent 8", "/BitsPerComponent 9 0 R");
    for (stage, _) in STAGES {
        let (_, direct, _) = run(stage, RGB_IMAGE, &red_samples(), &[]);
        let others = [(8, "64"), (9, "8")];
        let (_, after, stats) = run(stage, &by_reference, &red_samples(), &others);
        assert_reencoded(stage, &stats);
        assert!(after == direct, "{stage:?}: {:?}", after.0);
    }
}

#[test]
fn a_cmyk_image_is_not_recompressed_however_its_space_is_named() {
    let samples = format!("{}>", "00FFFF00".repeat(64 * 64));
    for color_space in ["/DeviceCMYK", "9 0 R"] {
        let entries = RGB_IMAGE.replace("/DeviceRGB", color_space);
        let others = [(9, "/DeviceCMYK")];
        let (before, after, stats) = run(Stage::Recompress, &entries, &samples, &others);
        assert!(after == before, "{color_space}: {:?}", after.0);
        assert_eq!(
            (stats.images_recompressed, stats.images_skipped),
            (0, 1),
            "{color_space}"
        );
    }
}
