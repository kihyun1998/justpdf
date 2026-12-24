//! Image XObjects and their masks reach `decode_image` as raw stream bytes,
//! decoded once, in the raster and SVG renderers.

mod common;

use common::{Obj, RED, Stream, WHITE, page, rgb};
use justpdf_core::writer::encode::make_stream;
use justpdf_render::render_page_to_svg;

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
