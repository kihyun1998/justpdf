#[path = "common/adobe.rs"]
mod adobe;
#[path = "common/exif.rs"]
mod exif;
#[path = "common/jpeg.rs"]
mod jpeg;
#[path = "common/png.rs"]
mod png;

use adobe::adobe;
use exif::{exif, orientation};
use jpeg::{flat_jpeg, segment};
use justpdf_core::writer::{DocumentBuilder, embed_jpeg, embed_png};
use justpdf_core::{IndirectRef, JustPdfError, PdfDict, PdfDocument, PdfObject};
use png::png;

const GRAY: &[&[u8]] = &[&[40], &[200]];

fn embedded(jpeg: &[u8]) -> PdfDocument {
    let mut builder = DocumentBuilder::new();
    embed_jpeg(&mut builder, jpeg).unwrap();
    PdfDocument::from_bytes(builder.build().unwrap()).unwrap()
}

fn image(doc: &PdfDocument) -> (PdfDict, Vec<u8>) {
    let objects = doc.object_refs().map(|r| doc.resolve(&r).unwrap());
    let mut images = objects.filter_map(|object| match object {
        PdfObject::Stream { dict, data } if dict.get_name(b"Subtype") == Some(b"Image") => {
            Some((dict, data))
        }
        _ => None,
    });
    let image = images.next().unwrap();
    assert!(images.next().is_none());
    image
}

fn refusal(jpeg: &[u8]) -> String {
    match embed_jpeg(&mut DocumentBuilder::new(), jpeg) {
        Err(JustPdfError::InvalidImage { detail }) => detail,
        other => panic!("not refused as an image: {other:?}"),
    }
}

#[test]
fn a_jpeg_is_embedded_byte_for_byte() {
    for jpeg in [
        flat_jpeg(0xC0, 2, GRAY, &[]),
        flat_jpeg(0xC1, 2, GRAY, &[]),
        flat_jpeg(0xC2, 2, GRAY, &[]),
        flat_jpeg(0xC0, 2, GRAY, &orientation(6)),
        flat_jpeg(0xC0, 2, GRAY, &[0xFF, 0xFF, 0xFF]),
    ] {
        let (dict, data) = image(&embedded(&jpeg));
        assert_eq!(data, jpeg);
        assert_eq!(dict.get_i64(b"Width"), Some(16));
        assert_eq!(dict.get_i64(b"Height"), Some(8));
        assert_eq!(dict.get_name(b"ColorSpace"), Some(&b"DeviceGray"[..]));
    }
}

#[test]
fn only_a_cmyk_jpeg_with_an_adobe_marker_is_inverted() {
    let decode = |components: usize, segments: &[u8]| {
        let jpeg = flat_jpeg(0xC0, 1, &[&vec![100; components]], segments);
        image(&embedded(&jpeg)).0.get(b"Decode").cloned()
    };
    let inverted = PdfObject::Array(
        [1, 0]
            .repeat(4)
            .into_iter()
            .map(PdfObject::Integer)
            .collect(),
    );
    assert_eq!(decode(4, &adobe(0)), Some(inverted.clone()));
    assert_eq!(decode(4, &adobe(2)), Some(inverted));
    assert_eq!(decode(4, &[]), None);
    assert_eq!(decode(4, &segment(0xEE, b"Other")), None);
    assert_eq!(decode(3, &adobe(1)), None);
    assert_eq!(decode(1, &adobe(0)), None);
}

#[test]
fn a_jpeg_kind_that_dct_decode_does_not_read_is_refused_by_name() {
    let with_sof = |sof| flat_jpeg(sof, 2, GRAY, &[]);
    for (sof, named) in [
        (0xC3, "lossless"),
        (0xC5, "hierarchical"),
        (0xC6, "hierarchical"),
        (0xC7, "lossless"),
        (0xC9, "arithmetic"),
        (0xCA, "arithmetic"),
        (0xCB, "arithmetic"),
        (0xCD, "arithmetic"),
        (0xCE, "arithmetic"),
        (0xCF, "arithmetic"),
    ] {
        let detail = refusal(&with_sof(sof));
        assert!(detail.contains(named), "{sof:X}: {detail}");
        assert!(detail.contains("not supported"), "{sof:X}: {detail}");
    }

    let frame_at = |jpeg: &[u8]| jpeg.windows(2).position(|w| w == [0xFF, 0xC1]).unwrap() + 4;
    let changed = |offset: usize, bytes: &[u8]| {
        let mut jpeg = with_sof(0xC1);
        let at = frame_at(&jpeg) + offset;
        jpeg[at..at + bytes.len()].copy_from_slice(bytes);
        refusal(&jpeg)
    };
    assert!(changed(0, &[12]).contains("12-bit"));
    assert!(changed(1, &[0, 0]).contains("height"));
    assert!(changed(3, &[0, 0]).contains("width"));
    assert!(changed(7, &[0]).contains("sampling"));
    let two = flat_jpeg(0xC0, 1, &[&[1, 2]], &[]);
    assert!(refusal(&two).contains("2 components"));
}

/// A gray JPEG with `bytes` right before its frame header.
fn before_frame(bytes: &[u8]) -> Vec<u8> {
    flat_jpeg(0xC0, 2, GRAY, bytes)
}

#[test]
fn bytes_between_segments_are_skipped_up_to_the_end_of_the_image() {
    embedded(&before_frame(&[0x12, 0xFF, 0x00, 0x34, 0xFF, 0xFF]));
    assert!(refusal(&before_frame(&[0xFF, 0xD9, 0, 2])).contains("ends before"));
}

#[test]
fn a_jpeg_of_two_frames_is_refused() {
    let whole = before_frame(&[]);
    let frame = whole.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
    let length = 2 + usize::from(whole[frame + 3]);
    let twice = before_frame(&whole[frame..frame + length]);
    assert!(refusal(&twice).contains("more than one frame"));
}

#[test]
fn a_jpeg_cut_anywhere_before_its_scan_is_refused() {
    let segments = [orientation(6), adobe(0)].concat();
    let jpeg = flat_jpeg(0xC0, 1, &[&[1, 2, 3, 4]], &segments);
    let scan = jpeg.windows(2).position(|w| w == [0xFF, 0xDA]).unwrap();
    let scan_header = 2 + usize::from(jpeg[scan + 3]);
    for len in 0..scan + scan_header {
        refusal(&jpeg[..len]);
    }
    embedded(&jpeg);
}

#[test]
fn a_jpeg_of_damaged_bytes_never_panics() {
    let segments = [orientation(6), adobe(0)].concat();
    let jpeg = flat_jpeg(0xC2, 1, &[&[1, 2, 3, 4]], &segments);
    for at in 0..jpeg.len() {
        for byte in [0x00, 0x01, 0x7F, 0xFF, 0xDA, 0xD9] {
            let mut damaged = jpeg.clone();
            damaged[at] = byte;
            let _ = embed_jpeg(&mut DocumentBuilder::new(), &damaged);
        }
    }
}

#[test]
fn an_orientation_that_is_not_valid_changes_nothing() {
    let upright = |segments: &[u8]| {
        let doc = embedded(&flat_jpeg(0xC0, 2, GRAY, segments));
        doc.object_refs().all(|r| {
            let object = doc.resolve(&r).unwrap();
            !matches!(object, PdfObject::Stream { dict, .. } if dict.contains_key(b"Matrix"))
        })
    };
    assert!(upright(&[]));
    for value in [0, 1, 9, 0x0600] {
        assert!(upright(&orientation(value)), "{value}");
    }
    for (tag, field_type, count) in [(0x0112, 4, 1), (0x0112, 3, 2), (0x0110, 3, 1)] {
        assert!(upright(&exif(false, tag, field_type, count, 6)));
    }
    let whole = exif(false, 0x0112, 3, 1, 6);
    assert!(!upright(&whole));
    assert!(upright(&[orientation(1), orientation(6)].concat()));
    let body = &whole[4..];
    for len in 0..body.len() - 8 {
        assert!(upright(&segment(0xE1, &body[..len])), "{len}");
    }
    let mut listed_past_the_count = whole.clone();
    assert_eq!(listed_past_the_count[18], 2);
    listed_past_the_count[18] = 1;
    assert!(upright(&listed_past_the_count));
    let mut far = whole.clone();
    far[14..18].copy_from_slice(&[0xFF; 4]);
    assert!(upright(&far));
}

#[test]
fn a_png_cut_anywhere_or_larger_than_its_data_is_refused() {
    let embed = |data: &[u8]| embed_png(&mut DocumentBuilder::new(), data);
    let rows = [&[0][..], &[7; 32]].concat().repeat(4);
    let whole = png((4, 4), (16, 6), false, &[], &rows);
    let pixels_end = whole.len() - 12 - 4 - 4;
    for len in 0..pixels_end {
        assert!(
            matches!(embed(&whole[..len]), Err(JustPdfError::InvalidImage { .. })),
            "{len}"
        );
    }
    embed(&whole).unwrap();

    let one_pixel = [0, 7];
    let filler: &[(&[u8; 4], &[u8])] = &[(b"fiLl", &[0; 1_000_000])];
    for (side, chunks) in [(20_000, &[][..]), (100_000, &[]), (30_000, filler)] {
        let claimed = png((side, side), (8, 0), false, chunks, &one_pixel);
        let Err(JustPdfError::InvalidImage { detail }) = embed(&claimed) else {
            panic!("an image of {side} x {side} was made of one pixel");
        };
        assert!(detail.contains("too large"), "{detail}");
    }
    for side in [0, u32::MAX] {
        let claimed = png((side, side), (8, 0), false, &[], &one_pixel);
        let refused = embed(&claimed);
        assert!(matches!(refused, Err(JustPdfError::InvalidImage { .. })));
    }
}

#[test]
fn a_png_with_alpha_is_an_image_and_a_soft_mask_of_exactly_its_samples() {
    let data = png((2, 1), (8, 6), false, &[], &[0, 1, 2, 3, 4, 5, 6, 7, 8]);
    let mut builder = DocumentBuilder::new();
    embed_png(&mut builder, &data).unwrap();
    let doc = PdfDocument::from_bytes(builder.build().unwrap()).unwrap();
    let samples = |r: &IndirectRef| {
        let PdfObject::Stream { dict, data } = doc.resolve(r).unwrap() else {
            panic!("not a stream");
        };
        (doc.decode_stream(&dict, &data).unwrap(), dict)
    };
    let mut masked = doc.object_refs().filter_map(|r| {
        let object = doc.resolve(&r).unwrap();
        let PdfObject::Stream { dict, .. } = object else {
            return None;
        };
        Some((r, dict.get_ref(b"SMask")?.clone()))
    });
    let (image, mask) = masked.next().unwrap();
    assert_eq!(samples(&image).0, [1, 2, 3, 5, 6, 7]);
    assert_eq!(samples(&mask).0, [4, 8]);
}
