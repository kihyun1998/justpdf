//! Where the clips of the SVG output fall: each drawn element's clip, worked
//! out from the parsed document as SVG 1.1 §14.3.5 places it (#418).

mod common;

use common::{Obj, Plain, Stream, page, page_with_forms};
use justpdf_core::PdfDocument;
use justpdf_render::render_page_to_svg;
use roxmltree::{Document, Node};

const SVG: &str = "http://www.w3.org/2000/svg";

type Rect = [f64; 4];
type Matrix = [f64; 6];

const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

fn numbers(s: &str) -> Vec<f64> {
    s.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
        .filter(|s| !s.is_empty())
        .map(|s| s.parse().unwrap())
        .collect()
}

fn apply([a, b, c, d, e, f]: Matrix, [x, y]: [f64; 2]) -> [f64; 2] {
    [a * x + c * y + e, b * x + d * y + f]
}

fn compose(outer: Matrix, inner: Matrix) -> Matrix {
    let [a, b, c, d, e, f] = inner;
    let [e, f] = apply(outer, [e, f]);
    [
        outer[0] * a + outer[2] * b,
        outer[1] * a + outer[3] * b,
        outer[0] * c + outer[2] * d,
        outer[1] * c + outer[3] * d,
        e,
        f,
    ]
}

fn user_space(node: Node) -> Matrix {
    node.ancestors()
        .filter_map(|n| n.attribute("transform"))
        .map(|t| numbers(t).try_into().unwrap())
        .fold(IDENTITY, |inner, outer| compose(outer, inner))
}

fn intersect(a: Rect, b: Rect) -> Rect {
    [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ]
}

fn clip_path<'a>(node: Node<'a, 'a>) -> Option<Node<'a, 'a>> {
    let id = node
        .attribute("clip-path")?
        .strip_prefix("url(#")
        .and_then(|v| v.strip_suffix(')'))
        .unwrap();
    let found = node
        .document()
        .descendants()
        .find(|n| n.has_tag_name((SVG, "clipPath")) && n.attribute("id") == Some(id));
    Some(found.unwrap_or_else(|| panic!("no clipPath {id}")))
}

fn clip_path_corners(node: Node, space: Matrix) -> Vec<[f64; 2]> {
    let path = node.first_element_child().unwrap();
    let to_root = path
        .attribute("transform")
        .map_or(space, |t| compose(space, numbers(t).try_into().unwrap()));
    numbers(path.attribute("d").unwrap())
        .chunks(2)
        .map(|p| apply(to_root, [p[0], p[1]]))
        .collect()
}

fn clip_path_box(node: Node, space: Matrix) -> Rect {
    let own = clip_path_corners(node, space).into_iter().fold(
        [f64::MAX, f64::MAX, f64::MIN, f64::MIN],
        |r: Rect, [x, y]| [r[0].min(x), r[1].min(y), r[2].max(x), r[3].max(y)],
    );
    match clip_path(node) {
        Some(outer) => intersect(own, clip_path_box(outer, space)),
        None => own,
    }
}

fn drawn<'a>(svg: &'a Document<'a>) -> Vec<Node<'a, 'a>> {
    svg.descendants()
        .filter(|n| matches!(n.tag_name().name(), "path" | "text" | "image"))
        .filter(|n| !n.ancestors().any(|a| a.has_tag_name((SVG, "defs"))))
        .collect()
}

fn clips_of(resources: &str, content: &str, rest: Vec<Obj>) -> Vec<(String, Option<Rect>)> {
    clips_in(&page(resources, content, rest))
}

fn clips_in(doc: &PdfDocument) -> Vec<(String, Option<Rect>)> {
    let svg = render_page_to_svg(doc, 0).unwrap();
    let svg = Document::parse(&svg).unwrap();
    drawn(&svg)
        .into_iter()
        .map(|node| {
            let clip = node
                .ancestors()
                .filter_map(|n| Some(clip_path_box(clip_path(n)?, user_space(n))))
                .reduce(intersect)
                .map(|[x0, y0, x1, y1]| [x0, 100.0 - y1, x1, 100.0 - y0]);
            (node.tag_name().name().to_string(), clip)
        })
        .collect()
}

fn path_clips(content: &str) -> Vec<Option<Rect>> {
    form_clips(content, &[])
}

fn boxes(clips: Vec<(String, Option<Rect>)>) -> Vec<Option<Rect>> {
    clips.into_iter().map(|(_, clip)| clip).collect()
}

#[test]
fn a_clip_applies_after_the_operator_that_paints_its_path() {
    for op in ["S", "s", "B", "B*", "b", "b*", "f", "F", "f*"] {
        assert_eq!(
            path_clips(&format!("20 20 60 60 re W {op} 0 0 100 100 re f")),
            [None, Some([20.0, 20.0, 80.0, 80.0])],
            "{op}"
        );
    }
}

const RESOURCES: &str = "<< /Font << /F1 5 0 R >> /XObject << /Im 6 0 R /Fm 7 0 R >> \
                         /ExtGState << /Multiply << /BM /Multiply >> >> >>";

fn objects(form: &str) -> Vec<Obj<'_>> {
    vec![
        Plain(
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica \
             /FirstChar 200 /LastChar 200 /Widths [600] >>",
        ),
        Stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB \
             /BitsPerComponent 8 /Filter /ASCIIHexDecode",
            "FF0000>",
        ),
        Stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Matrix [2 0 0 2 5 5]",
            form,
        ),
    ]
}

fn form_clips(content: &str, forms: &[(&str, &str)]) -> Vec<Option<Rect>> {
    boxes(clips_in(&page_with_forms(content, forms)))
}

const FILL_PAGE: &str = "0 0 100 100 re f";

#[test]
fn every_kind_of_element_is_clipped_in_page_space() {
    let clips = clips_of(
        RESOURCES,
        "0 0 100 30 re W n 0.5 0 0 0.5 20 10 cm \
         10 10 50 50 re f 10 10 50 50 re S 10 10 50 50 re B \
         BT /F1 20 Tf 10 20 Td (A) Tj <C8> Tj ET \
         q 40 0 0 40 0 0 cm /Im Do Q /Fm Do",
        objects("0 0 10 10 re f"),
    );

    let drawn: Vec<&str> = clips.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        drawn,
        ["path", "path", "path", "text", "path", "image", "path"]
    );
    let (form, page) = clips.split_last().unwrap();
    for (name, clip) in page {
        assert_eq!(*clip, Some([0.0, 0.0, 100.0, 30.0]), "{name} in {clips:?}");
    }
    assert_eq!(form.1, Some([22.5, 12.5, 100.0, 30.0]), "the form's box");
}

#[test]
fn a_clip_is_placed_by_the_ctm_its_path_was_painted_with() {
    assert_eq!(
        path_clips("q 2 0 0 2 10 0 cm 0 0 20 10 re W n 0 0 50 50 re f Q"),
        [Some([10.0, 0.0, 50.0, 20.0])]
    );
}

#[test]
fn a_clip_narrows_the_ones_in_force_until_its_q_ends() {
    assert_eq!(
        path_clips(
            "0 0 60 100 re W n q 40 0 60 100 re W n q 0 0 100 50 re W n \
             0 0 100 100 re f Q 0 0 100 100 re f Q 0 0 100 100 re f \
             80 0 20 100 re W n 0 0 100 100 re f"
        ),
        [
            Some([40.0, 0.0, 60.0, 50.0]),
            Some([40.0, 0.0, 60.0, 100.0]),
            Some([0.0, 0.0, 60.0, 100.0]),
            Some([80.0, 0.0, 60.0, 100.0]),
        ],
        "the last two clips are disjoint: nothing is left"
    );
}

#[test]
fn a_forms_clip_narrows_the_pages_and_ends_with_the_form() {
    let clips = clips_of(
        RESOURCES,
        "0 0 100 30 re W n /Fm Do 0 0 100 100 re f",
        objects("0 0 10 40 re W n 0 0 50 50 re f"),
    );
    assert_eq!(
        clips,
        [
            ("path".to_string(), Some([5.0, 5.0, 25.0, 30.0])),
            ("path".to_string(), Some([0.0, 0.0, 100.0, 30.0])),
        ]
    );
}

#[test]
fn a_form_is_clipped_to_its_bbox() {
    assert_eq!(
        form_clips("/F0 Do", &[("/BBox [0 0 20 20]", FILL_PAGE)]),
        [Some([0.0, 0.0, 20.0, 20.0])]
    );
}

#[test]
fn a_forms_box_goes_through_its_matrix_and_the_ctm() {
    assert_eq!(
        form_clips(
            "2 0 0 2 10 0 cm /F0 Do",
            &[("/BBox [0 0 20 10] /Matrix [1 0 0 1 5 8]", FILL_PAGE)]
        ),
        [Some([20.0, 16.0, 60.0, 36.0])]
    );
}

#[test]
fn a_nested_form_is_clipped_to_both_boxes() {
    assert_eq!(
        form_clips(
            "/F0 Do",
            &[
                ("/BBox [0 0 60 60]", "/F1 Do 0 0 100 100 re f"),
                ("/BBox [40 40 100 100]", FILL_PAGE),
            ]
        ),
        [Some([40.0, 40.0, 60.0, 60.0]), Some([0.0, 0.0, 60.0, 60.0])]
    );
}

#[test]
fn a_forms_box_narrows_the_clip_in_force_and_ends_with_the_form() {
    assert_eq!(
        form_clips(
            "/F0 Do 0 0 100 100 re f 0 0 50 100 re W n /F0 Do 0 0 100 100 re f",
            &[("/BBox [30 30 80 80]", FILL_PAGE)]
        ),
        [
            Some([30.0, 30.0, 80.0, 80.0]),
            None,
            Some([30.0, 30.0, 50.0, 80.0]),
            Some([0.0, 0.0, 50.0, 100.0]),
        ]
    );
}

fn assert_covers_the_page(clips: &[Option<Rect>], scale: f64) {
    let [Some(clip)] = clips else {
        panic!("{clips:?} at {scale}")
    };
    for (edge, expected) in clip.iter().zip([0.0, 0.0, 100.0, 100.0]) {
        assert!((edge - expected).abs() < 0.001, "{clip:?} at {scale}");
    }
}

#[test]
fn a_clip_drawn_at_a_small_scale_stays_in_place() {
    for (scale, side) in [
        (0.0283465, 3527.7724),
        (0.00124, 80645.1613),
        (0.00014, 714285.7143),
        (0.00004, 2500000.0),
    ] {
        let clip = format!("{scale} 0 0 {scale} 0 0 cm 0 0 {side} {side} re W n {FILL_PAGE}");
        assert_covers_the_page(&path_clips(&clip), scale);
    }
}

#[test]
fn a_forms_box_stays_in_place_at_any_scale() {
    for (scale, side) in [
        (0.0283465, 3527.7724),
        (0.00004, 2500000.0),
        (30000.0, 0.0033333333),
        (2500000.0, 0.00004),
    ] {
        let clips = form_clips(
            &format!("{scale} 0 0 {scale} 0 0 cm /F0 Do"),
            &[(&format!("/BBox [0 0 {side} {side}]"), FILL_PAGE)],
        );
        assert_covers_the_page(&clips, scale);
    }
}

#[test]
fn a_rotated_and_skewed_forms_box_keeps_its_corners() {
    let doc = page_with_forms(
        "1 0 0.5 1 0 0 cm /F0 Do",
        &[(
            "/BBox [0 0 40 20] /Matrix [0.8 0.6 -0.6 0.8 40 20]",
            FILL_PAGE,
        )],
    );
    let svg = render_page_to_svg(&doc, 0).unwrap();
    let svg = Document::parse(&svg).unwrap();
    let clipped = svg
        .descendants()
        .find(|n| n.has_attribute("clip-path"))
        .unwrap();
    let corners = clip_path_corners(clip_path(clipped).unwrap(), user_space(clipped));
    let expected = [[50.0, 20.0], [94.0, 44.0], [90.0, 60.0], [46.0, 36.0]];
    assert_eq!(corners.len(), expected.len());
    for ([x, y], [ex, ey]) in corners.into_iter().zip(expected) {
        assert!((x - ex).abs() < 0.001, "{x} is not {ex}");
        assert!((100.0 - y - ey).abs() < 0.001, "{} is not {ey}", 100.0 - y);
    }
}

#[test]
fn a_form_without_a_readable_bbox_is_not_clipped() {
    for entry in ["", "/BBox [0 0 20]", "/BBox [0 0 20 /X]", "/BBox 20"] {
        assert_eq!(
            form_clips("/F0 Do", &[(entry, FILL_PAGE)]),
            [None],
            "{entry}"
        );
    }
}

#[test]
fn a_clip_waiting_for_its_operator_stays_in_its_content_stream() {
    let clips = |content: &str, form: &str| -> Vec<Option<Rect>> {
        boxes(clips_of(RESOURCES, content, objects(form)))
    };
    assert_eq!(
        clips(
            "0 0 100 30 re W /Fm Do f 0 0 100 100 re f",
            "0 0 10 10 re f 0 0 10 10 re f"
        ),
        [
            Some([5.0, 5.0, 205.0, 205.0]),
            Some([5.0, 5.0, 205.0, 205.0]),
            None,
            Some([0.0, 0.0, 100.0, 30.0])
        ],
        "the page's clip"
    );
    assert_eq!(
        clips("/Fm Do 0 0 100 30 re f 0 0 100 100 re f", "0 0 10 10 re W"),
        [None, None],
        "the form's clip"
    );
}

#[test]
fn an_even_odd_clip_is_written_with_its_rule() {
    for (op, rule) in [("W", None), ("W*", Some("evenodd"))] {
        let content = format!("0 0 90 90 re 30 30 30 30 re {op} n 0 0 100 100 re f");
        let svg = render_page_to_svg(&page("<< >>", &content, vec![]), 0).unwrap();
        let svg = Document::parse(&svg).unwrap();
        let clip = svg
            .descendants()
            .find(|n| n.has_tag_name((SVG, "clipPath")))
            .unwrap();
        let path = clip.first_element_child().unwrap();
        assert_eq!(path.attribute("clip-rule"), rule, "{op}");
    }
}

#[test]
fn a_clipped_element_blends_with_the_page_and_not_inside_its_clip() {
    // An element with a `clip-path` is a stacking context: a blend mode on
    // anything inside it does not reach the page.
    let content = "0 0 100 30 re W n /Multiply gs 0 0 100 100 re f \
                   BT /F1 20 Tf 10 20 Td (A) Tj <C8> Tj ET /Im Do";
    let svg = render_page_to_svg(&page(RESOURCES, content, objects("")), 0).unwrap();
    let svg = Document::parse(&svg).unwrap();
    let drawn = drawn(&svg);
    assert_eq!(drawn.len(), 4);
    for node in drawn {
        let outermost = node
            .ancestors()
            .filter(|n| n.has_attribute("clip-path") || n.has_attribute("style"))
            .last()
            .unwrap();
        assert!(outermost.has_attribute("clip-path"), "{outermost:?}");
        assert_eq!(
            outermost.attribute("style"),
            Some("mix-blend-mode:multiply"),
            "{node:?}"
        );
    }
}

#[test]
fn a_form_does_not_paint_the_path_the_page_has_begun() {
    let content = "0 0 100 30 re /Fm Do f";
    let svg = render_page_to_svg(&page(RESOURCES, content, objects("0 0 10 10 re f")), 0).unwrap();
    let svg = Document::parse(&svg).unwrap();
    let corners: Vec<Vec<f64>> = drawn(&svg)
        .iter()
        .map(|path| numbers(path.attribute("d").unwrap()))
        .collect();
    assert_eq!(
        corners,
        [
            [0.0, 0.0, 10.0, 0.0, 10.0, 10.0, 0.0, 10.0],
            [0.0, 0.0, 100.0, 0.0, 100.0, 30.0, 0.0, 30.0],
        ]
    );
}
