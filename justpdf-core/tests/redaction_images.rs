#[path = "common/bytes.rs"]
mod bytes;
#[path = "common/file.rs"]
mod file;
#[path = "common/page.rs"]
mod page;
#[path = "common/pdf.rs"]
mod pdf;
#[path = "common/redact.rs"]
mod redact;

use std::ops::Range;

use bytes::contains;
use file::{assert_not_in_file, stream};
use justpdf_core::PdfDocument;
use justpdf_core::annot::redact::apply_redactions;
use justpdf_core::content::{ContentOp, Operand, parse_content_stream};
use justpdf_core::image::{DecodedImage, decode_image};
use justpdf_core::object::{PdfDict, PdfObject};
use justpdf_core::page::collect_pages;
use justpdf_core::writer::DocumentModifier;
use justpdf_core::writer::encode::make_stream;
use page::page_content;
use redact::{document, with_redactions_applied};

const FULL_PAGE: &str = "q\n200 0 0 200 0 0 cm\n/Im Do\nQ\n";
const TOP_LEFT: &str = "/Rect [0 180 30 200]";
const RED: &str = "/IC [1 0 0]";

fn hex(data: &[u8]) -> String {
    let digits: String = data.iter().map(|byte| format!("{byte:02x}")).collect();
    digits + ">"
}

fn image(entries: &str, data: &[u8]) -> String {
    let filter = if entries.contains("/Filter") {
        ""
    } else {
        "/Filter /ASCIIHexDecode"
    };
    stream(
        &format!("/Type /XObject /Subtype /Image {entries} {filter}"),
        &hex(data),
    )
}

const IMAGE_RESOURCES: &str = "/Resources << /XObject << /Im 10 0 R >> >>";

fn source(content: &str, annotation: &str, objects: &[(u32, String)]) -> Vec<u8> {
    source_with(IMAGE_RESOURCES, content, annotation, objects)
}

fn source_with(
    resources: &str,
    content: &str,
    annotation: &str,
    objects: &[(u32, String)],
) -> Vec<u8> {
    let annotation = format!("<< /Type /Annot /Subtype /Redact {annotation} >>");
    let mut all = vec![(4, stream("", content)), (6, annotation)];
    all.extend_from_slice(objects);
    let page = format!("/Contents 4 0 R /Annots [6 0 R] {resources}");
    document("", "", 20, &[page], &all)
}

fn redacted(source: &[u8]) -> Vec<u8> {
    with_redactions_applied(source).1.build().unwrap()
}

fn operations(doc: &PdfDocument) -> Vec<ContentOp> {
    parse_content_stream(&page_content(doc, 0)).unwrap()
}

fn resolved(doc: &PdfDocument, object: &PdfObject) -> PdfObject {
    match object {
        PdfObject::Reference(r) => doc.resolve(r).unwrap(),
        direct => direct.clone(),
    }
}

fn resource(doc: &PdfDocument, page: usize, category: &[u8], name: &[u8]) -> Option<PdfObject> {
    let pages = collect_pages(doc).unwrap();
    let resources = resolved(doc, pages[page].resources_ref.as_deref()?);
    let category = resolved(doc, resources.as_dict()?.get(category)?);
    category.as_dict()?.get(name).cloned()
}

struct Drawn {
    dict: PdfDict,
    image: DecodedImage,
}

impl Drawn {
    fn read(doc: &PdfDocument, entry: &PdfObject) -> Self {
        let PdfObject::Stream { dict, data } = resolved(doc, entry) else {
            panic!("{entry:?} is no stream");
        };
        let image = decode_image(&data, &dict, doc).unwrap();
        Self { dict, image }
    }

    fn mask(&self, doc: &PdfDocument, key: &[u8]) -> Self {
        Self::read(doc, self.dict.get(key).unwrap())
    }
}

fn drawn(doc: &PdfDocument) -> Vec<Drawn> {
    operations(doc)
        .iter()
        .filter(|op| op.operator == b"Do")
        .map(|op| {
            let name = op.operands[0].as_name().unwrap();
            Drawn::read(doc, &resource(doc, 0, b"XObject", name).unwrap())
        })
        .collect()
}

fn only_image(output: &[u8]) -> (PdfDocument, Drawn) {
    let doc = PdfDocument::from_bytes(output.to_vec()).unwrap();
    let mut images = drawn(&doc);
    assert_eq!(images.len(), 1);
    (doc, images.remove(0))
}

fn samples(count: usize) -> Vec<u8> {
    let next = |state: &u32| Some(state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223));
    std::iter::successors(Some(1), next)
        .map(|state| (state >> 24) as u8)
        .take(count)
        .collect()
}

fn with_pixels(
    original: &[u8],
    width: usize,
    columns: Range<usize>,
    rows: Range<usize>,
    pixel: &[u8],
) -> Vec<u8> {
    let mut expected = original.to_vec();
    for (i, sample) in expected.chunks_exact_mut(pixel.len()).enumerate() {
        if columns.contains(&(i % width)) && rows.contains(&(i / width)) {
            sample.copy_from_slice(pixel);
        }
    }
    expected
}

fn rgb_20x20() -> (Vec<u8>, String) {
    let original = samples(20 * 20 * 3);
    let object = image(
        "/Width 20 /Height 20 /ColorSpace /DeviceRGB /BitsPerComponent 8",
        &original,
    );
    (original, object)
}

#[test]
fn a_full_page_image_loses_only_the_pixels_in_the_area() {
    for (color, pixel) in [(RED, [255, 0, 0]), ("", [0, 0, 0])] {
        let (original, object) = rgb_20x20();
        let annotation = format!("{TOP_LEFT} {color}");
        let output = redacted(&source(FULL_PAGE, &annotation, &[(10, object)]));
        let (_, drawn) = only_image(&output);
        assert_eq!(drawn.dict.get_name(b"Filter"), Some(&b"FlateDecode"[..]));
        assert_eq!(
            drawn.image.data,
            with_pixels(&original, 20, 0..3, 0..2, &pixel)
        );
        assert_not_in_file(&output, &original[..9]);
    }
}

#[test]
fn a_pixel_the_area_covers_in_part_goes() {
    let (original, object) = rgb_20x20();
    let annotation = "/Rect [39 101 51 119]";
    let output = redacted(&source(FULL_PAGE, annotation, &[(10, object)]));
    assert_eq!(
        only_image(&output).1.image.data,
        with_pixels(&original, 20, 3..6, 8..10, &[0, 0, 0])
    );
}

#[test]
fn an_area_without_width_takes_the_pixels_its_line_touches() {
    for (x, columns) in [(35, 3..4), (40, 4..5)] {
        let (original, object) = rgb_20x20();
        let annotation = format!("/Rect [{x} 100 {x} 120]");
        let output = redacted(&source(FULL_PAGE, &annotation, &[(10, object)]));
        assert_eq!(
            only_image(&output).1.image.data,
            with_pixels(&original, 20, columns, 8..10, &[0, 0, 0]),
            "{x}"
        );
    }
}

#[test]
fn a_slanted_area_takes_the_pixels_it_overlaps() {
    let (original, object) = rgb_20x20();
    let annotation = "/Rect [0 0 200 200] /QuadPoints [100 50 150 100 50 100 100 150]";
    let output = redacted(&source(FULL_PAGE, annotation, &[(10, object)]));
    let from_centre = |cell: usize| (cell as i32 - 10).max(9 - cell as i32).max(0);
    let mut expected = original;
    for (i, pixel) in expected.chunks_exact_mut(3).enumerate() {
        if from_centre(i % 20) + from_centre(i / 20) < 5 {
            pixel.fill(0);
        }
    }
    assert_eq!(only_image(&output).1.image.data, expected);
}

#[test]
fn the_later_of_two_overlapping_areas_gives_the_colour() {
    let (original, object) = rgb_20x20();
    let page = "/Contents 4 0 R /Annots [6 0 R 7 0 R] /Resources << /XObject << /Im 10 0 R >> >>";
    let source = document(
        "",
        "",
        20,
        &[page.to_string()],
        &[
            (4, stream("", FULL_PAGE)),
            (
                6,
                format!("<< /Type /Annot /Subtype /Redact {TOP_LEFT} {RED} >>"),
            ),
            (
                7,
                "<< /Type /Annot /Subtype /Redact /Rect [20 180 40 200] /IC [0 0 1] >>".into(),
            ),
            (10, object),
        ],
    );
    let expected = with_pixels(&original, 20, 0..3, 0..2, &[255, 0, 0]);
    assert_eq!(
        only_image(&redacted(&source)).1.image.data,
        with_pixels(&expected, 20, 2..4, 0..2, &[0, 0, 255])
    );
}

#[test]
fn a_jpeg_is_stored_as_its_decoded_pixels() {
    let jpeg = jpeg(&samples(20 * 20 * 3), 20, image::ExtendedColorType::Rgb8);
    let object = image(
        "/Width 20 /Height 20 /ColorSpace /DeviceRGB /BitsPerComponent 8 \
         /Filter [/ASCIIHexDecode /DCTDecode]",
        &jpeg,
    );
    let source = source(FULL_PAGE, &format!("{TOP_LEFT} {RED}"), &[(10, object)]);
    let original = drawn(&PdfDocument::from_bytes(source.clone()).unwrap()).remove(0);
    let (_, drawn) = only_image(&redacted(&source));
    assert_eq!(drawn.dict.get_name(b"Filter"), Some(&b"FlateDecode"[..]));
    assert_eq!(
        drawn.image.data,
        with_pixels(&original.image.data, 20, 0..3, 0..2, &[255, 0, 0])
    );
}

const GRAY_2X2: &str = "/Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8";

#[test]
fn a_soft_mask_is_opaque_over_the_area() {
    let (_, object) = rgb_20x20();
    let object = object.replacen("/Width", "/SMask 11 0 R /Width", 1);
    for (decode, opaque) in [("", 255), ("/Decode [1 0]", 0)] {
        let mask = image(&format!("{GRAY_2X2} {decode}"), &[10, 20, 30, 40]);
        let source = source(FULL_PAGE, TOP_LEFT, &[(10, object.clone()), (11, mask)]);
        let output = redacted(&source);
        let (doc, drawn) = only_image(&output);
        assert_eq!(
            drawn.mask(&doc, b"SMask").image.data,
            [opaque, 20, 30, 40],
            "{decode}"
        );
        assert_not_in_file(&output, &[10, 20, 30, 40]);
    }
}

#[test]
fn an_explicit_mask_is_opaque_over_the_area() {
    let (_, object) = rgb_20x20();
    let object = object.replacen("/Width", "/Mask 11 0 R /Width", 1);
    for (decode, expected) in [
        ("", [0b0100_0000, 0b1100_0000]),
        ("/Decode [1 0]", [0xC0; 2]),
    ] {
        let mask = image(
            &format!("/Width 2 /Height 2 /ImageMask true {decode}"),
            &[0xC0, 0xC0],
        );
        let source = source(FULL_PAGE, TOP_LEFT, &[(10, object.clone()), (11, mask)]);
        let (doc, drawn) = only_image(&redacted(&source));
        assert_eq!(drawn.mask(&doc, b"Mask").image.data, expected, "{decode}");
    }
}

#[test]
fn a_colour_key_does_not_hide_the_pixels_in_the_area() {
    let object = image(&format!("{GRAY_2X2} /Mask [0 15]"), &[10, 20, 30, 5]);
    let source = source(FULL_PAGE, TOP_LEFT, &[(10, object)]);
    let (doc, drawn) = only_image(&redacted(&source));
    assert_eq!(drawn.image.data, [0, 20, 30, 5]);
    let mask = drawn.mask(&doc, b"Mask");
    assert_eq!(mask.dict.get_bool(b"ImageMask"), Some(true));
    assert_eq!(mask.image.data, [0b0000_0000, 0b0100_0000]);
}

#[test]
fn an_image_whose_mask_cannot_be_read_goes() {
    let (_, object) = rgb_20x20();
    let object = object.replacen("/Width", "/SMask 11 0 R /Width", 1);
    let mask = image(
        &format!("{GRAY_2X2} /Filter [/ASCIIHexDecode /Unheard]"),
        &[10, 20, 30, 40],
    );
    let output = redacted(&source(FULL_PAGE, TOP_LEFT, &[(10, object), (11, mask)]));
    let doc = PdfDocument::from_bytes(output.clone()).unwrap();
    assert!(drawn(&doc).is_empty());
    assert!(!contains(&output, b"Unheard"));
}

#[test]
fn a_stencil_mask_is_painted_over_the_area() {
    for (decode, expected) in [
        ("", [0b0100_0000, 0b1100_0000]),
        ("/Decode [1 0]", [0xC0; 2]),
    ] {
        let object = image(
            &format!("/Width 2 /Height 2 /ImageMask true {decode}"),
            &[0xC0, 0xC0],
        );
        let source = source(FULL_PAGE, TOP_LEFT, &[(10, object)]);
        let (_, drawn) = only_image(&redacted(&source));
        assert_eq!(drawn.dict.get_bool(b"ImageMask"), Some(true));
        assert_eq!(drawn.image.data, expected, "{decode}");
    }
}

#[test]
fn the_colour_is_written_in_the_colour_space_of_the_image() {
    let tint = "<< /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [1 0 0] /N 1 >>";
    for (space, bits, color, original, expected) in [
        ("/DeviceGray", 8, "[1 0 0]", vec![9; 4], vec![77, 9, 9, 9]),
        ("/DeviceGray", 8, "[0.2]", vec![9; 4], vec![51, 9, 9, 9]),
        (
            "/DeviceCMYK",
            8,
            "[0 1 1 0]",
            vec![9; 16],
            [vec![0, 255, 255, 0], vec![9; 12]].concat(),
        ),
        (
            "/DeviceCMYK",
            8,
            "[1 0 0]",
            vec![9; 16],
            [vec![0, 255, 255, 0], vec![9; 12]].concat(),
        ),
        (
            "/DeviceRGB",
            16,
            "[1 0 0]",
            vec![9; 24],
            [vec![255, 255, 0, 0, 0, 0], vec![9; 18]].concat(),
        ),
        (
            "/DeviceRGB",
            4,
            "[1 0 0]",
            vec![0x99; 6],
            vec![0xF0, 0x09, 0x99, 0x99, 0x99, 0x99],
        ),
        (
            "[/Indexed /DeviceRGB 3 <000000 00ff00 f01010 ffffff>]",
            8,
            "[1 0 0]",
            vec![1; 4],
            vec![2, 1, 1, 1],
        ),
        (
            "[/Indexed /DeviceRGB 3 <000000 00ff00 f01010 ffffff>]",
            2,
            "[1 0 0]",
            vec![0b0101_0000; 2],
            vec![0b1001_0000, 0b0101_0000],
        ),
        (
            &format!("[/Separation /Spot /DeviceRGB {tint}]"),
            8,
            "[1 0.6 0.6]",
            vec![9; 4],
            vec![102, 9, 9, 9],
        ),
        (
            "[/Lab << /WhitePoint [0.9642 1 0.8249] >>]",
            8,
            "[1]",
            vec![9; 12],
            [vec![255, 128, 128], vec![9; 9]].concat(),
        ),
        (
            "[/ICCBased 12 0 R]",
            8,
            "[1 0 0]",
            vec![9; 12],
            [vec![255, 0, 0], vec![9; 9]].concat(),
        ),
    ] {
        let object = image(
            &format!("/Width 2 /Height 2 /ColorSpace {space} /BitsPerComponent {bits}"),
            &original,
        );
        let source = source(
            FULL_PAGE,
            &format!("{TOP_LEFT} /IC {color}"),
            &[(10, object), (12, stream("/N 3", "profile"))],
        );
        let (_, drawn) = only_image(&redacted(&source));
        assert_eq!(drawn.image.data, expected, "{space} {bits} {color}");
    }
}

#[test]
fn the_colour_goes_through_decode() {
    let object = image(&format!("{GRAY_2X2} /Decode [1 0]"), &[9; 4]);
    let source = source(FULL_PAGE, TOP_LEFT, &[(10, object)]);
    let (_, drawn) = only_image(&redacted(&source));
    assert_eq!(drawn.image.data, [255, 9, 9, 9]);
    assert_eq!(drawn.image.decode, Some(vec![1.0, 0.0]));
}

#[test]
fn an_image_is_placed_by_every_transformation_around_it() {
    let content = "q\n0.5 0 0 0.5 0 0 cm\nq\n0 100 -100 0 200 50 cm\n/Im Do\nQ\nQ\n";
    let (original, object) = rgb_20x20();
    let objects = [(10, object)];

    let hit = redacted(&source(content, "/Rect [50 25 60 30]", &objects));
    assert_eq!(
        only_image(&hit).1.image.data,
        with_pixels(&original, 20, 0..2, 0..4, &[0, 0, 0])
    );

    let beside = redacted(&source(content, "/Rect [110 50 200 140]", &objects));
    let (doc, kept) = only_image(&beside);
    assert_eq!(kept.image.data, original);
    assert!(page_content(&doc, 0).starts_with(content.as_bytes()));
}

#[test]
fn a_restored_state_places_the_next_image() {
    let content =
        "q\n200 0 0 200 0 0 cm\nQ\nq\n20 0 0 20 0 0 cm\nq\n9 0 0 9 9 9 cm\nQ\n/Im Do\nQ\n";
    let (original, object) = rgb_20x20();
    let output = redacted(&source(content, "/Rect [0 0 1 1]", &[(10, object)]));
    assert_eq!(
        only_image(&output).1.image.data,
        with_pixels(&original, 20, 0..1, 19..20, &[0, 0, 0])
    );
}

#[test]
fn an_image_without_a_surface_loses_every_pixel() {
    let (_, object) = rgb_20x20();
    let content = "q\n200 0 0 0 0 190 cm\n/Im Do\nQ\n";
    let output = redacted(&source(content, TOP_LEFT, &[(10, object)]));
    assert_eq!(only_image(&output).1.image.data, vec![0; 1200]);
}

#[test]
fn a_page_sharing_the_image_keeps_the_original() {
    let (original, object) = rgb_20x20();
    let resources = "/Resources 12 0 R";
    let source = document(
        "",
        "",
        20,
        &[
            format!("/Contents 4 0 R /Annots [6 0 R] {resources}"),
            format!("/Contents 4 0 R {resources}"),
        ],
        &[
            (4, stream("", FULL_PAGE)),
            (6, format!("<< /Type /Annot /Subtype /Redact {TOP_LEFT} >>")),
            (10, object),
            (12, "<< /XObject << /Im 10 0 R >> >>".into()),
        ],
    );
    let doc = PdfDocument::from_bytes(redacted(&source)).unwrap();
    assert_ne!(drawn(&doc)[0].image.data, original);
    let other = resource(&doc, 1, b"XObject", b"Im").unwrap();
    assert_eq!(other.as_reference().unwrap().obj_num, 10);
    assert_eq!(Drawn::read(&doc, &other).image.data, original);
}

#[test]
fn a_draw_outside_the_area_keeps_the_original() {
    let (original, object) = rgb_20x20();
    let outside = "q\n20 0 0 20 100 100 cm\n/Im Do\nQ\n";
    let content = format!("{FULL_PAGE}{outside}");
    let output = redacted(&source(&content, TOP_LEFT, &[(10, object)]));
    let images = drawn(&PdfDocument::from_bytes(output).unwrap());
    assert_eq!(images.len(), 2);
    assert_eq!(
        images[0].image.data,
        with_pixels(&original, 20, 0..3, 0..2, &[0, 0, 0])
    );
    assert_eq!(images[1].image.data, original);
}

#[test]
fn an_image_that_cannot_be_decoded_goes_with_what_only_it_used() {
    for entries in [
        "/Width 20 /Height 20 /ColorSpace /DeviceRGB /BitsPerComponent 8 \
         /Filter [/ASCIIHexDecode /Unheard]",
        "/Width 20 /Height 20 /ColorSpace /Unheard /BitsPerComponent 8",
        "/Width 8 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 1 \
         /Filter [/ASCIIHexDecode /CCITTFaxDecode] \
         /DecodeParms [null << /K -1 /Columns 16 >>]",
    ] {
        let object = image(&format!("/SMask 11 0 R {entries}"), b"SECRET");
        let mask = image(GRAY_2X2, b"MASK");
        let source = source(FULL_PAGE, TOP_LEFT, &[(10, object), (11, mask)]);
        let output = redacted(&source);
        let doc = PdfDocument::from_bytes(output.clone()).unwrap();
        assert!(drawn(&doc).is_empty(), "{entries}");
        assert_eq!(resource(&doc, 0, b"XObject", b"Im"), None, "{entries}");
        for gone in [&b"SECRET"[..], b"MASK"] {
            assert!(!contains(&output, hex(gone).as_bytes()), "{entries}");
        }
    }
}

#[test]
fn what_else_the_dictionary_names_is_left_out() {
    let (_, object) = rgb_20x20();
    let object = object.replacen(
        "/Width",
        "/Alternates [<< /Image 11 0 R >>] /Metadata 12 0 R /Interpolate true /Width",
        1,
    );
    let output = redacted(&source(
        FULL_PAGE,
        TOP_LEFT,
        &[
            (10, object),
            (11, image(GRAY_2X2, b"COPY")),
            (12, stream("/Type /Metadata", "description")),
        ],
    ));
    let (_, drawn) = only_image(&output);
    assert_eq!(drawn.dict.get_bool(b"Interpolate"), Some(true));
    assert!(!contains(&output, hex(b"COPY").as_bytes()));
    assert!(!contains(&output, b"description"));
}

#[test]
fn another_name_of_the_image_does_not_keep_it() {
    let (original, object) = rgb_20x20();
    let resources = "/Resources << /XObject << /Im 10 0 R /Same 10 0 R /Other 11 0 R >> >>";
    let objects = [(10, object), (11, image(GRAY_2X2, &[1, 2, 3, 4]))];
    let source = source_with(resources, FULL_PAGE, TOP_LEFT, &objects);
    let output = redacted(&source);
    let (doc, _) = only_image(&output);
    assert_eq!(resource(&doc, 0, b"XObject", b"Same"), None);
    assert!(resource(&doc, 0, b"XObject", b"Other").is_some());
    assert_not_in_file(&output, &original[..9]);
}

fn inline_images(doc: &PdfDocument) -> Vec<DecodedImage> {
    let full = |key: &[u8]| -> Vec<u8> {
        match key {
            b"W" => b"Width".to_vec(),
            b"H" => b"Height".to_vec(),
            b"BPC" => b"BitsPerComponent".to_vec(),
            b"CS" => b"ColorSpace".to_vec(),
            b"F" => b"Filter".to_vec(),
            b"IM" => b"ImageMask".to_vec(),
            other => other.to_vec(),
        }
    };
    let mut images = Vec::new();
    for op in operations(doc) {
        if let [Operand::InlineImage { dict, data }] = &op.operands[..] {
            let mut entries = PdfDict::new();
            for (key, value) in dict {
                let value = match value {
                    Operand::Integer(n) => PdfObject::Integer(*n),
                    Operand::Bool(b) => PdfObject::Bool(*b),
                    Operand::Name(name) => resource(doc, 0, b"ColorSpace", name)
                        .unwrap_or_else(|| PdfObject::Name(name.clone())),
                    other => panic!("{other:?}"),
                };
                entries.insert(full(key), value);
            }
            images.push(decode_image(data, &entries, doc).unwrap());
        }
    }
    images
}

fn inline_source(image: &str) -> Vec<u8> {
    let content = format!("q\n200 0 0 200 0 0 cm\n{image}\nQ\n");
    let resources = "/Resources << /ColorSpace << /Named /DeviceGray >> >>";
    source_with(resources, &content, TOP_LEFT, &[])
}

#[test]
fn an_inline_image_is_rewritten_in_place() {
    for (image, expected) in [
        (
            "BI /W 2 /H 2 /BPC 8 /CS /G /F /AHx ID 090a0b0c> EI",
            vec![0, 10, 11, 12],
        ),
        (
            "BI /Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray \
             /Filter [/AHx] ID 090a0b0c> EI",
            vec![0, 10, 11, 12],
        ),
        (
            "BI /W 2 /H 2 /BPC 8 /CS /Named /F /AHx ID 090a0b0c> EI",
            vec![0, 10, 11, 12],
        ),
        (
            "BI /W 2 /H 2 /IM true /F /AHx ID c0c0> EI",
            vec![0x40, 0xC0],
        ),
    ] {
        let output = redacted(&inline_source(image));
        let doc = PdfDocument::from_bytes(output).unwrap();
        let images = inline_images(&doc);
        assert_eq!(images.len(), 1, "{image}");
        assert_eq!(images[0].data, expected, "{image}");
    }
}

#[test]
fn an_inline_image_that_cannot_be_read_goes() {
    for image in [
        "BI /W 2 /H 2 /BPC 8 /CS /G /F /Unheard ID SECRET EI",
        "BI /W 2 /H 2 /BPC 8 /CS /Unheard /F /AHx ID 090a0b0c> EI",
        "BI /W 2 /H 2 /BPC 8 /CS /G /F /Fl ID  EI",
    ] {
        let doc = PdfDocument::from_bytes(redacted(&inline_source(image))).unwrap();
        assert!(
            operations(&doc).iter().all(|op| op.operator != b"BI"),
            "{image}"
        );
    }
}

#[test]
fn marked_content_around_an_image_in_the_area_loses_its_replacement_text() {
    let section =
        |image: &str| format!("/Figure << /Alt (Secret) /MCID 1 >> BDC\nq\n{image}\nQ\nEMC\n");
    let inside = section("200 0 0 200 0 0 cm\n/Im Do");
    let outside = section("20 0 0 20 100 100 cm\n/Im Do");
    let unreadable = image(
        "/Width 2 /Height 2 /Filter [/ASCIIHexDecode /Unheard]",
        &[1],
    );
    for object in [rgb_20x20().1, unreadable] {
        let objects = [(10, object)];
        let after = |content: &str| {
            let output = redacted(&source(content, TOP_LEFT, &objects));
            page_content(&PdfDocument::from_bytes(output).unwrap(), 0)
        };
        let erased = after(&inside);
        assert!(!contains(&erased, b"Secret"));
        assert!(contains(&erased, b"/MCID 1"));
        assert!(contains(&after(&outside), b"Secret"));
    }
}

#[test]
fn a_form_is_still_judged_whole_by_the_last_transformation() {
    let form = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 200 200]",
        "0 0 10 10 re f",
    );
    let scaled = "q\n0.5 0 0 0.5 0 0 cm\nq\n20 0 0 20 0 180 cm\n/Im Do\nQ\nQ\n";
    let beside = "q\n20 0 0 20 100 100 cm\n/Im Do\nQ\n";
    for (content, is_kept) in [(scaled, false), (beside, true)] {
        let objects = [(10, form.clone())];
        let output = redacted(&source(content, TOP_LEFT, &objects));
        let doc = PdfDocument::from_bytes(output).unwrap();
        let draws = operations(&doc).iter().any(|op| op.operator == b"Do");
        assert_eq!(draws, is_kept, "{content}");
    }
}

#[test]
fn a_removed_shading_leaves_the_resources() {
    let shading = "<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 200 0] \
                   /Function << /FunctionType 2 /Domain [0 1] /N 1 >> >>";
    let resources = "/Resources << /Shading << /Gone 11 0 R /Kept 12 0 R >> >>";
    let content = "/Gone sh\nq\n100 0 10 10 re\nW n\n/Kept sh\nQ\n";
    let objects = [(11, shading.into()), (12, shading.into())];
    let source = source_with(resources, content, TOP_LEFT, &objects);
    let doc = PdfDocument::from_bytes(redacted(&source)).unwrap();
    assert_eq!(resource(&doc, 0, b"Shading", b"Gone"), None);
    assert!(resource(&doc, 0, b"Shading", b"Kept").is_some());
    assert!(doc.object_refs().all(|r| r.obj_num != 11));
}

#[test]
fn the_opacity_a_jpeg_2000_image_holds_is_opaque_over_the_area() {
    let data = include_bytes!("fixtures/jpx/cdef_alpha.jp2");
    let object = image(
        "/Width 1 /Height 1 /SMaskInData 1 /Filter [/ASCIIHexDecode /JPXDecode]",
        data,
    );
    let source = source(FULL_PAGE, "/Rect [0 199 1 200]", &[(10, object)]);
    let original = drawn(&PdfDocument::from_bytes(source.clone()).unwrap()).remove(0);
    let (doc, drawn) = only_image(&redacted(&source));
    let width = original.image.width as usize;
    let mask = drawn.mask(&doc, b"SMask");
    assert_eq!(drawn.dict.get(b"SMaskInData"), None);
    assert_eq!(
        drawn.image.data,
        with_pixels(&original.image.data, width, 0..1, 0..1, &[0, 0, 0])
    );
    assert_eq!(
        mask.image.data,
        with_pixels(
            &original.image.soft_mask.unwrap(),
            width,
            0..1,
            0..1,
            &[255]
        )
    );
}

#[test]
fn a_large_image_drawn_again_and_again_goes_past_the_limit() {
    let object = image(
        "/Width 9000 /Height 9000 /ColorSpace /DeviceGray /BitsPerComponent 1",
        &[0],
    );
    let content = FULL_PAGE.repeat(15);
    let output = redacted(&source(&content, TOP_LEFT, &[(10, object)]));
    let doc = PdfDocument::from_bytes(output).unwrap();
    let draws = operations(&doc)
        .iter()
        .filter(|op| op.operator == b"Do")
        .count();
    assert_eq!(draws, 13);
}

fn jpeg(samples: &[u8], side: u32, color: image::ExtendedColorType) -> Vec<u8> {
    let mut jpeg = std::io::Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90)
        .encode(samples, side, side, color)
        .unwrap();
    jpeg.into_inner()
}

fn gray_jpeg(value: u8) -> Vec<u8> {
    jpeg(&[value; 64], 8, image::ExtendedColorType::L8)
}

#[test]
fn a_stencil_mask_of_more_than_one_bit_is_stored_as_one() {
    for (value, left) in [(100, 0x00), (156, 0xFF)] {
        let object = image(
            "/Width 8 /Height 8 /ImageMask true /Filter [/ASCIIHexDecode /DCTDecode]",
            &gray_jpeg(value),
        );
        let source = source(FULL_PAGE, "/Rect [0 176 24 200]", &[(10, object)]);
        let (_, drawn) = only_image(&redacted(&source));
        let mut expected = [left; 8];
        expected[0] = left & 0x7F;
        assert_eq!(drawn.image.data, expected, "{value}");
    }
}

#[test]
fn a_jpeg_of_other_components_than_its_colour_space_keeps_its_own() {
    let object = image(
        "/Width 8 /Height 8 /ColorSpace /DeviceRGB /BitsPerComponent 8 \
         /Filter [/ASCIIHexDecode /DCTDecode]",
        &gray_jpeg(100),
    );
    let source = source(FULL_PAGE, "/Rect [0 176 24 200]", &[(10, object)]);
    let (_, drawn) = only_image(&redacted(&source));
    assert_eq!(drawn.dict.get_name(b"ColorSpace"), Some(&b"DeviceGray"[..]));
    assert_eq!(
        drawn.image.data,
        with_pixels(&[100; 64], 8, 0..1, 0..1, &[0])
    );
}

#[test]
fn a_soft_mask_without_data_is_left_out() {
    let (_, object) = rgb_20x20();
    let object = object.replacen("/Width", "/SMask 11 0 R /Width", 1);
    let mask = stream(&format!("/Subtype /Image {GRAY_2X2}"), "");
    let source = source(FULL_PAGE, TOP_LEFT, &[(10, object), (11, mask)]);
    assert_eq!(only_image(&redacted(&source)).1.dict.get(b"SMask"), None);
}

#[test]
fn a_colour_key_hides_a_pixel_only_by_all_its_components() {
    let object = image(
        "/Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Mask [0 9 0 9 0 9]",
        &[1, 2, 3, 1, 2, 30, 1, 2, 3, 40, 50, 60],
    );
    let source = source(FULL_PAGE, TOP_LEFT, &[(10, object)]);
    let (doc, drawn) = only_image(&redacted(&source));
    assert_eq!(drawn.mask(&doc, b"Mask").image.data, [0, 0b1000_0000]);
}

#[test]
fn a_decode_array_that_is_too_short_is_left_out() {
    let (original, object) = rgb_20x20();
    let object = object.replacen("/Width", "/Decode [1 0] /Width", 1);
    let source = source(FULL_PAGE, TOP_LEFT, &[(10, object)]);
    let (_, drawn) = only_image(&redacted(&source));
    assert_eq!(drawn.dict.get(b"Decode"), None);
    assert_eq!(
        drawn.image.data,
        with_pixels(&original, 20, 0..3, 0..2, &[0, 0, 0])
    );
}

#[test]
fn a_space_of_more_components_than_the_standard_allows_gets_full_ink() {
    let names = "/Spot ".repeat(33);
    let space = format!(
        "[/DeviceN [{names}] /DeviceGray << /FunctionType 4 /Domain [{}] /Range [0 1] \
         /Length 0 >>]",
        "0 1 ".repeat(33)
    );
    let object = image(
        &format!("/Width 2 /Height 1 /ColorSpace {space} /BitsPerComponent 8"),
        &[9; 66],
    );
    let annotation = format!("{TOP_LEFT} /IC [0.5]");
    let source = source(FULL_PAGE, &annotation, &[(10, object)]);
    let (_, drawn) = only_image(&redacted(&source));
    assert_eq!(drawn.image.data, [[255; 33], [9; 33]].concat());
}

#[test]
fn an_image_almost_without_a_surface_loses_every_pixel() {
    let (_, object) = rgb_20x20();
    let content = "q\n200 0 200 0.0000000000001 0 190 cm\n/Im Do\nQ\n";
    let output = redacted(&source(content, TOP_LEFT, &[(10, object)]));
    assert_eq!(only_image(&output).1.image.data, vec![0; 1200]);
}

#[test]
fn an_image_without_a_surface_on_the_edge_of_the_area_counts() {
    let (_, object) = rgb_20x20();
    let content = "q\n200 0 0 0 0 180 cm\n/Im Do\nQ\n";
    let output = redacted(&source(content, TOP_LEFT, &[(10, object)]));
    assert_eq!(only_image(&output).1.image.data, vec![0; 1200]);
}

#[test]
fn names_the_page_still_draws_keep_their_images() {
    let (original, object) = rgb_20x20();
    let resources = "/Resources << /XObject << /Im 10 0 R /Redacted1 10 0 R >> >>";
    let content = format!("{FULL_PAGE}q\n20 0 0 20 100 100 cm\n/Redacted1 Do\nQ\n");
    let source = source_with(resources, &content, TOP_LEFT, &[(10, object)]);
    let doc = PdfDocument::from_bytes(redacted(&source)).unwrap();
    let images = drawn(&doc);
    assert_eq!(images.len(), 2);
    assert_ne!(images[0].image.data, original);
    assert_eq!(images[1].image.data, original);
    let entry = resource(&doc, 0, b"XObject", b"Im");
    assert_eq!(entry, resource(&doc, 0, b"XObject", b"Redacted1"));
}

#[test]
fn a_new_image_does_not_take_a_name_the_resources_hold() {
    let resources = "/Resources << /XObject << /Im 10 0 R /Redacted1 11 0 R >> >>";
    let (_, object) = rgb_20x20();
    let other = image("/Width 1 /Height 1 /ImageMask true", &[0x80]);
    let source = source_with(resources, FULL_PAGE, TOP_LEFT, &[(10, object), (11, other)]);
    let (doc, _) = only_image(&redacted(&source));
    let held = resource(&doc, 0, b"XObject", b"Redacted1").unwrap();
    assert_eq!(Drawn::read(&doc, &held).image.data, [0x80]);
}

#[test]
fn a_new_image_does_not_take_a_name_drawn_without_an_entry() {
    let (_, object) = rgb_20x20();
    let content = format!("{FULL_PAGE}/Redacted1 Do\n");
    let output = redacted(&source(&content, TOP_LEFT, &[(10, object)]));
    let doc = PdfDocument::from_bytes(output).unwrap();
    let draws = operations(&doc);
    let draws = draws.iter().filter(|op| op.operator == b"Do");
    assert_eq!(draws.count(), 2);
    assert_eq!(resource(&doc, 0, b"XObject", b"Redacted1"), None);
}

#[test]
fn a_second_redaction_keeps_what_the_page_still_names() {
    for (resources, object) in [
        (
            "/Resources 12 0 R",
            "<< /Font << /F1 13 0 R >> /XObject 14 0 R >>",
        ),
        (
            "/Resources << /Font << /F1 13 0 R >> /XObject 14 0 R >>",
            "null",
        ),
    ] {
        let objects = [
            (10, rgb_20x20().1),
            (11, image(GRAY_2X2, &[1, 2, 3, 4])),
            (12, object.into()),
            (
                13,
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
            ),
            (14, "<< /Im 10 0 R /Logo 11 0 R >>".into()),
        ];
        let content = format!("{FULL_PAGE}q\n10 0 0 10 100 100 cm\n/Logo Do\nQ\n");
        let source = source_with(resources, &content, TOP_LEFT, &objects);
        let (doc, mut modifier) = with_redactions_applied(&source);
        apply_redactions(&mut modifier, &doc, 0).unwrap();
        let output = PdfDocument::from_bytes(modifier.build().unwrap()).unwrap();
        assert!(
            resource(&output, 0, b"Font", b"F1").is_some(),
            "{resources}"
        );
        assert!(
            resource(&output, 0, b"XObject", b"Logo").is_some(),
            "{resources}"
        );
        assert_eq!(drawn(&output).len(), 2, "{resources}");
    }
}

#[test]
fn resources_changed_before_the_redaction_stay() {
    let source = source(FULL_PAGE, TOP_LEFT, &[(10, rgb_20x20().1)]);
    let doc = PdfDocument::from_bytes(source).unwrap();
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    let mut page = modifier
        .find_object_pub(20)
        .unwrap()
        .as_dict()
        .unwrap()
        .clone();
    let mut resources = page.get_dict(b"Resources").unwrap().clone();
    let mut fonts = PdfDict::new();
    fonts.insert(b"F1".to_vec(), PdfObject::Null);
    resources.insert(b"Font".to_vec(), PdfObject::Dict(fonts));
    page.insert(b"Resources".to_vec(), PdfObject::Dict(resources));
    modifier.set_object(20, PdfObject::Dict(page));
    apply_redactions(&mut modifier, &doc, 0).unwrap();
    let output = modifier.build().unwrap();
    let (output, _) = only_image(&output);
    assert_eq!(resource(&output, 0, b"Font", b"F1"), Some(PdfObject::Null));
}

#[test]
fn an_image_that_declares_far_more_than_it_holds_goes() {
    let names = "/Spot ".repeat(32);
    let object = image(
        &format!(
            "/Width 4000 /Height 4000 /BitsPerComponent 16 \
             /ColorSpace [/DeviceN [{names}] /DeviceGray 11 0 R]"
        ),
        &[1],
    );
    let source = source(FULL_PAGE, TOP_LEFT, &[(10, object)]);
    let doc = PdfDocument::from_bytes(redacted(&source)).unwrap();
    assert!(drawn(&doc).is_empty());
}

#[test]
fn an_image_with_more_data_than_pixels_goes_past_the_limit_by_its_data() {
    let rows = vec![0; 70_000_000];
    let (dict, data) = make_stream(&rows, true);
    let filter = dict.get_name(b"Filter").unwrap();
    assert_eq!(filter, b"FlateDecode");
    let object = image(
        "/Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 \
         /Filter [/ASCIIHexDecode /FlateDecode]",
        &data,
    );
    let source = source(&FULL_PAGE.repeat(4), TOP_LEFT, &[(10, object)]);
    let doc = PdfDocument::from_bytes(redacted(&source)).unwrap();
    assert_eq!(drawn(&doc).len(), 3);
}

#[test]
fn an_image_overwritten_again_and_again_goes() {
    let (_, data) = make_stream(&vec![0; 625 * 5000], true);
    let object = image(
        "/Width 5000 /Height 5000 /ColorSpace /DeviceGray /BitsPerComponent 1 \
         /Filter [/ASCIIHexDecode /FlateDecode]",
        &data,
    );
    for (areas, left) in [(2, 1), (8, 0)] {
        let quads = "0 200 200 200 0 0 200 0 ".repeat(areas);
        let annotation = format!("/Rect [0 0 200 200] /QuadPoints [{quads}]");
        let source = source(FULL_PAGE, &annotation, &[(10, object.clone())]);
        let doc = PdfDocument::from_bytes(redacted(&source)).unwrap();
        assert_eq!(drawn(&doc).len(), left, "{areas}");
    }
}

#[test]
fn a_line_along_the_edge_of_pixels_takes_a_row_or_a_column() {
    let pixels = vec![9; 90 * 90];
    let object = image(
        "/Width 90 /Height 90 /ColorSpace /DeviceGray /BitsPerComponent 8",
        &pixels,
    );
    for edge in 1..90 {
        let at = f64::from(edge) * 200.0 / 90.0;
        for rect in [format!("[20 {at} 60 {at}]"), format!("[{at} 20 {at} 60]")] {
            let annotation = format!("/Rect {rect} /IC [0]");
            let source = source(FULL_PAGE, &annotation, &[(10, object.clone())]);
            let (_, drawn) = only_image(&redacted(&source));
            assert_ne!(drawn.image.data, pixels, "{rect}");
        }
    }
}

#[test]
fn an_index_outside_the_palette_is_not_written() {
    let object = image(
        "/Width 2 /Height 2 /BitsPerComponent 8 \
         /ColorSpace [/Indexed /DeviceRGB 1 <ffffff000000>]",
        &[0; 4],
    );
    let source = source(FULL_PAGE, TOP_LEFT, &[(10, object)]);
    assert_eq!(only_image(&redacted(&source)).1.image.data, [1, 0, 0, 0]);
}
