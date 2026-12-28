//! Glyphs follow the whole text rendering matrix, `Tz` included, in the raster
//! and the SVG renderer (ISO 32000-1 §9.4.4, #523).

mod common;

use common::{Plain, Stream, bounds, numbers, pdf};
use justpdf_core::PdfDocument;
use justpdf_render::{RenderOptions, render_page_to_pixmap, render_page_to_svg};
use roxmltree::Document;

fn doc_with(page_entries: &str, text: &str) -> PdfDocument {
    let page = format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] {page_entries} /Contents 4 0 R \
         /Resources << /Font << /F 5 0 R /B 6 0 R >> >> >>"
    );
    pdf(&[
        Plain("<< /Type /Catalog /Pages 2 0 R >>"),
        Plain("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        Plain(&page),
        Stream("", &format!("BT {text} ET")),
        Plain("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"),
        Plain(
            "<< /Type /Font /Subtype /Type0 /BaseFont /None /Encoding /Identity-H \
             /DescendantFonts [<< /Type /Font /Subtype /CIDFontType2 /BaseFont /None \
             /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
             /DW 1000 >>] >>",
        ),
    ])
}

fn doc(text: &str) -> PdfDocument {
    doc_with("", text)
}

fn ink(doc: &PdfDocument) -> Option<[f64; 4]> {
    let px = render_page_to_pixmap(doc, 0, &RenderOptions::default()).unwrap();
    let dark: Vec<[f64; 2]> = px
        .data
        .chunks_exact(4)
        .zip(0u32..)
        .filter(|(p, _)| p[0] < 128)
        .map(|(_, i)| [f64::from(i % px.width), f64::from(i / px.width)])
        .collect();
    (!dark.is_empty()).then(|| bounds(dark))
}

#[cfg(feature = "base14-fonts")]
fn assert_ink(text: &str, pdfium: [f64; 4]) {
    let ours = ink(&doc(text)).unwrap_or_else(|| panic!("{text}: no ink"));
    assert!(
        ours.iter().zip(pdfium).all(|(a, b)| (a - b).abs() <= 1.0),
        "{text}: {ours:?}, PDFium {pdfium:?}"
    );
}

#[cfg(feature = "base14-fonts")]
#[test]
fn raster_glyphs_are_scaled_by_tz() {
    assert_ink(
        "/F 40 Tf 100 Tz 10 50 Td (H) Tj",
        [13.0, 121.0, 35.0, 149.0],
    );
    assert_ink("/F 40 Tf 50 Tz 10 50 Td (H) Tj", [12.0, 121.0, 22.0, 149.0]);
    assert_ink(
        "/F 40 Tf 200 Tz 10 50 Td (H) Tj",
        [16.0, 121.0, 60.0, 149.0],
    );
    assert_ink(
        "/F 40 Tf -100 Tz 100 50 Td (F) Tj",
        [77.0, 121.0, 96.0, 149.0],
    );
    assert_ink(
        "/F 40 Tf 50 Tz 0 1 -1 0 100 50 Tm (F) Tj",
        [71.0, 139.0, 99.0, 147.0],
    );
}

#[cfg(feature = "base14-fonts")]
#[test]
fn raster_glyphs_are_moved_by_ts() {
    assert_ink("/F 40 Tf 15 Ts 10 50 Td (H) Tj", [13.0, 106.0, 35.0, 134.0]);
    assert_ink(
        "/F 40 Tf 50 Tz -15 Ts 10 50 Td (H) Tj",
        [12.0, 136.0, 22.0, 164.0],
    );
}

#[test]
fn raster_placeholder_boxes_are_moved_by_ts() {
    for (ts, top) in [(15, 111.0), (-15, 141.0)] {
        let doc = doc(&format!("/B 40 Tf {ts} Ts 10 50 Td <0041> Tj"));
        assert_eq!(ink(&doc), Some([10.0, top, 49.0, top + 31.0]), "{ts} Ts");
    }
}

#[test]
fn raster_glyphs_under_zero_tz_leave_no_ink() {
    assert_eq!(ink(&doc("/F 40 Tf 0 Tz 10 50 Td (H) Tj")), None);
    assert_eq!(ink(&doc("/B 40 Tf 0 Tz 10 50 Td <0041> Tj")), None);
}

#[test]
fn raster_placeholder_boxes_are_scaled_by_tz() {
    for (tz, right) in [(100, 49.0), (50, 29.0), (200, 89.0)] {
        let doc = doc(&format!("/B 40 Tf {tz} Tz 10 50 Td <0041> Tj"));
        assert_eq!(ink(&doc), Some([10.0, 126.0, right, 157.0]), "{tz} Tz");
    }
}

#[test]
fn svg_placeholder_boxes_are_scaled_by_tz() {
    for (tz, right) in [(100, 50.0), (50, 30.0), (200, 90.0), (-100, -30.0)] {
        let doc = doc(&format!("/B 40 Tf {tz} Tz 10 50 Td <00C8> Tj"));
        let svg = render_page_to_svg(&doc, 0).unwrap();
        let svg = Document::parse(&svg).unwrap();
        let path = svg
            .descendants()
            .find(|n| n.has_tag_name(("http://www.w3.org/2000/svg", "path")))
            .unwrap();
        let [a, b, c, d, e, f] = numbers(path.attribute("transform").unwrap())
            .try_into()
            .unwrap();
        let corners = numbers(path.attribute("d").unwrap());
        let corners = corners
            .chunks(2)
            .map(|p| [a * p[0] + c * p[1] + e, b * p[0] + d * p[1] + f]);
        let expected = [f64::min(10.0, right), 126.0, f64::max(10.0, right), 158.0];
        assert_eq!(bounds(corners), expected, "{tz} Tz");
    }
}

struct Text {
    transform: Option<String>,
    x: Option<f64>,
    y: Option<f64>,
    font_size: f64,
}

fn text(doc: &PdfDocument) -> Text {
    let svg = render_page_to_svg(doc, 0).unwrap();
    let xml = Document::parse(&svg).unwrap();
    let mut texts = xml.descendants().filter(|n| n.tag_name().name() == "text");
    let node = texts.next().unwrap_or_else(|| panic!("no text: {svg}"));
    assert!(texts.next().is_none(), "{svg}");
    let number = |name| node.attribute(name).map(|v| v.parse::<f64>().unwrap());
    Text {
        transform: node.attribute("transform").map(str::to_string),
        x: number("x"),
        y: number("y"),
        font_size: number("font-size").unwrap(),
    }
}

fn origin_em_right_em_up(doc: &PdfDocument) -> [[f64; 2]; 3] {
    let t = text(doc);
    let [a, b, c, d, e, f] = t.transform.map_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0], |t| {
        numbers(&t).try_into().unwrap()
    });
    let (x, y) = (t.x.unwrap_or(0.0), t.y.unwrap_or(0.0));
    [
        [a * x + c * y + e, b * x + d * y + f],
        [a * t.font_size, b * t.font_size],
        [-c * t.font_size, -d * t.font_size],
    ]
}

fn assert_placed(doc: &PdfDocument, expected: [[f64; 2]; 3], case: &str) {
    let got = origin_em_right_em_up(doc);
    let near = got
        .iter()
        .flatten()
        .zip(expected.iter().flatten())
        .all(|(a, b)| (a - b).abs() < 1e-4);
    assert!(near, "{case}: {got:?}, expected {expected:?}");
}

#[test]
fn svg_text_follows_the_text_rendering_matrix() {
    for (text, expected) in [
        ("50 Tz 10 50 Td", [[10.0, 150.0], [20.0, 0.0], [0.0, -40.0]]),
        (
            "200 Tz 10 50 Td",
            [[10.0, 150.0], [80.0, 0.0], [0.0, -40.0]],
        ),
        (
            "-100 Tz 100 50 Td",
            [[100.0, 150.0], [-40.0, 0.0], [0.0, -40.0]],
        ),
        (
            "0 1 -1 0 100 50 Tm",
            [[100.0, 150.0], [0.0, -40.0], [-40.0, 0.0]],
        ),
        (
            "50 Tz 0 1 -1 0 100 50 Tm",
            [[100.0, 150.0], [0.0, -20.0], [-40.0, 0.0]],
        ),
        (
            ".6 .8 -.8 .6 80 50 Tm",
            [[80.0, 150.0], [24.0, -32.0], [-32.0, -24.0]],
        ),
        (
            "1 0 0 -1 50 100 Tm",
            [[50.0, 100.0], [40.0, 0.0], [0.0, 40.0]],
        ),
        (
            "1 0 .5 1 50 100 Tm",
            [[50.0, 100.0], [40.0, 0.0], [20.0, -40.0]],
        ),
        (
            "1 .5 0 1 50 100 Tm",
            [[50.0, 100.0], [40.0, -20.0], [0.0, -40.0]],
        ),
        (
            "5 Ts 0 1 -1 0 100 50 Tm",
            [[95.0, 150.0], [0.0, -40.0], [-40.0, 0.0]],
        ),
    ] {
        let doc = doc(&format!("/F 40 Tf {text} (F) Tj"));
        assert_placed(&doc, expected, text);
        let [_, _, [x, y]] = expected;
        assert_eq!(
            self::text(&doc).font_size,
            (f64::hypot(x, y) * 1e4).round() / 1e4,
            "{text}"
        );
    }
}

#[test]
fn svg_text_turns_with_the_page() {
    assert_placed(
        &doc_with("/Rotate 90", "/F 40 Tf 50 100 Td (F) Tj"),
        [[100.0, 50.0], [0.0, 40.0], [40.0, 0.0]],
        "/Rotate 90",
    );
}

#[test]
fn svg_text_keeps_its_width_when_its_height_rounds() {
    assert_placed(
        &doc("/F 1 Tf 40 0 0 .00016 10 50 Tm (F) Tj"),
        [[10.0, 150.0], [40.0, 0.0], [0.0, -0.00016]],
        "a height of .00016",
    );
}

#[test]
fn svg_text_neither_scaled_nor_turned_has_no_transform() {
    for (text_state, size) in [
        ("/F 40 Tf 10 50 Td", 40.0),
        ("/F 20 Tf 2 0 0 2 10 50 Tm", 40.0),
        ("/F 40 Tf 50 Tz 2 0 0 1 10 50 Tm", 40.0),
        ("/F 1 Tf 10 Tz 3 0 0 .3 10 50 Tm", 0.3),
        ("/F 0 Tf 10 50 Td", 0.0),
    ] {
        let t = text(&doc(&format!("{text_state} (F) Tj")));
        assert_eq!(t.transform, None, "{text_state}");
        assert_eq!(
            (t.x, t.y, t.font_size),
            (Some(10.0), Some(150.0), size),
            "{text_state}"
        );
    }
}

#[test]
fn svg_text_that_cannot_be_placed_writes_no_nan_or_infinity() {
    let huge = format!("1{}", "0".repeat(300));
    for text in [
        "/F 0 Tf 50 Tz 0 1 -1 0 10 50 Tm".to_string(),
        "/F 40 Tf 0 Tz 10 50 Td".to_string(),
        "/F 40 Tf 1 0 0 0 10 50 Tm".to_string(),
        "/F 40 Tf 1 1 1 1 10 50 Tm".to_string(),
        "/F 40 Tf 0 0 0 0 10 50 Tm".to_string(),
        format!("/F {huge} Tf 0 {huge} -{huge} 0 10 50 Tm"),
        format!("/F {huge} Tf {huge} 0 0 {huge} 10 50 Tm"),
        format!("/F 40 Tf {huge} 0 0 .00001 10 50 Tm"),
        "/F 40 Tf 1 0 0 .000001 10 50 Tm".to_string(),
        format!("/F {huge} Tf 0 1000000 -1000000 0 10 50 Tm"),
        format!("{huge} 0 0 {huge} 0 0 cm /F 40 Tf {huge} 0 Td"),
    ] {
        let svg = render_page_to_svg(&doc(&format!("{text} (F) Tj")), 0).unwrap();
        let xml = Document::parse(&svg).unwrap();
        for attribute in xml.descendants().flat_map(|n| n.attributes()) {
            let value = attribute.value();
            assert!(
                !value.contains("NaN") && !value.contains("inf"),
                "{text}: {}={value}",
                attribute.name()
            );
        }
    }
}
