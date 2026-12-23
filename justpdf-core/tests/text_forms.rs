#[path = "common/pdf.rs"]
mod pdf;
#[path = "common/timeout.rs"]
mod timeout;

use justpdf_core::PdfDocument;
use justpdf_core::page::get_page;
use justpdf_core::text::{
    PageText, TextChar, TextExtractOptions, extract_page_text, extract_page_text_with_options,
};
use timeout::within_10s;

const HELVETICA: &str = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";

fn stream(entries: &str, body: &str) -> String {
    format!(
        "<< {entries} /Length {} >>\nstream\n{body}\nendstream",
        body.len()
    )
}

fn form(entries: &str, body: &str) -> String {
    stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 600 700] {entries}"),
        body,
    )
}

fn page_with_fm1_as_object_5(content: &str, objects: &[String]) -> PdfDocument {
    let catalog = "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [99 0 R] /D << /OFF [99 0 R] >> >> >>";
    let page = format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
         /Resources << {HELVETICA} /XObject << /Fm1 5 0 R >> >> /Contents 4 0 R >>"
    );
    let mut all = vec![
        (1, catalog.to_string()),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string()),
        (3, page),
        (4, stream("", content)),
        (99, "<< /Type /OCG /Name (L) >>".to_string()),
    ];
    all.extend((5..).zip(objects.iter().cloned()));
    PdfDocument::from_bytes(pdf::pdf(&all)).unwrap()
}

fn extract(content: &str, objects: &[String]) -> PageText {
    let doc = page_with_fm1_as_object_5(content, objects);
    extract_page_text(&doc, &get_page(&doc, 0).unwrap()).unwrap()
}

fn text_of(chars: &[TextChar]) -> String {
    chars.iter().map(|c| c.unicode.as_str()).collect()
}

fn origin(page: &PageText, unicode: &str) -> (f64, f64) {
    let c = page.chars.iter().find(|c| c.unicode == unicode).unwrap();
    (c.x, c.y)
}

#[test]
fn text_in_a_form_is_extracted_where_the_form_is_drawn() {
    let page = extract(
        "BT /F1 12 Tf 72 700 Td (OnPage) Tj ET q 1 0 0 1 72 600 cm /Fm1 Do Q",
        &[form(
            &format!("/Resources << {HELVETICA} >>"),
            "BT /F1 12 Tf 10 10 Td (InsideForm) Tj ET",
        )],
    );
    let lines: Vec<_> = page.lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(lines, ["OnPage", "InsideForm"]);
    assert_eq!(origin(&page, "I"), (82.0, 610.0));
}

#[test]
fn a_form_matrix_places_its_text_whether_or_not_it_is_given_by_reference() {
    for (matrix, objects) in [
        ("[2 0 0 2 100 200]", ["null", "null"]),
        ("6 0 R", ["[2 0 0 2 100 200]", "null"]),
        ("[2 0 0 2 6 0 R 7 0 R]", ["100", "200"]),
    ] {
        let page = extract(
            "/Fm1 Do",
            &[
                form(
                    &format!("/Matrix {matrix}"),
                    "BT /F1 12 Tf 10 10 Td (M) Tj ET",
                ),
                objects[0].to_string(),
                objects[1].to_string(),
            ],
        );
        assert_eq!(text_of(&page.chars), "M", "{matrix}");
        assert_eq!(origin(&page, "M"), (120.0, 220.0), "{matrix}");
        assert_eq!(page.chars[0].font_size, 24.0, "{matrix}");
    }
}

#[test]
fn a_font_only_the_form_names_decodes_its_text() {
    let page = extract(
        "/Fm1 Do",
        &[form(
            "/Resources << /Font << /Own << /Type /Font /Subtype /Type1 /BaseFont /Helvetica \
             /Encoding << /Differences [1 /A /eacute] >> >> >> >>",
            "BT /Own 12 Tf 10 10 Td <0102> Tj ET",
        )],
    );
    assert_eq!(text_of(&page.chars), "Aé");
}

#[test]
fn a_form_drawn_by_a_form_is_extracted_through_both_matrices() {
    let page = extract(
        "/Fm1 Do",
        &[
            form(
                "/Matrix [1 0 0 1 100 0] /Resources << /XObject << /Inner 6 0 R >> >>",
                "/Inner Do",
            ),
            form("/Matrix [1 0 0 1 0 50]", "BT /F1 12 Tf 10 10 Td (N) Tj ET"),
        ],
    );
    assert_eq!(text_of(&page.chars), "N");
    assert_eq!(origin(&page, "N"), (110.0, 60.0));
}

#[test]
fn a_form_that_draws_itself_gives_its_text_once() {
    let itself = form(
        "/Resources << /XObject << /Fm1 5 0 R >> >>",
        "BT /F1 12 Tf 10 10 Td (Self) Tj ET /Fm1 Do",
    );
    assert_eq!(text_of(&extract("/Fm1 Do", &[itself]).chars), "Self");

    let through_another = [
        form(
            "/Resources << /XObject << /Other 6 0 R >> >>",
            "BT /F1 12 Tf 10 10 Td (One) Tj ET /Other Do",
        ),
        form(
            "/Resources << /XObject << /Fm1 5 0 R >> >>",
            "BT /F1 12 Tf 10 30 Td (Two) Tj ET /Fm1 Do",
        ),
    ];
    let page = extract("/Fm1 Do", &through_another);
    assert_eq!(text_of(&page.chars), "OneTwo");
}

#[test]
fn a_form_drawn_twice_gives_its_text_at_both_places() {
    let page = extract(
        "/Fm1 Do q 1 0 0 1 0 100 cm /Fm1 Do Q",
        &[form("", "BT /F1 12 Tf 10 10 Td (T) Tj ET")],
    );
    let places: Vec<_> = page.chars.iter().map(|c| (c.x, c.y)).collect();
    assert_eq!(places, [(10.0, 10.0), (10.0, 110.0)]);
}

#[test]
fn a_form_hidden_by_its_oc_is_left_out_unless_asked_for() {
    let doc = page_with_fm1_as_object_5(
        "/Fm1 Do",
        &[form("/OC 99 0 R", "BT /F1 12 Tf 10 10 Td (Hidden) Tj ET")],
    );
    let page = get_page(&doc, 0).unwrap();
    assert_eq!(text_of(&extract_page_text(&doc, &page).unwrap().chars), "");
    let all = TextExtractOptions {
        include_hidden: true,
    };
    let with_hidden = extract_page_text_with_options(&doc, &page, &all).unwrap();
    assert_eq!(text_of(&with_hidden.chars), "Hidden");
}

#[test]
fn forms_that_fan_out_end_with_the_text_so_far() {
    let mut objects: Vec<String> = (1..10)
        .map(|i| {
            form(
                &format!("/Resources << /XObject << /Next {} 0 R >> >>", 5 + i),
                &"/Next Do ".repeat(10),
            )
        })
        .collect();
    let idle = "n ".repeat(100);
    objects.push(form("", &format!("BT /F1 12 Tf 10 10 Td (x) Tj ET {idle}")));
    let page = within_10s("the fan-out", move || {
        extract("/Fm1 Do BT /F1 12 Tf 10 100 Td (After) Tj ET", &objects)
    });
    let text = text_of(&page.chars);
    let repeats = text.strip_suffix("After").unwrap();
    assert!(repeats.len() > 1_000, "{}", repeats.len());
    assert!(repeats.bytes().all(|b| b == b'x'));
}
