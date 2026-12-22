//! The SVG renderer's output is well-formed XML whatever a path is painted
//! with (#417).

mod common;

use std::collections::HashMap;

use common::{Stream, page};
use justpdf_render::render_page_to_svg;

/// The attributes of each `<path>` that `content` paints on a 100×100 page,
/// read by an XML parser.
fn painted_paths(content: &str) -> Vec<HashMap<String, String>> {
    let svg = render_page_to_svg(&page("<< >>", content, vec![]), 0).unwrap();
    let xml = roxmltree::Document::parse(&svg).unwrap_or_else(|e| panic!("{e} in {svg}"));
    xml.descendants()
        .filter(|node| node.has_tag_name(("http://www.w3.org/2000/svg", "path")))
        .map(|path| {
            path.attributes()
                .map(|a| (a.name().to_string(), a.value().to_string()))
                .collect()
        })
        .collect()
}

fn assert_attributes(path: &HashMap<String, String>, expected: &[(&str, &str)]) {
    for (name, value) in expected {
        assert_eq!(
            path.get(*name).map(String::as_str),
            Some(*value),
            "{name} of {path:?}"
        );
    }
}

const FLIP: (&str, &str) = ("transform", "matrix(1,0,0,-1,0,100)");

#[test]
fn stroked_and_fill_and_stroked_rectangles_are_well_formed_xml() {
    let paths = painted_paths("1 0 0 RG 0 0 1 rg 20 w 10 10 50 50 re S 20 20 30 30 re B");

    assert_eq!(paths.len(), 2);
    let stroke = [("stroke", "rgb(255,0,0)"), ("stroke-width", "20"), FLIP];
    assert_attributes(&paths[0], &stroke);
    assert_attributes(&paths[0], &[("fill", "none")]);
    assert_attributes(&paths[1], &stroke);
    assert_attributes(&paths[1], &[("fill", "rgb(0,0,255)")]);
}

#[test]
fn a_dash_array_cap_and_join_keep_stroked_paths_well_formed_xml() {
    let paths = painted_paths("[3 2] 1 d 1 J 2 j 10 10 50 50 re S 20 20 30 30 re B");

    assert_eq!(paths.len(), 2);
    for path in &paths {
        assert_attributes(
            path,
            &[
                ("stroke-dasharray", "3,2"),
                ("stroke-dashoffset", "1"),
                ("stroke-linecap", "round"),
                ("stroke-linejoin", "bevel"),
                FLIP,
            ],
        );
    }
}

#[test]
fn a_matrix_is_written_to_nine_digits_without_an_exponent_or_noise() {
    for (cm, matrix) in [
        ("2 0 0 2 10 0 cm", "2,0,0,-2,10,100"),
        ("0.5 0 0 0.25 0 0 cm", "0.5,0,0,-0.25,0,100"),
        ("0.1 0 0 0.1 0 0 cm 3 0 0 3 0 0 cm", "0.3,0,0,-0.3,0,100"),
        (
            "0.6 0.8 -0.8 0.6 0 0 cm 1.8 -2.4 2.4 1.8 0 0 cm",
            "3,0,0,-3,0,100",
        ),
        (
            "0.0283465 0 0 0.0283465 0 0 cm",
            "0.0283465,0,0,-0.0283465,0,100",
        ),
        (
            "0.000123456789123 0 0 1000 0 0 cm",
            "0.000123456789,0,0,-1000,0,100",
        ),
        (
            "0.00000000012 0 0 12345678 0 0 cm",
            "0.00000000012,0,0,-12345678,0,100",
        ),
        ("123456.7891 0 0 1 0 0 cm", "123456.7891,0,0,-1,0,100"),
        ("0 0 0 0 0 0 cm", "0,0,0,0,0,100"),
    ] {
        let paths = painted_paths(&format!("{cm} 0 0 1 1 re f"));
        assert_attributes(&paths[0], &[("transform", &format!("matrix({matrix})"))]);
    }
}

#[test]
fn an_images_matrix_is_written_to_nine_digits() {
    let image = Stream(
        "/Type /XObject /Subtype /Image /Width 3 /Height 1 /ColorSpace /DeviceGray \
         /BitsPerComponent 1 /Filter /ASCIIHexDecode",
        "00>",
    );
    let doc = page(
        "<< /XObject << /Im 5 0 R >> >>",
        "100 0 0 100 0 0 cm /Im Do",
        vec![image],
    );
    let svg = render_page_to_svg(&doc, 0).unwrap();
    let xml = roxmltree::Document::parse(&svg).unwrap();
    let image = xml
        .descendants()
        .find(|node| node.tag_name().name() == "image")
        .unwrap();
    assert_eq!(
        image.attribute("transform"),
        Some("matrix(33.3333333,0,0,100,0,0)")
    );
}
