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

use bytes::contains;
use file::{assert_not_in_file, stream};
use justpdf_core::PdfDocument;
use justpdf_core::annot::redact::apply_redactions;
use justpdf_core::page::collect_pages;
use justpdf_core::text::extract_page_text_string;
use justpdf_core::writer::DocumentModifier;
use page::page_content;
use redact::{document, with_redactions_applied};

const AREA: &str = "/Rect [100 100 140 120]";

const RESOURCES: &str = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Courier >> >> \
     /ExtGState << /Wide << /LW 30 >> /WideByRef << /LW 7 0 R >> /Square << /LC 2 >> \
     /Bevel << /LJ 2 >> /Blunt << /ML 1 >> \
     /Masked << /SMask << /S /Luminosity /G 8 0 R >> >> /Unmasked << /SMask /None >> >> \
     /Shading << /Sh1 << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 200 0] \
     /Function << /FunctionType 2 /Domain [0 1] /N 1 >> >> >>";

fn source(content: &str, annotation: &str) -> Vec<u8> {
    document(
        "",
        "",
        20,
        &[format!(
            "/Contents 4 0 R /Annots [6 0 R] /Resources << {RESOURCES} >>"
        )],
        &[
            (4, stream("", content)),
            (
                6,
                format!("<< /Type /Annot /Subtype /Redact {annotation} >>"),
            ),
            (7, "30".into()),
            (
                8,
                stream("/Type /XObject /Subtype /Form /BBox [0 0 200 200]", ""),
            ),
            (9, "[100 100 140 100 140 120 100 120]".into()),
        ],
    )
}

fn redacted(content: &str, annotation: &str) -> Vec<u8> {
    let (_, modifier) = with_redactions_applied(&source(content, annotation));
    modifier.build().unwrap()
}

fn content_after(content: &str, annotation: &str) -> Vec<u8> {
    let output = PdfDocument::from_bytes(redacted(content, annotation)).unwrap();
    page_content(&output, 0)
}

fn assert_kept(content: &str, annotation: &str) {
    let after = content_after(content, annotation);
    assert!(
        contains(&after, content.as_bytes()),
        "{content:?} became {:?}",
        String::from_utf8_lossy(&after)
    );
}

fn assert_leaves(content: &str, annotation: &str, left: &str) {
    let after = content_after(content, annotation);
    let (kept, _) = after.split_at(after.len().min(left.len()));
    assert_eq!(
        String::from_utf8_lossy(kept),
        left,
        "{content:?} became {:?}",
        String::from_utf8_lossy(&after)
    );
    let cover = String::from_utf8_lossy(&after[left.len()..]).into_owned();
    assert!(cover.starts_with("q\n0"), "after the content: {cover:?}");
}

#[test]
fn a_stroked_line_that_crosses_the_area_goes_and_one_outside_stays() {
    assert_leaves(
        "10 10 m\n30 90 l\n60 20 l\nS\n90 110 m\n120 115 l\n150 110 l\nS\n",
        AREA,
        "10 10 m\n30 90 l\n60 20 l\nS\n",
    );
}

#[test]
fn every_painting_operator_loses_a_path_in_the_area() {
    for operator in ["S", "s", "f", "F", "f*", "B", "B*", "b", "b*"] {
        let path = |x: i32| format!("{x} 105 m\n{} 105 l\n{} 115 l\n{operator}\n", x + 9, x + 9);
        let outside = path(20);
        assert_leaves(&format!("{outside}{}", path(110)), AREA, &outside);
    }
}

#[test]
fn a_filled_rectangle_stays_only_where_it_covers_the_whole_area() {
    for content in ["0 0 200 200 re\nf\n", "100 100 40 20 re\nf*\n"] {
        assert_kept(content, AREA);
    }
    for content in [
        "50 100 70 20 re\nf\n",
        "0 0 200 200 re\nB\n",
        "0 0 200 200 re\nS\n",
        "0 0 200 200 re\n0 0 200 200 re\nf\n",
        "0 0 m\n200 0 l\n200 200 l\n0 200 l\nf\n",
    ] {
        assert_leaves(content, AREA, "");
    }
}

#[test]
fn a_turned_rectangle_whose_edge_crosses_the_area_goes() {
    let state = "q\n0.7 0.7 -0.7 0.7 120 82 cm\n";
    assert_leaves(
        &format!("{state}0 0 40 40 re\nf\nQ\n"),
        AREA,
        &format!("{state}Q\n"),
    );
    assert_kept(&format!("{state}-20 -20 80 80 re\nf\nQ\n"), AREA);
}

#[test]
fn a_rectangle_that_covers_one_area_and_ends_inside_another_goes() {
    let areas = "/Rect [0 0 1 1] /QuadPoints [100 100 140 100 140 120 100 120 \
                 20 20 60 20 60 40 20 40]";
    assert_leaves(
        "90 90 60 60 re\nf\n30 30 5 5 re\nf\n",
        areas,
        "90 90 60 60 re\nf\n",
    );
    assert_leaves("50 10 100 120 re\nf\n", areas, "");
}

#[test]
fn a_covering_rectangle_that_shows_more_than_a_colour_goes() {
    for (state, left) in [
        ("/Pattern cs\n/P1 scn\n", "/Pattern cs\n/P1 scn\n"),
        ("/Masked gs\n", "q\n/Masked gs\n"),
        (
            "90 90 m\n150 90 l\n120 150 l\nW\nn\n",
            "q\n90 90 m\n150 90 l\n120 150 l\nW\nn\n",
        ),
    ] {
        let after = content_after(&format!("{state}0 0 200 200 re\nf\n"), AREA);
        assert!(after.starts_with(left.as_bytes()), "{state:?}");
        assert!(!contains(&after, b"0 0 200 200 re"), "{state:?}");
    }
}

#[test]
fn a_covering_rectangle_stays_under_a_state_that_shows_only_its_colour() {
    for state in [
        "/Pattern cs\n/P1 scn\n1 0 0 rg\n",
        "/Masked gs\n/Unmasked gs\n",
        "90 90 60 60 re\nW\nn\n",
        "120 90 50 50 re\nW\nn\n",
        "10 10 20 20 re\nW\nn\n",
        "10 10 m\n30 10 l\n20 30 l\nW\nn\n",
    ] {
        assert_kept(&format!("{state}0 0 200 200 re\nf\n"), AREA);
    }
}

#[test]
fn a_stroke_whose_width_reaches_into_the_area_goes() {
    let line = "20 90 m\n180 90 l\nS\n";
    assert_kept(&format!("20 w\n{line}"), AREA);
    assert_leaves(&format!("21 w\n{line}"), AREA, "21 w\n");
    let scaled = "2 w\nq\n11 0 0 12 0 0 cm\n1 8 m\n9 8 l\nS\nQ\n";
    assert_leaves(scaled, AREA, "2 w\nq\n11 0 0 12 0 0 cm\nQ\n");
    assert_kept(&scaled.replace("11 0 0 12", "13 0 0 11"), AREA);
}

#[test]
fn the_line_width_of_an_ext_gstate_counts_until_it_is_restored() {
    let line = "20 90 m\n180 90 l\nS\n";
    for name in ["Wide", "WideByRef"] {
        let restored = format!("q\n/{name} gs\nQ\n{line}");
        assert_kept(&restored, AREA);
        let in_effect = format!("q\n/{name} gs\n{line}Q\n");
        assert_leaves(&in_effect, AREA, &format!("q\n/{name} gs\nQ\n"));
    }
}

#[test]
fn a_line_of_no_width_inside_the_area_or_on_its_edge_goes() {
    for y in [110, 100] {
        assert_leaves(&format!("0 w\n20 {y} m\n180 {y} l\nS\n"), AREA, "0 w\n");
    }
    assert_kept("0 w\n20 99 m\n180 99 l\nS\n", AREA);
}

#[test]
fn a_miter_that_reaches_into_the_area_counts_unless_it_is_cut() {
    let peak = "118 70 m\n120 90 l\n122 70 l\nS\n";
    let after_width = |state: &str| format!("4 w\n{state}{peak}");
    assert_kept(&after_width("11 M\n1 j\n"), AREA);
    assert_kept(&after_width("11 M\n2 j\n"), AREA);
    assert_kept(&after_width("10 M\n"), AREA);
    assert_leaves(&after_width("11 M\n"), AREA, "4 w\n11 M\n");
    for name in ["Bevel", "Blunt"] {
        assert_kept(&format!("q\n4 w\n11 M\n/{name} gs\n{peak}Q\n"), AREA);
    }
}

#[test]
fn a_subpath_closed_at_one_point_is_as_wide_as_its_line() {
    for path in [
        "20 20 30 30 re\nh\nS\n",
        "20 20 30 30 re\nh\nB\n",
        "20 20 m\n50 20 l\n50 50 l\nh\nh\nS\n",
        "20 20 m\nh\n30 30 m\n40 40 l\nS\n",
        "20 20 m\n20 20 l\ns\n",
        "20 20 0 0 re\nS\n",
    ] {
        assert_kept(path, AREA);
    }
    let dot = "120 90 m\nh\nS\n";
    assert_kept(&format!("20 w\n{dot}"), AREA);
    assert_leaves(&format!("21 w\n{dot}"), AREA, "21 w\n");
}

#[test]
fn a_line_style_that_cannot_be_read_counts_as_the_widest() {
    let line = "20 20 m\n30 20 l\nS\n";
    for width in ["1 30 w\n", "/X w\n", "w\n"] {
        assert_leaves(&format!("{width}{line}"), AREA, width);
        assert_kept(&format!("{width}2 w\n{line}"), AREA);
        assert_kept(&format!("q\n{width}Q\n{line}"), AREA);
    }
    let diagonal = "70 70 m\n93 93 l\nS\n";
    assert_leaves(&format!("12 w\n0 2 J\n{diagonal}"), AREA, "12 w\n0 2 J\n");
    let peak = "118 70 m\n120 90 l\n122 70 l\nS\n";
    for style in ["4 w\n11 M\n1 0 j\n", "4 w\n1 11 M\n"] {
        assert_leaves(&format!("{style}{peak}"), AREA, style);
    }
}

#[test]
fn only_a_corner_of_the_path_has_a_miter() {
    let state = "4 w\n11 M\n";
    for path in [
        "118 70 m\n120 90 120 90 122 70 c\nS\n",
        "10 10 m\n20 20 l\n30 30 l\nS\n",
        "20 20 m\n30 20 l\n30 30 l\n20 20 l\nh\nS\n",
    ] {
        assert_kept(&format!("{state}{path}"), AREA);
    }
}

#[test]
fn the_join_where_a_closed_path_starts_has_a_miter_too() {
    let sides = "11 M\n4 w\n120 90 m\n122 70 l\n118 70 l\n";
    assert_kept(&format!("{sides}120 90 l\nS\n"), AREA);
    for end in ["h\nS\n", "s\n", "120 90 l\nh\nS\n"] {
        assert_leaves(&format!("{sides}{end}"), AREA, "11 M\n4 w\n");
    }
}

#[test]
fn a_square_cap_that_reaches_into_the_area_counts() {
    let line = "70 70 m\n93 93 l\nS\n";
    assert_kept(&format!("12 w\n{line}"), AREA);
    assert_leaves(&format!("12 w\n2 J\n{line}"), AREA, "12 w\n2 J\n");
    let by_gs = format!("q\n12 w\n/Square gs\n{line}Q\n");
    assert_leaves(&by_gs, AREA, "q\n12 w\n/Square gs\nQ\n");
}

#[test]
fn a_curve_is_judged_by_its_control_points() {
    for curve in [
        "20 20 m\n120 110 30 30 40 20 c\nf\n",
        "20 20 m\n120 110 40 20 v\nf\n",
        "20 20 m\n120 110 40 20 y\nf\n",
    ] {
        assert_leaves(curve, AREA, "");
        assert_kept(&curve.replace("120 110", "20 90"), AREA);
    }
}

#[test]
fn a_painted_path_that_also_clips_keeps_the_clip() {
    assert_leaves(
        "q\n90 90 30 60 re\nW\nf\n150 150 9 9 re\nf\nQ\n",
        AREA,
        "q\n90 90 30 60 re\nW\nn\n150 150 9 9 re\nf\nQ\n",
    );
    assert_leaves(
        "q\n90 90 m\n120 90 l\n120 150 l\nW*\nb*\nQ\n",
        AREA,
        "q\n90 90 m\n120 90 l\n120 150 l\nW*\nn\nQ\n",
    );
}

#[test]
fn a_path_that_only_clips_stays() {
    assert_kept("q\n90 90 30 60 re\nW\nn\nQ\n", AREA);
    assert_kept("110 105 9 9 re\nn\n", AREA);
}

#[test]
fn a_shading_goes_where_its_clip_meets_the_area() {
    assert_leaves(
        "q\n90 90 30 60 re\nW\nn\n/Sh1 sh\nQ\n",
        AREA,
        "q\n90 90 30 60 re\nW\nn\nQ\n",
    );
    assert_leaves("/Sh1 sh\n", AREA, "");
    for kept in [
        "q\n10 10 30 30 re\nW\nn\n/Sh1 sh\nQ\n",
        "q\n0 0 80 200 re\nW\nn\n0 0 200 200 re\nW\nn\n/Sh1 sh\nQ\n",
        "q\n150 0 50 200 re\nW\nn\n0 0 200 200 re\nW\nn\n/Sh1 sh\nQ\n",
        "q\n0 0 200 80 re\nW\nn\n0 0 200 200 re\nW\nn\n/Sh1 sh\nQ\n",
        "q\n0 150 200 50 re\nW\nn\n0 0 200 200 re\nW\nn\n/Sh1 sh\nQ\n",
        "q\n0 0 110 200 re\nW\nn\n130 0 70 200 re\nW\nn\n/Sh1 sh\nQ\n",
    ] {
        assert_kept(kept, AREA);
    }
}

#[test]
fn a_shading_after_the_clip_is_restored_paints_the_page() {
    assert_leaves(
        "q\n10 10 30 30 re\nW\nn\nQ\n/Sh1 sh\n",
        AREA,
        "q\n10 10 30 30 re\nW\nn\nQ\n",
    );
}

#[test]
fn a_shading_through_text_is_judged_by_the_clip_before_the_text() {
    let text = "BT\n7 Tr\n/F1 10 Tf\n20 20 Td\n( ) Tj\nET\n";
    assert_leaves(
        &format!("q\n{text}/Sh1 sh\nQ\n"),
        AREA,
        &format!("q\n{text}Q\n"),
    );
}

#[test]
fn a_path_whose_place_cannot_be_told_goes() {
    for path in [
        "20 20 m\n/Name 30 l\nS\n",
        "20 20 m\n30 l\nS\n",
        "9 20 20 m\n30 30 l\nS\n",
        "30 30 l\nS\n",
    ] {
        assert_leaves(path, AREA, "");
    }
    assert_leaves(
        "q\n20 20 m\n1 0 0 1 50 50 cm\n30 30 l\nS\nQ\n",
        AREA,
        "q\n1 0 0 1 50 50 cm\nQ\n",
    );
}

#[test]
fn a_move_that_starts_no_line_paints_nothing() {
    assert_kept("110 110 m\n20 20 m\n30 30 l\nS\n", AREA);
    assert_kept("20 20 m\n30 30 l\n110 110 m\nS\n", AREA);
}

#[test]
fn a_line_after_a_close_starts_at_the_first_point() {
    assert_leaves(
        "11 M\n4 w\n120 90 m\n122 70 l\n118 70 l\nh\n120 20 l\nS\n",
        AREA,
        "11 M\n4 w\n",
    );
}

#[test]
fn text_that_clips_or_is_left_open_ends_before_the_cover() {
    let text = "BT\n7 Tr\n/F1 10 Tf\n20 20 Td\n(a) Tj\n";
    assert_leaves(&format!("{text}ET\n"), AREA, &format!("q\n{text}ET\nQ\n"));
    assert_leaves(text, AREA, &format!("q\n{text}ET\nQ\n"));
}

#[test]
fn a_miter_at_the_limit_the_standard_gives_for_a_right_angle_counts() {
    let corner = "100 70 m\n120 90 l\n140 70 l\nS\n";
    assert_leaves(&format!("16 w\n1.414 M\n{corner}"), AREA, "16 w\n1.414 M\n");
    assert_kept(&format!("16 w\n1.4 M\n{corner}"), AREA);
}

#[test]
fn a_covering_rectangle_under_a_turned_rectangular_clip_goes() {
    let clip = "q\n0.7 0.7 -0.7 0.7 120 82 cm\n0 0 40 40 re\nW\nn\n";
    assert_leaves(
        &format!("{clip}-100 -100 300 300 re\nf\nQ\n"),
        AREA,
        &format!("{clip}Q\n"),
    );
}

#[test]
fn a_drawn_image_is_judged_by_the_quadrilaterals() {
    let image = |x: i32, y: i32| format!("q\n9 0 0 9 {x} {y} cm\n/Im1 Do\nQ\n");
    let two = "/Rect [100 100 140 160] /QuadPoints [100 100 140 100 140 120 100 120 \
               100 140 140 140 140 160 100 160]";
    let between = image(110, 125);
    assert_leaves(
        &format!("{between}{}", image(110, 145)),
        two,
        &format!("{between}q\n9 0 0 9 110 145 cm\nQ\n"),
    );
}

fn left_in(output: &[u8]) -> String {
    let doc = PdfDocument::from_bytes(output.to_vec()).unwrap();
    let page = collect_pages(&doc).unwrap().remove(0);
    extract_page_text_string(&doc, &page).unwrap()
}

const LINES: &str =
    "BT\n/F1 10 Tf\n20 150 Td\n(first) Tj\n0 -20 Td\n(second) Tj\n0 -20 Td\n(third) Tj\nET\n";

#[test]
fn quad_points_over_two_lines_leave_the_line_between_them() {
    let output = redacted(
        LINES,
        "/Rect [15 105 60 160] /QuadPoints [15 147 60 147 60 159 15 159 \
         15 107 60 107 60 119 15 119]",
    );
    assert_not_in_file(&output, b"first");
    assert_not_in_file(&output, b"third");
    assert_eq!(left_in(&output).trim(), "second");
}

#[test]
fn quad_points_mark_the_same_area_in_every_corner_order() {
    for order in [
        [0, 1, 2, 3],
        [3, 2, 0, 1],
        [0, 1, 3, 2],
        [2, 1, 0, 3],
        [1, 3, 0, 2],
    ] {
        let corners = ["15 127", "60 127", "60 139", "15 139"];
        let points = order.map(|i: usize| corners[i]).join(" ");
        let output = redacted(LINES, &format!("/Rect [0 0 9 9] /QuadPoints [{points}]"));
        let left = left_in(&output);
        assert!(!left.contains("second"), "{order:?}: {left}");
        assert!(
            left.contains("first") && left.contains("third"),
            "{order:?}: {left}"
        );
    }
}

#[test]
fn a_slanted_quadrilateral_spares_what_lies_beside_it_in_its_bounding_box() {
    let slanted = "/Rect [100 100 160 160] /QuadPoints [100 100 110 100 160 160 150 160]";
    assert_leaves(
        "145 105 9 9 re\nf\n105 145 9 9 re\nf\n126 126 9 9 re\nf\n",
        slanted,
        "145 105 9 9 re\nf\n105 145 9 9 re\nf\n",
    );
}

#[test]
fn malformed_quad_points_erase_the_rect_and_the_usable_quadrilaterals() {
    let first = "15 147 60 147 60 159 15 159";
    for (points, erased) in [
        (format!("[{first} 15 107]"), true),
        (format!("[{first} 15 107 60 107 60 /Name 15 119]"), true),
        (format!("[{first} 15 107 60 107 60 107 15 107]"), true),
        ("[10.1 10.3 20.2 20.6 30.3 30.9 40.4 41.2]".into(), false),
        ("[1 2 3]".into(), false),
        ("[]".into(), false),
        ("/Name".into(), false),
    ] {
        let annotation = format!("/Rect [15 105 60 119] /QuadPoints {points}");
        let left = left_in(&redacted(LINES, &annotation));
        assert!(!left.contains("third"), "{points}: {left}");
        assert!(left.contains("second"), "{points}: {left}");
        assert_eq!(left.contains("first"), !erased, "{points}: {left}");
    }
}

#[test]
fn quad_points_given_by_reference_are_read() {
    let content = "20 20 9 9 re\nf\n110 105 9 9 re\nf\n";
    assert_leaves(
        content,
        "/Rect [0 0 50 50] /QuadPoints 9 0 R",
        "20 20 9 9 re\nf\n",
    );
    let number_by_ref = "/Rect [0 0 50 50] /QuadPoints [100 100 140 100 140 120 100 7 0 R]";
    assert_leaves(content, number_by_ref, "20 20 9 9 re\nf\n");
}

#[test]
fn a_quad_points_object_the_xref_does_not_define_is_absent() {
    let content = "20 20 9 9 re\nf\n110 105 9 9 re\nf\n";
    assert_leaves(
        content,
        "/Rect [0 0 50 50] /QuadPoints 99 0 R",
        "110 105 9 9 re\nf\n",
    );
}

#[test]
fn an_annotation_without_a_rect_is_an_error_with_quad_points_too() {
    let bytes = source("", "/QuadPoints 9 0 R");
    let doc = PdfDocument::from_bytes(bytes).unwrap();
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    assert!(apply_redactions(&mut modifier, &doc, 0).is_err());
}
