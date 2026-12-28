//! Image XObjects and their masks reach `decode_image` as raw stream bytes,
//! decoded once, in the raster and SVG renderers; masks of every depth, size and
//! codec, and inline images.

mod common;

use common::{Obj, Plain, RED, Stream, WHITE, numbers, page, pixels, rgb};
use justpdf_core::PdfDocument;
use justpdf_core::writer::encode::make_stream;
use justpdf_render::render_page_to_svg;
use roxmltree::Document;

/// `data` Flate-compressed, then ASCII-hex encoded (so it fits a text test PDF):
/// the stream carries `/Filter [/ASCIIHexDecode /FlateDecode …]`.
fn hex_flate(data: &[u8]) -> String {
    let (_, compressed) = make_stream(data, true);
    let mut s: String = compressed.iter().map(|b| format!("{b:02X}")).collect();
    s.push('>');
    s
}

fn solid(r: u8, g: u8, b: u8, n: usize) -> Vec<u8> {
    (0..n).flat_map(|_| [r, g, b]).collect()
}

/// A page drawing `/Im0` (object 5) over the whole page; further objects from 6.
fn image_page(image: Obj<'_>, rest: Vec<Obj<'_>>) -> justpdf_core::PdfDocument {
    let mut objs = vec![image];
    objs.extend(rest);
    page(
        "<< /XObject << /Im0 5 0 R >> >>",
        "q 100 0 0 100 0 0 cm /Im0 Do Q",
        objs,
    )
}

const RGB_8X8: &str =
    "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceRGB /BitsPerComponent 8";

#[test]
fn a_flate_image_fills_its_area() {
    let data = hex_flate(&solid(255, 0, 0, 64));
    let dict = format!("{RGB_8X8} /Filter [/ASCIIHexDecode /FlateDecode]");
    let doc = image_page(Stream(&dict, &data), vec![]);
    assert_eq!(rgb(&doc, 50, 50), RED);
}

#[test]
fn a_flate_smask_of_zero_hides_the_image_and_of_255_shows_it() {
    let red = hex_flate(&solid(255, 0, 0, 64));
    let dict = format!("{RGB_8X8} /Filter [/ASCIIHexDecode /FlateDecode] /SMask 6 0 R");
    let smask_dict = "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter [/ASCIIHexDecode /FlateDecode]";

    let clear = hex_flate(&[0u8; 64]);
    let doc = image_page(Stream(&dict, &red), vec![Stream(smask_dict, &clear)]);
    assert_eq!(rgb(&doc, 50, 50), WHITE);

    let opaque = hex_flate(&[255u8; 64]);
    let doc = image_page(Stream(&dict, &red), vec![Stream(smask_dict, &opaque)]);
    assert_eq!(rgb(&doc, 50, 50), RED);
}

#[test]
fn a_flate_explicit_mask_masks_part_of_the_image() {
    let red = hex_flate(&solid(255, 0, 0, 64));
    let dict = format!("{RGB_8X8} /Filter [/ASCIIHexDecode /FlateDecode] /Mask 6 0 R");
    // Each row: the left four samples 0, the right four 1.
    let mask = hex_flate(&[0x0F; 8]);
    let mask_dict = "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ImageMask true /Filter [/ASCIIHexDecode /FlateDecode]";
    let doc = image_page(Stream(&dict, &red), vec![Stream(mask_dict, &mask)]);
    assert_ne!(rgb(&doc, 25, 50), rgb(&doc, 75, 50));
}

/// The colour an 8×8 image of `colour`, masked by the 8×8 image `mask` its
/// `/{key}` names, leaves on a ground painted by `ground`.
fn masked_image_on(ground: &str, colour: [u8; 3], key: &str, mask: Obj<'_>) -> [u8; 3] {
    let [r, g, b] = colour;
    let dict = format!("{RGB_8X8} /Filter [/ASCIIHexDecode /FlateDecode] /{key} 6 0 R");
    let doc = page(
        "<< /XObject << /Im0 5 0 R >> >>",
        &format!("{ground} 0 0 100 100 re f q 100 0 0 100 0 0 cm /Im0 Do Q"),
        vec![Stream(&dict, &hex_flate(&solid(r, g, b, 64))), mask],
    );
    rgb(&doc, 50, 50)
}

const BLACK_GROUND: &str = "0 g";
const WHITE_GROUND: &str = "1 g";
const GRAY_8X8: &str = "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter [/ASCIIHexDecode /FlateDecode]";

#[test]
fn a_fully_masked_image_leaves_the_ground_as_it_is() {
    let smask = hex_flate(&[0; 64]);
    let mask = hex_flate(&[0xFF; 8]);
    let mask_dict = "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ImageMask true /Filter [/ASCIIHexDecode /FlateDecode]";
    for (ground, expected) in [(BLACK_GROUND, [0, 0, 0]), (WHITE_GROUND, WHITE)] {
        for (key, dict, data) in [("SMask", GRAY_8X8, &smask), ("Mask", mask_dict, &mask)] {
            assert_eq!(
                masked_image_on(ground, [200, 0, 0], key, Stream(dict, data)),
                expected,
                "/{key} on {ground}"
            );
        }
    }
}

#[test]
fn a_half_transparent_image_mixes_with_the_ground() {
    let smask = hex_flate(&[0x80; 64]);
    for (ground, expected) in [(BLACK_GROUND, [50, 50, 0]), (WHITE_GROUND, [177, 177, 127])] {
        let got = masked_image_on(ground, [100, 100, 0], "SMask", Stream(GRAY_8X8, &smask));
        assert!(
            (0..3).all(|c| got[c].abs_diff(expected[c]) <= 1),
            "on {ground}: {got:?} is not {expected:?}"
        );
    }
}

#[test]
fn a_flate_stencil_mask_paints_only_its_marked_samples() {
    // Each row: the left four samples 0 (painted), the right four 1.
    let mask = hex_flate(&[0x0F; 8]);
    let dict = "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ImageMask true /Filter [/ASCIIHexDecode /FlateDecode]";
    let doc = page(
        "<< /XObject << /Im0 5 0 R >> >>",
        "1 0 0 rg q 100 0 0 100 0 0 cm /Im0 Do Q",
        vec![Stream(dict, &mask)],
    );
    assert_eq!(rgb(&doc, 25, 50), RED);
    assert_eq!(rgb(&doc, 75, 50), WHITE);
}

#[test]
fn a_stencil_mask_paints_at_the_fill_alpha_as_a_path_does() {
    let dict = "/Type /XObject /Subtype /Image /Width 8 /Height 1 /ImageMask true";
    for (alpha, colour, expected) in [
        ("0.5", "0 g", [128, 128, 128]),
        ("0.5", "1 0 0 rg", [255, 128, 128]),
        ("0.2", "0 g", [204, 204, 204]),
        ("1", "1 0 0 rg", RED),
        ("0", "0 g", WHITE),
    ] {
        let doc = page(
            &format!("<< /XObject << /Im0 5 0 R >> /ExtGState << /G0 << /ca {alpha} >> >> >>"),
            &format!("/G0 gs {colour} 0 0 50 100 re f q 50 0 0 100 50 0 cm /Im0 Do Q"),
            vec![Stream(dict, "\0")],
        );
        for (x, painted) in [(25, "path"), (75, "stencil")] {
            let got = rgb(&doc, x, 50);
            assert!(
                (0..3).all(|c| got[c].abs_diff(expected[c]) <= 1),
                "{painted}, {colour} at {alpha}: {got:?} is not {expected:?}"
            );
        }
    }
}

fn red_jpeg() -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 95)
        .encode(&solid(255, 0, 0, 64), 8, 8, image::ExtendedColorType::Rgb8)
        .unwrap();
    buf.into_inner()
}

#[test]
fn a_flate_wrapped_jpeg_still_renders() {
    let data = hex_flate(&red_jpeg());
    let dict = format!("{RGB_8X8} /Filter [/ASCIIHexDecode /FlateDecode /DCTDecode]");
    let doc = image_page(Stream(&dict, &data), vec![]);
    let [r, g, b] = rgb(&doc, 50, 50);
    assert!(r > 240 && g < 20 && b < 20, "{:?}", [r, g, b]);
}

#[test]
fn the_svg_renderer_emits_a_flate_image() {
    let data = hex_flate(&solid(255, 0, 0, 64));
    let dict = format!("{RGB_8X8} /Filter [/ASCIIHexDecode /FlateDecode]");
    let doc = image_page(Stream(&dict, &data), vec![]);
    let svg = render_page_to_svg(&doc, 0).unwrap();
    assert!(svg.contains("<image"), "{svg}");
}

/// A page drawing `/Im0` (object 5), then filling the whole page red.
fn image_then_red_fill(image: Obj<'_>, rest: Vec<Obj<'_>>) -> justpdf_core::PdfDocument {
    let mut objs = vec![image];
    objs.extend(rest);
    page(
        "<< /XObject << /Im0 5 0 R >> >>",
        "q 100 0 0 100 0 0 cm /Im0 Do Q 1 0 0 rg 0 0 100 100 re f",
        objs,
    )
}

#[test]
fn an_image_of_no_or_overflowing_size_is_skipped_and_the_page_goes_on() {
    for dict in [
        "/Type /XObject /Subtype /Image /Width 0 /Height 1 /ImageMask true /Filter /ASCIIHexDecode",
        "/Type /XObject /Subtype /Image /Width -1 /Height 1 /ImageMask true /Filter /ASCIIHexDecode",
        "/Type /XObject /Subtype /Image /Width 0 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode",
        "/Type /XObject /Subtype /Image /Width 70000 /Height 70000 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode",
        "/Type /XObject /Subtype /Image /Width 70000 /Height 70000 /ImageMask true /Filter /ASCIIHexDecode",
    ] {
        let doc = image_then_red_fill(Stream(dict, "00>"), vec![]);
        assert_eq!(rgb(&doc, 50, 50), RED, "{dict}");
    }
}

#[test]
fn a_mask_of_no_or_overflowing_size_does_not_stop_the_page() {
    let red = hex_flate(&solid(255, 0, 0, 64));
    for (key, mask_dict) in [
        (
            "SMask",
            "/Type /XObject /Subtype /Image /Width 0 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode",
        ),
        (
            "SMask",
            "/Type /XObject /Subtype /Image /Width 70000 /Height 70000 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode",
        ),
        (
            "Mask",
            "/Type /XObject /Subtype /Image /Width 0 /Height 8 /ImageMask true /Filter /ASCIIHexDecode",
        ),
        (
            "Mask",
            "/Type /XObject /Subtype /Image /Width 70000 /Height 70000 /ImageMask true /Filter /ASCIIHexDecode",
        ),
    ] {
        let dict = format!("{RGB_8X8} /Filter [/ASCIIHexDecode /FlateDecode] /{key} 6 0 R");
        let doc = image_then_red_fill(Stream(&dict, &red), vec![Stream(mask_dict, "00>")]);
        assert_eq!(rgb(&doc, 50, 50), RED, "{key}: {mask_dict}");
    }
}

#[test]
fn a_jpeg_takes_its_size_from_the_codec_not_a_bad_dictionary_size() {
    let data = hex_flate(&red_jpeg());
    let dict = "/Type /XObject /Subtype /Image /Width 0 /Height 0 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter [/ASCIIHexDecode /FlateDecode /DCTDecode]";
    let doc = image_page(Stream(dict, &data), vec![]);
    let [r, g, b] = rgb(&doc, 50, 50);
    assert!(r > 240 && g < 20 && b < 20, "{:?}", [r, g, b]);
}

const BLUE: [u8; 3] = [0, 0, 255];

/// The colours at x 12, 30, 70 and 88 of row 50.
fn across(doc: &PdfDocument) -> [[u8; 3]; 4] {
    let px = pixels(doc, 0);
    [12, 30, 70, 88].map(|x| {
        let at = (50 * 100 + x) * 4;
        [px[at], px[at + 1], px[at + 2]]
    })
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02X}")).collect::<String>() + ">"
}

/// `rows` rows of the `bpc`-bit samples `row`, each padded to a byte, in hex.
fn packed(row: &[u32], bpc: usize, rows: usize) -> String {
    let mut bits: String = row.iter().map(|v| format!("{v:0bpc$b}")).collect();
    while !bits.len().is_multiple_of(8) {
        bits.push('0');
    }
    let bytes: Vec<u8> = (0..bits.len() / 8)
        .map(|i| u8::from_str_radix(&bits[i * 8..][..8], 2).unwrap())
        .collect();
    hex(&bytes.repeat(rows))
}

/// The entries of an image dictionary whose data is in hex.
fn image_dict(w: u32, h: u32, entries: &str) -> String {
    format!(
        "/Type /XObject /Subtype /Image /Width {w} /Height {h} {entries} /Filter /ASCIIHexDecode"
    )
}

/// A page covered by a `w` × `h` red image whose `/{key}` is `mask`.
fn red_image_under(w: u32, h: u32, key: &str, mask: Obj<'_>) -> PdfDocument {
    let entries = format!("/ColorSpace /DeviceRGB /BitsPerComponent 8 /{key} 6 0 R");
    image_page(
        Stream(
            &image_dict(w, h, &entries),
            &hex(&solid(255, 0, 0, (w * h) as usize)),
        ),
        vec![mask],
    )
}

/// A page covered by the stencil `dict` and `data` in red.
fn red_stencil(dict: &str, data: &str) -> PdfDocument {
    page(
        "<< /XObject << /Im0 5 0 R >> >>",
        "1 0 0 rg q 100 0 0 100 0 0 cm /Im0 Do Q",
        vec![Stream(dict, data)],
    )
}

const LEFT_RED: [[u8; 3]; 4] = [RED, RED, WHITE, WHITE];
const RIGHT_RED: [[u8; 3]; 4] = [WHITE, WHITE, RED, RED];

// ---- masks ----------------------------------------------------------------

#[test]
fn each_row_of_a_one_bit_mask_starts_on_a_byte() {
    let mask = packed(&[0, 0, 0, 0, 0, 1, 1, 1, 1, 1], 1, 10);
    let dict = image_dict(10, 10, "/ImageMask true");
    assert_eq!(across(&red_stencil(&dict, &mask)), LEFT_RED, "stencil");
    let doc = red_image_under(10, 10, "Mask", Stream(&dict, &mask));
    assert_eq!(across(&doc), LEFT_RED, "/Mask");
}

#[test]
fn an_smask_is_read_at_every_depth() {
    for bpc in [1, 2, 4, 8, 16] {
        let full = (1 << bpc) - 1;
        let mask = packed(&[0, 0, 0, 0, 0, full, full, full, full, full], bpc, 10);
        let entries = format!("/ColorSpace /DeviceGray /BitsPerComponent {bpc}");
        let dict = image_dict(10, 10, &entries);
        let doc = red_image_under(10, 10, "SMask", Stream(&dict, &mask));
        assert_eq!(across(&doc), RIGHT_RED, "{bpc} bits");
    }
}

#[test]
fn an_smask_in_colour_hides_where_it_is_black() {
    let smask = image_dict(2, 1, "/ColorSpace /DeviceRGB /BitsPerComponent 8");
    let doc = red_image_under(2, 1, "SMask", Stream(&smask, "000000FFFFFF>"));
    assert_eq!([rgb(&doc, 12, 50), rgb(&doc, 88, 50)], [WHITE, RED]);
}

#[test]
fn an_image_whose_entries_are_references_is_drawn_as_if_they_were_direct() {
    let left_0 = packed(&[0, 0, 0, 0, 1, 1, 1, 1], 1, 8);
    let black_white = [[0; 3], [0; 3], WHITE, WHITE];
    let gray = "/Width 8 /Height 8 /BitsPerComponent 1 /ColorSpace /DeviceGray";
    for (entries, value, expected) in [
        ("/Width 8 /Height 8 /ImageMask 6 0 R", "true", LEFT_RED),
        (&gray.replace("/Width 8", "/Width 6 0 R"), "8", black_white),
        (
            &gray.replace("/Height 8", "/Height 6 0 R"),
            "8",
            black_white,
        ),
        (
            &gray.replace("/BitsPerComponent 1", "/BitsPerComponent 6 0 R"),
            "1",
            black_white,
        ),
    ] {
        let dict = format!("/Type /XObject /Subtype /Image {entries} /Filter /ASCIIHexDecode");
        let doc = page(
            "<< /XObject << /Im0 5 0 R >> >>",
            "1 0 0 rg q 100 0 0 100 0 0 cm /Im0 Do Q",
            vec![Stream(&dict, &left_0), Plain(value)],
        );
        assert_eq!(across(&doc), expected, "{entries}");
    }
}

#[test]
fn a_mask_is_read_through_its_decode_array() {
    let left_0 = packed(&[0, 0, 0, 0, 1, 1, 1, 1], 1, 8);
    let stencil = image_dict(8, 8, "/ImageMask true /Decode [1 0]");
    assert_eq!(across(&red_stencil(&stencil, &left_0)), RIGHT_RED);
    let doc = red_image_under(8, 8, "Mask", Stream(&stencil, &left_0));
    assert_eq!(across(&doc), RIGHT_RED, "/Mask");

    let entries = "/ColorSpace /DeviceGray /BitsPerComponent 1 /Decode [1 0]";
    let smask = image_dict(8, 8, entries);
    let doc = red_image_under(8, 8, "SMask", Stream(&smask, &left_0));
    assert_eq!(across(&doc), LEFT_RED, "/SMask");
}

/// What the data leaves out reads as 0, as in any image.
#[test]
fn the_rows_a_mask_does_not_hold_read_as_0() {
    let first_row = "FF>";
    let stencil = image_dict(8, 8, "/ImageMask true");
    let entries = "/ColorSpace /DeviceGray /BitsPerComponent 1";
    let smask = image_dict(8, 8, entries);
    for (what, doc, top, rest) in [
        ("stencil", red_stencil(&stencil, first_row), WHITE, RED),
        (
            "/Mask",
            red_image_under(8, 8, "Mask", Stream(&stencil, first_row)),
            WHITE,
            RED,
        ),
        (
            "/SMask",
            red_image_under(8, 8, "SMask", Stream(&smask, first_row)),
            RED,
            WHITE,
        ),
    ] {
        assert_eq!([rgb(&doc, 50, 3), rgb(&doc, 50, 60)], [top, rest], "{what}");
    }
}

/// PDFium 4.30.0 draws the image whatever the `/Filter` of the empty stream,
/// and hides it under a mask of one byte.
#[test]
fn an_smask_whose_stream_is_empty_is_ignored() {
    let gray = "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceGray";
    for entries in [
        "/BitsPerComponent 8",
        "/BitsPerComponent 8 /Filter /FlateDecode",
        "/BitsPerComponent 1 /Filter /CCITTFaxDecode /DecodeParms << /K -1 /Columns 8 /Rows 8 >>",
    ] {
        let smask = format!("{gray} {entries}");
        let doc = red_image_under(8, 8, "SMask", Stream(&smask, ""));
        assert_eq!(across(&doc), [RED; 4], "{entries}");
    }
    let one_byte = image_dict(8, 8, "/ColorSpace /DeviceGray /BitsPerComponent 8");
    let doc = red_image_under(8, 8, "SMask", Stream(&one_byte, "FF>"));
    assert_eq!(across(&doc), [WHITE; 4], "one byte");
}

/// ISO 32000-1 Table 89: an `/SMask` overrides the `/Mask`. PDFium 4.30.0 does
/// not go back to the `/Mask` when it cannot use the `/SMask`, but reads it when
/// the `/SMask` is no stream.
#[test]
fn the_mask_of_an_image_with_an_smask_is_not_read() {
    let image = image_dict(
        8,
        8,
        "/ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 6 0 R /Mask 7 0 R",
    );
    let red = hex(&solid(255, 0, 0, 64));
    let left = packed(&[0, 0, 0, 0, 1, 1, 1, 1], 1, 8);
    let mask = image_dict(8, 8, "/ImageMask true");
    let gray = "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8";
    let opaque = image_dict(8, 8, "/ColorSpace /DeviceGray /BitsPerComponent 8");
    let no_jpeg = format!("{gray} /Filter /DCTDecode");
    for (what, smask, expected) in [
        ("opaque", Stream(&opaque, &hex(&[255; 64])), [RED; 4]),
        ("empty", Stream(gray, ""), [RED; 4]),
        ("not decodable", Stream(&no_jpeg, "no JPEG"), [RED; 4]),
        ("no stream", Plain("null"), LEFT_RED),
    ] {
        let doc = image_page(Stream(&image, &red), vec![smask, Stream(&mask, &left)]);
        assert_eq!(across(&doc), expected, "{what}");
    }
}

#[test]
fn a_mask_of_another_size_covers_the_whole_image() {
    for (image, mask) in [(8, 4), (8, 16), (1, 8), (6, 4)] {
        let half = mask as usize / 2;
        let row = [vec![0; half], vec![1; half]].concat();
        let data = packed(&row, 1, mask as usize);

        let entries = "/ColorSpace /DeviceGray /BitsPerComponent 1";
        let smask = image_dict(mask, mask, entries);
        let doc = red_image_under(image, image, "SMask", Stream(&smask, &data));
        assert_eq!(across(&doc), RIGHT_RED, "/SMask {mask} on {image}");

        let explicit = image_dict(mask, mask, "/ImageMask true");
        let doc = red_image_under(image, image, "Mask", Stream(&explicit, &data));
        assert_eq!(across(&doc), LEFT_RED, "/Mask {mask} on {image}");
    }
}

#[test]
fn an_image_and_a_mask_each_larger_one_way_keep_all_their_samples() {
    let image = image_dict(
        2,
        1,
        "/ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 6 0 R",
    );
    let smask = image_dict(1, 2, "/ColorSpace /DeviceGray /BitsPerComponent 8");
    let doc = image_page(
        Stream(&image, "FF00000000FF>"),
        vec![Stream(&smask, "00FF>")],
    );
    assert_eq!([rgb(&doc, 12, 12), rgb(&doc, 88, 12)], [WHITE, WHITE]);
    assert_eq!([rgb(&doc, 12, 88), rgb(&doc, 88, 88)], [RED, BLUE]);
}

/// 30000 × 30000 pixels are more than `rgba_len` allows, so the image keeps its
/// width of 1 and takes the first sample of the mask's row.
#[test]
fn a_mask_that_would_make_the_image_too_large_is_brought_to_the_image() {
    let n = 30_000;
    let image = "/Type /XObject /Subtype /Image /Width 1 /Height 30000 /ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 6 0 R /Filter [/ASCIIHexDecode /FlateDecode]";
    let smask = "/Type /XObject /Subtype /Image /Width 30000 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter [/ASCIIHexDecode /FlateDecode]";
    let red = hex_flate(&solid(255, 0, 0, n));
    for (first, others, expected) in [(255, 0, RED), (0, 255, WHITE)] {
        let mut mask = vec![others; n];
        mask[0] = first;
        let doc = image_page(Stream(image, &red), vec![Stream(smask, &hex_flate(&mask))]);
        assert_eq!(rgb(&doc, 50, 50), expected, "first sample {first}");
    }
}

/// Eight rows of four black and four white pixels, in CCITT Group 4 (ITU-T
/// T.6), and as a JBIG2 page holding them as one MMR-coded generic region.
const HALF_BLACK_G4: &str = "26AFFFFFF0010010>";
const HALF_BLACK_JBIG2: &str = "000000003000010000001300000008000000080000000000000000000000000000012600010000001A00000008000000080000000000000000000126AFFFFFF0010010>";

#[test]
fn a_stencil_in_ccitt_or_jbig2_paints_its_black_pixels() {
    for (filter, parms, data) in [
        (
            "CCITTFaxDecode",
            "<< /K -1 /Columns 8 /Rows 8 >>",
            HALF_BLACK_G4,
        ),
        ("JBIG2Decode", "null", HALF_BLACK_JBIG2),
    ] {
        let dict = format!(
            "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ImageMask true /Filter [/ASCIIHexDecode /{filter}] /DecodeParms [null {parms}]"
        );
        assert_eq!(across(&red_stencil(&dict, data)), LEFT_RED, "{filter}");
    }
}

#[test]
fn a_stencil_ignores_a_colour_space() {
    let mask = packed(&[0, 0, 0, 0, 1, 1, 1, 1], 1, 8);
    let dict = image_dict(8, 8, "/ImageMask true /ColorSpace /DeviceRGB");
    assert_eq!(across(&red_stencil(&dict, &mask)), LEFT_RED);
}

#[test]
fn an_explicit_mask_that_is_no_image_mask_is_read_without_its_colour_space() {
    let mask = packed(&[0, 0, 0, 0, 1, 1, 1, 1], 1, 8);
    for space in ["", "/ColorSpace [/Indexed /DeviceGray 1 <FF00>]"] {
        let dict = image_dict(8, 8, &format!("/BitsPerComponent 1 {space}"));
        let doc = red_image_under(8, 8, "Mask", Stream(&dict, &mask));
        assert_eq!(across(&doc), LEFT_RED, "{space}");
    }
}

#[test]
fn a_stencil_that_does_not_decode_paints_nothing() {
    let dict =
        "/Type /XObject /Subtype /Image /Width 8 /Height 1 /ImageMask true /Filter /FlateDecode";
    assert_eq!(across(&red_stencil(dict, "not deflate")), [WHITE; 4]);
}

// ---- inline images --------------------------------------------------------

/// A page covered by the inline image `BI {entries} ID {data} EI`, with red as
/// the fill colour.
fn inline_page(resources: &str, entries: &str, data: &str) -> PdfDocument {
    page(
        resources,
        &format!("1 0 0 rg q 100 0 0 100 0 0 cm BI {entries} ID {data} EI Q"),
        vec![],
    )
}

#[test]
fn an_inline_image_is_drawn_whichever_way_its_entries_are_spelled() {
    let pixels = solid(0, 0, 255, 4);
    let filtered: Vec<u8> = [[0, 0, 0, 255, 0, 0, 255]; 2].concat();
    for (entries, data) in [
        ("/W 2 /H 2 /CS /RGB /BPC 8 /F /AHx", hex(&pixels)),
        (
            "/W 2 /H 2 /CS /RGB /BPC 8 /F [/AHx /Fl]",
            hex_flate(&pixels),
        ),
        (
            "/W 2 /H 2 /CS /RGB /BPC 8 /F [/AHx /Fl] /DP [null << /Predictor 15 /Colors 3 /Columns 2 >>]",
            hex_flate(&filtered),
        ),
        (
            "/Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 4 /Filter /ASCIIHexDecode",
            "00F00F00F00F>".to_string(),
        ),
        (
            "/W 2 /H 2 /CS /RGB /BPC 8 /D [1 0 1 0 1 0] /F /AHx",
            hex(&solid(255, 255, 0, 4)),
        ),
    ] {
        let doc = inline_page("<< >>", entries, &data);
        assert_eq!(across(&doc), [BLUE; 4], "{entries}");
    }
}

#[test]
fn an_inline_stencil_paints_in_the_fill_colour() {
    let left_0 = packed(&[0, 0, 0, 0, 1, 1, 1, 1], 1, 8);
    let doc = inline_page("<< >>", "/W 8 /H 8 /IM true /F /AHx", &left_0);
    assert_eq!(across(&doc), LEFT_RED);
    let doc = inline_page("<< >>", "/W 8 /H 8 /IM true /D [1 0] /F /AHx", &left_0);
    assert_eq!(across(&doc), RIGHT_RED);
}

#[test]
fn an_inline_image_finds_its_colour_space() {
    let blue_red = "[/Indexed /DeviceRGB 1 <0000FFFF0000>]";
    let named = format!("<< /ColorSpace << /C {blue_red} >> >>");
    for (resources, space) in [
        (named.as_str(), "/C"),
        ("<< >>", "[/I /RGB 1 <0000FFFF0000>]"),
    ] {
        let entries = format!("/W 2 /H 1 /BPC 8 /CS {space} /F /AHx");
        let doc = inline_page(resources, &entries, "0001>");
        assert_eq!(
            [rgb(&doc, 12, 50), rgb(&doc, 88, 50)],
            [BLUE, RED],
            "{space}"
        );
    }
}

#[test]
fn a_device_space_of_an_inline_image_is_not_looked_up() {
    let resources = "<< /ColorSpace << /RGB [/Indexed /DeviceRGB 0 <FF0000>] >> >>";
    let doc = inline_page(resources, "/W 1 /H 1 /BPC 8 /CS /RGB /F /AHx", "0000FF>");
    assert_eq!(rgb(&doc, 50, 50), BLUE);
}

#[test]
fn an_inline_image_in_a_form_finds_its_colour_space_in_the_forms_resources() {
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /ColorSpace << /C [/Indexed /DeviceRGB 0 <0000FF>] >> >>";
    let doc = page(
        "<< /XObject << /F0 5 0 R >> /ColorSpace << /C [/Indexed /DeviceRGB 0 <FF0000>] >> >>",
        "/F0 Do",
        vec![Stream(
            form,
            "q 100 0 0 100 0 0 cm BI /W 1 /H 1 /BPC 8 /CS /C /F /AHx ID 00> EI Q",
        )],
    );
    assert_eq!(rgb(&doc, 50, 50), BLUE);
}

/// Only an image's own mask overrides the soft mask, which hides everything
/// here; an inline image has none (ISO 32000-1 Table 93), nor has a stencil.
#[test]
fn a_mask_entry_an_image_cannot_have_does_not_lift_the_soft_mask() {
    let group = "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency >>";
    let stencil = image_dict(1, 1, "/ImageMask true /Mask [9 9]");
    for draw in [
        "BI /W 1 /H 1 /BPC 8 /CS /G /Mask [9 9] /F /AHx ID 00> EI",
        "/Im0 Do",
    ] {
        let doc = page(
            "<< /XObject << /Im0 6 0 R >> /ExtGState << /G0 << /SMask << /S /Luminosity /G 5 0 R >> >> >> >>",
            &format!("/G0 gs q 100 0 0 100 0 0 cm {draw} Q"),
            vec![
                Stream(group, "0 g 0 0 100 100 re f"),
                Stream(&stencil, "00>"),
            ],
        );
        assert_eq!(rgb(&doc, 50, 50), WHITE, "{draw}");
    }
}

#[test]
fn a_broken_inline_image_does_not_stop_the_page() {
    for entries in ["/W 2 /CS /RGB /BPC 8", "/W 2 /H 2 /CS /RGB /BPC 8 /F /Fl"] {
        let content = format!("BI {entries} ID abc EI 1 0 0 rg 0 0 100 100 re f");
        let doc = page("<< >>", &content, vec![]);
        assert_eq!(rgb(&doc, 50, 50), RED, "{entries}");
    }
}

#[test]
fn an_inline_image_is_drawn_whether_or_not_whitespace_precedes_its_ei() {
    for ei in ["EI", "\nEI"] {
        for (entries, data) in [
            ("/W 1 /H 1 /CS /RGB /BPC 8 /F /AHx", "0000FF>"),
            ("/W 2 /H 2 /IM true", " \0"),
        ] {
            let content = format!(
                "0 0 1 rg q 50 0 0 100 0 0 cm BI {entries} ID {data}{ei} Q 1 0 0 rg 50 0 50 100 re f"
            );
            let doc = page("<< >>", &content, vec![]);
            assert_eq!(across(&doc), [BLUE, BLUE, RED, RED], "{content}");
        }
    }
}

#[test]
fn an_inline_image_without_data_paints_nothing() {
    for entries in ["/W 8 /H 8 /IM true", "/W 1 /H 1 /CS /G /BPC 8"] {
        let content = format!("1 0 0 rg q 100 0 0 100 0 0 cm BI {entries} /F /AHx ID EI Q");
        let doc = page("<< >>", &content, vec![]);
        assert_eq!(across(&doc), [WHITE; 4], "{entries}");
        let svg = render_page_to_svg(&doc, 0).unwrap();
        assert!(!svg.contains("<image"), "{entries}: {svg}");
    }
}

// ---- SVG ------------------------------------------------------------------

/// An `<image>` of the page's SVG: its size, the straight RGBA of its pixels,
/// and its opacity.
struct SvgImage {
    size: (u32, u32),
    rgba: Vec<[u8; 4]>,
    opacity: Option<String>,
}

fn base64_decode(text: &str) -> Vec<u8> {
    let digits: Vec<u32> = text
        .bytes()
        .filter(|&b| b != b'=')
        .map(|b| match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            _ => 63,
        })
        .map(u32::from)
        .collect();
    digits
        .chunks(4)
        .flat_map(|c| {
            let n = c.iter().fold(0, |n, d| n << 6 | d) << (6 * (4 - c.len()));
            n.to_be_bytes()[1..c.len()].to_vec()
        })
        .collect()
}

/// The only `<image>` of the page's SVG, checked to cover the whole page with
/// its first row at the top.
fn svg_image(doc: &PdfDocument) -> SvgImage {
    let svg = render_page_to_svg(doc, 0).unwrap();
    let parsed = Document::parse(&svg).unwrap();
    let images: Vec<_> = parsed
        .descendants()
        .filter(|n| n.tag_name().name() == "image")
        .collect();
    let [node] = images[..] else {
        panic!("{} images in {svg}", images.len());
    };
    let href = node.attribute("href").unwrap();
    let png = base64_decode(href.strip_prefix("data:image/png;base64,").unwrap());
    let decoded = image::load_from_memory(&png).unwrap().to_rgba8();
    let size = decoded.dimensions();

    let attribute = |name| numbers(node.attribute(name).unwrap());
    let (w, h) = (attribute("width")[0], attribute("height")[0]);
    assert_eq!((w, h), (size.0 as f64, size.1 as f64));
    let m = attribute("transform");
    let corner = |x, y| [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]];
    for (got, expected) in [(corner(0.0, 0.0), [0.0, 0.0]), (corner(w, h), [100.0; 2])] {
        assert!(
            (0..2).all(|i| (got[i] - expected[i]).abs() < 0.001),
            "{got:?} is not {expected:?}"
        );
    }
    SvgImage {
        size,
        rgba: decoded.pixels().map(|p| p.0).collect(),
        opacity: node.attribute("opacity").map(str::to_string),
    }
}

const CLEAR: [u8; 4] = [0; 4];

#[test]
fn the_svg_renderer_draws_an_inline_image() {
    let doc = inline_page(
        "<< >>",
        "/W 2 /H 1 /CS /RGB /BPC 8 /F /AHx",
        "FF00000000FF>",
    );
    let image = svg_image(&doc);
    assert_eq!(image.size, (2, 1));
    assert_eq!(image.rgba, [[255, 0, 0, 255], [0, 0, 255, 255]]);
}

#[test]
fn the_svg_renderer_paints_a_stencil_in_the_fill_colour() {
    let red = [255, 0, 0, 255];
    let dict = image_dict(2, 1, "/ImageMask true");
    let xobject = page(
        "<< /XObject << /Im0 5 0 R >> /ExtGState << /G0 << /ca 0.5 >> >> >>",
        "/G0 gs 1 0 0 rg q 100 0 0 100 0 0 cm /Im0 Do Q",
        vec![Stream(&dict, "40>")],
    );
    let image = svg_image(&xobject);
    assert_eq!(image.rgba, [red, CLEAR]);
    assert_eq!(image.opacity.as_deref(), Some("0.5"));

    let inline = inline_page("<< >>", "/W 2 /H 1 /IM true /F /AHx", "40>");
    assert_eq!(svg_image(&inline).rgba, [red, CLEAR]);
}

#[test]
fn an_svg_stencil_has_the_colour_a_path_filled_with_it_has() {
    let content =
        "0.5 g 0 0 100 100 re f q 100 0 0 100 0 0 cm BI /W 1 /H 1 /IM true /F /AHx ID 00> EI Q";
    let doc = page("<< >>", content, vec![]);
    let svg = render_page_to_svg(&doc, 0).unwrap();
    let [r, g, b, _] = svg_image(&doc).rgba[0];
    assert!(
        svg.contains(&format!("fill=\"rgb({r},{g},{b})\"")),
        "{r} {g} {b}: {svg}"
    );
}

#[test]
fn the_svg_renderer_applies_an_images_own_masks() {
    let smask = image_dict(2, 1, "/ColorSpace /DeviceGray /BitsPerComponent 8");
    let image = svg_image(&red_image_under(1, 1, "SMask", Stream(&smask, "80FF>")));
    assert_eq!(image.size, (2, 1));
    assert_eq!(image.rgba, [[255, 0, 0, 128], [255, 0, 0, 255]]);

    let mask = image_dict(2, 1, "/ImageMask true");
    let image = svg_image(&red_image_under(1, 1, "Mask", Stream(&mask, "40>")));
    let alpha: Vec<u8> = image.rgba.iter().map(|p| p[3]).collect();
    assert_eq!(alpha, [255, 0]);
}

// ---- Opacity inside JPEG 2000 data (/SMaskInData, #230) --------------------

/// 29 × 23, RGB and an opacity channel.
const RGBA_JP2: &[u8] = include_bytes!("../../justpdf-core/tests/fixtures/jpx/cdef_alpha.jp2");

/// The samples of one channel of `RGBA_JP2`, as OpenJPEG decodes it.
fn jp2_channel(c: usize) -> Vec<u8> {
    let path = format!(
        "{}/../justpdf-core/tests/fixtures/jpx/cdef_alpha_{c}.pgx",
        env!("CARGO_MANIFEST_DIR")
    );
    let data = std::fs::read(path).unwrap();
    data[data.len() - 29 * 23..].to_vec()
}

fn jp2_page(entries: &str, ground: &str, rest: Vec<Obj<'_>>) -> PdfDocument {
    let dict = format!(
        "/Type /XObject /Subtype /Image /Width 29 /Height 23 /ColorSpace /DeviceRGB /Filter [/ASCIIHexDecode /JPXDecode] {entries}"
    );
    let data = hex(RGBA_JP2);
    let mut objects = vec![Stream(&dict, &data)];
    objects.extend(rest);
    page(
        "<< /XObject << /Im0 5 0 R >> /ExtGState << /G0 << /SMask << /S /Alpha /G 7 0 R >> >> >> >>",
        &format!("{ground} q 100 0 0 100 0 0 cm /Im0 Do Q"),
        objects,
    )
}

#[test]
fn both_renderers_use_the_opacity_inside_a_jpx_image_only_when_smask_in_data_says_so() {
    let opacity = jp2_channel(3);
    for (entries, alpha) in [
        ("", vec![255; opacity.len()]),
        ("/SMaskInData 0", vec![255; opacity.len()]),
        ("/SMaskInData 1", opacity.clone()),
    ] {
        let doc = jp2_page(entries, "", vec![]);
        let got: Vec<u8> = svg_image(&doc).rgba.iter().map(|p| p[3]).collect();
        assert!(got == alpha, "{entries}");
    }

    let ground = "0 g 0 0 100 100 re f";
    let smask = image_dict(29, 23, "/ColorSpace /DeviceGray /BitsPerComponent 8");
    let beside = jp2_page("/SMask 6 0 R", ground, vec![Stream(&smask, &hex(&opacity))]);
    let inside = jp2_page("/SMaskInData 1", ground, vec![]);
    assert!(pixels(&inside, 0) == pixels(&beside, 0));
}

#[test]
fn the_opacity_inside_a_jpx_image_stands_in_for_its_smask_and_mask() {
    let clear = image_dict(1, 1, "/ColorSpace /DeviceGray /BitsPerComponent 8");
    let doc = jp2_page(
        "/SMaskInData 1 /SMask 6 0 R",
        "",
        vec![Stream(&clear, "00>")],
    );
    let got: Vec<u8> = svg_image(&doc).rgba.iter().map(|p| p[3]).collect();
    assert!(got == jp2_channel(3));

    let hidden = image_dict(1, 1, "/ImageMask true");
    let doc = jp2_page(
        "/SMaskInData 1 /Mask 6 0 R",
        "",
        vec![Stream(&hidden, "80>")],
    );
    let got: Vec<u8> = svg_image(&doc).rgba.iter().map(|p| p[3]).collect();
    assert!(got == jp2_channel(3));
}

#[test]
fn the_opacity_inside_a_jpx_image_overrides_the_soft_mask() {
    let empty_group =
        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency >>";
    let drawn = |entries| {
        let doc = jp2_page(
            entries,
            "/G0 gs",
            vec![common::Plain("null"), Stream(empty_group, "")],
        );
        (0..10).any(|i| rgb(&doc, i * 10 + 5, 50) != WHITE)
    };
    assert!(!drawn(""));
    assert!(drawn("/SMaskInData 1"));
}

/// ISO 32000-1 §7.4.9: a JPX image has a `/Decode` only as an image mask.
#[test]
fn the_decode_of_a_jpx_image_or_soft_mask_is_not_applied() {
    let colours = |entries| svg_image(&jp2_page(entries, "", vec![])).rgba;
    assert!(colours("/Decode [1 0 1 0 1 0]") == colours(""));

    let gray_jp2 =
        include_bytes!("../../justpdf-core/tests/fixtures/jpx/gray_lossless.jp2").as_slice();
    let under_smask = |decode: &str| {
        let smask = format!(
            "/Type /XObject /Subtype /Image /Width 29 /Height 23 /ColorSpace /DeviceGray /Filter [/ASCIIHexDecode /JPXDecode] {decode}"
        );
        let doc = jp2_page("/SMask 6 0 R", "", vec![Stream(&smask, &hex(gray_jp2))]);
        svg_image(&doc).rgba
    };
    let plain = under_smask("");
    assert!(
        plain.iter().any(|p| p[3] != 255),
        "the soft mask is not used"
    );
    assert!(under_smask("/Decode [1 0]") == plain);
}
