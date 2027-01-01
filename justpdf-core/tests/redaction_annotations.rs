#[path = "common/bytes.rs"]
mod bytes;
#[path = "common/file.rs"]
mod file;
#[path = "common/pdf.rs"]
mod pdf;

use file::{assert_not_in_file, stream};
use justpdf_core::annot::redact::apply_redactions;
use justpdf_core::form::{parse_acroform, set_field_value};
use justpdf_core::object::{IndirectRef, PdfDict, PdfObject};
use justpdf_core::page::collect_pages;
use justpdf_core::writer::DocumentModifier;
use justpdf_core::{JustPdfError, PdfDocument};
use pdf::pdf;

const REDACT: (u32, &str) = (
    6,
    "<< /Type /Annot /Subtype /Redact /Rect [50 50 100 100] >>",
);
const INSIDE: &str = "/Rect [60 60 90 90]";
const OUTSIDE: &str = "/Rect [110 110 140 140]";

fn source(catalog: &str, pages: &[&str], objects: &[(u32, String)]) -> Vec<u8> {
    let kids: String = (0..pages.len())
        .map(|index| format!("{} 0 R ", 20 + index))
        .collect();
    let mut all = vec![
        (1, format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
        (
            2,
            format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", pages.len()),
        ),
        (REDACT.0, REDACT.1.to_string()),
    ];
    for (num, entries) in (20..).zip(pages) {
        let page = format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] {entries} >>");
        all.push((num, page));
    }
    all.extend_from_slice(objects);
    pdf(&all)
}

fn one_page(annots: &str, objects: &[(u32, String)]) -> Vec<u8> {
    source("", &[&format!("/Annots [6 0 R {annots}]")], objects)
}

fn annotation(num: u32, entries: &str) -> (u32, String) {
    (num, format!("<< /Type /Annot {entries} >>"))
}

fn redacted_pages(source: &[u8], pages: &[usize]) -> Vec<u8> {
    let doc = PdfDocument::from_bytes(source.to_vec()).unwrap();
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    for &page in pages {
        apply_redactions(&mut modifier, &doc, page).unwrap();
    }
    modifier.build().unwrap()
}

fn redacted(source: &[u8]) -> Vec<u8> {
    redacted_pages(source, &[0])
}

fn object(output: &[u8], obj_num: u32) -> PdfObject {
    let doc = PdfDocument::from_bytes(output.to_vec()).unwrap();
    let r = IndirectRef {
        obj_num,
        gen_num: 0,
    };
    doc.resolve(&r).unwrap()
}

fn dict(output: &[u8], obj_num: u32) -> PdfDict {
    object(output, obj_num).as_dict().unwrap().clone()
}

fn numbers(entry: Option<&PdfObject>) -> Vec<u32> {
    let items = entry.and_then(PdfObject::as_array).unwrap_or_default();
    items
        .iter()
        .map(|item| item.as_reference().unwrap().obj_num)
        .collect()
}

fn annotations(output: &[u8], page: usize) -> Vec<u32> {
    let doc = PdfDocument::from_bytes(output.to_vec()).unwrap();
    let pages = collect_pages(&doc).unwrap();
    numbers(dict(output, pages[page].page_ref.obj_num).get(b"Annots"))
}

#[test]
fn annotations_that_overlap_the_area_go_and_one_outside_it_stays() {
    let output = redacted(&one_page(
        "7 0 R 8 0 R 9 0 R",
        &[
            annotation(
                7,
                &format!("/Subtype /Text {INSIDE} /Contents (secret note) /AP << /N 10 0 R >>"),
            ),
            annotation(
                8,
                "/Subtype /Link /Rect [90 90 150 150] /A << /S /URI /URI (secret link) >>",
            ),
            annotation(9, &format!("/Subtype /Text {OUTSIDE} /Contents (kept)")),
            (10, stream("/Subtype /Form", "(secret appearance)")),
        ],
    ));
    assert_eq!(annotations(&output, 0), [9]);
    assert_not_in_file(&output, b"secret");
}

#[test]
fn an_annotation_is_met_as_the_area_shows_it() {
    let met = |rect: &str| {
        let entries = format!("/Subtype /Text {rect} /Contents (note)");
        let output = redacted(&one_page("7 0 R", &[annotation(7, &entries)]));
        annotations(&output, 0).is_empty()
    };
    assert!(met("/Rect [150 150 90 90]"));
    assert!(!met("/Rect [100 50 150 100]"));
    assert!(met("/Rect [100 50 100 100]"));
    assert!(met(""));
    assert!(met("/Rect [110 110 140]"));
}

#[test]
fn a_rect_whose_numbers_are_references_is_read() {
    let output = redacted(&one_page(
        "7 0 R 8 0 R",
        &[
            annotation(7, "/Subtype /Text /Rect [10 0 R 60 90 90]"),
            annotation(8, "/Subtype /Text /Rect [11 0 R 110 140 140]"),
            (10, "60".into()),
            (11, "110".into()),
        ],
    ));
    assert_eq!(annotations(&output, 0), [8]);
}

#[test]
fn an_annotation_written_in_the_page_goes_too() {
    let inside = format!("<< /Subtype /Text {INSIDE} /Contents (secret) >>");
    let output = redacted(&source(
        "",
        &["/Annots 10 0 R"],
        &[
            (10, format!("[6 0 R {inside} 7 0 R]")),
            annotation(7, &format!("/Subtype /Text {OUTSIDE}")),
        ],
    ));
    assert_eq!(annotations(&output, 0), [7]);
    assert_not_in_file(&output, b"secret");
}

#[test]
fn the_appearance_of_an_annotation_written_in_the_page_goes_too() {
    let redact = REDACT.1;
    let inside = format!("<< /Subtype /Text {INSIDE} /AP << /N 10 0 R >> >>");
    let output = redacted(&source(
        "",
        &[&format!("/Annots [{redact} {inside}]")],
        &[(10, stream("/Subtype /Form", "(secret)"))],
    ));
    assert_not_in_file(&output, b"secret");
}

#[test]
fn the_popup_of_a_removed_annotation_goes_with_it() {
    let output = redacted(&one_page(
        "7 0 R 8 0 R 9 0 R 10 0 R 11 0 R 12 0 R",
        &[
            annotation(7, &format!("/Subtype /Text {INSIDE} /Popup 8 0 R")),
            annotation(8, &format!("/Subtype /Popup {OUTSIDE}")),
            annotation(9, &format!("/Subtype /Popup {OUTSIDE} /Parent 7 0 R")),
            annotation(10, &format!("/Subtype /Text {OUTSIDE} /Popup 11 0 R")),
            annotation(11, &format!("/Subtype /Popup {OUTSIDE} /Parent 10 0 R")),
            annotation(12, &format!("/Subtype /Text {OUTSIDE} /Parent 7 0 R")),
        ],
    ));
    assert_eq!(annotations(&output, 0), [10, 11, 12]);
    assert_gone(&output, &[7, 8, 9]);
}

#[test]
fn the_popup_of_the_redact_annotation_goes_with_it() {
    let output = redacted(&source(
        "",
        &["/Annots [6 0 R 7 0 R]"],
        &[annotation(
            7,
            &format!("/Subtype /Popup {OUTSIDE} /Parent 6 0 R"),
        )],
    ));
    assert_eq!(annotations(&output, 0), []);
}

#[test]
fn a_popup_in_the_area_goes_without_its_parent() {
    let output = redacted(&one_page(
        "7 0 R 8 0 R",
        &[
            annotation(7, &format!("/Subtype /Text {OUTSIDE} /Popup 8 0 R")),
            annotation(8, &format!("/Subtype /Popup {INSIDE} /Parent 7 0 R")),
        ],
    ));
    assert_eq!(annotations(&output, 0), [7]);
}

#[test]
fn the_thumbnail_of_the_page_goes() {
    let thumb = |text: &str| stream("/Width 1 /Height 1 /BitsPerComponent 8", text);
    let output = redacted(&source(
        "",
        &["/Annots [6 0 R] /Thumb 10 0 R", "/Annots [] /Thumb 11 0 R"],
        &[(10, thumb("secret")), (11, thumb("kept"))],
    ));
    assert_eq!(dict(&output, 20).get(b"Thumb"), None);
    assert!(dict(&output, 21).get(b"Thumb").is_some());
    assert_not_in_file(&output, b"secret");
}

#[test]
fn a_thumbnail_changed_before_the_redaction_goes_with_the_one_it_replaced() {
    let source = source(
        "",
        &["/Annots [6 0 R] /Thumb 10 0 R"],
        &[
            (10, stream("", "secret before")),
            (11, stream("", "secret after")),
        ],
    );
    let doc = PdfDocument::from_bytes(source.clone()).unwrap();
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    let mut page = dict(&source, 20);
    let thumb = PdfObject::Reference(IndirectRef {
        obj_num: 11,
        gen_num: 0,
    });
    page.insert(b"Thumb".to_vec(), thumb);
    modifier.set_object(20, PdfObject::Dict(page));
    apply_redactions(&mut modifier, &doc, 0).unwrap();
    assert_not_in_file(&modifier.build().unwrap(), b"secret");
}

const WIDGET: &str = "/Subtype /Widget";

fn form(acroform: &str, annots: &str, objects: &[(u32, String)]) -> Vec<u8> {
    source(
        &format!("/AcroForm << {acroform} >>"),
        &[&format!("/Annots [6 0 R {annots}]")],
        objects,
    )
}

fn acroform(output: &[u8]) -> PdfDict {
    dict(output, 1).get_dict(b"AcroForm").unwrap().clone()
}

fn assert_gone(output: &[u8], objects: &[u32]) {
    for &num in objects {
        assert_eq!(object(output, num), PdfObject::Null, "object {num}");
    }
}

fn field_names(pdf: &[u8]) -> Vec<String> {
    let doc = PdfDocument::from_bytes(pdf.to_vec()).unwrap();
    let form = parse_acroform(&doc).unwrap().unwrap();
    form.fields.into_iter().map(|field| field.name).collect()
}

#[test]
fn a_field_whose_widget_goes_leaves_the_form_with_its_value() {
    let output = redacted(&form(
        "/Fields [7 0 R 8 0 R] /CO [7 0 R 8 0 R]",
        "7 0 R 8 0 R",
        &[
            annotation(7, &format!("{WIDGET} {INSIDE} /FT /Tx /T (a) /V 10 0 R")),
            annotation(8, &format!("{WIDGET} {OUTSIDE} /FT /Tx /T (b) /V (kept)")),
            (10, "(secret)".into()),
        ],
    ));
    assert_eq!(annotations(&output, 0), [8]);
    assert_eq!(numbers(acroform(&output).get(b"Fields")), [8]);
    assert_eq!(numbers(acroform(&output).get(b"CO")), [8]);
    assert_not_in_file(&output, b"secret");
    assert_gone(&output, &[7]);
}

#[test]
fn a_field_with_a_widget_left_stays_with_its_value() {
    let output = redacted(&form(
        "/Fields [9 0 R]",
        "7 0 R 8 0 R",
        &[
            (
                9,
                "<< /FT /Tx /T (a) /V (value) /Kids [7 0 R 8 0 R] >>".into(),
            ),
            annotation(7, &format!("{WIDGET} {INSIDE} /Parent 9 0 R")),
            annotation(8, &format!("{WIDGET} {OUTSIDE} /Parent 9 0 R")),
        ],
    ));
    assert_eq!(numbers(acroform(&output).get(b"Fields")), [9]);
    assert_eq!(numbers(dict(&output, 9).get(b"Kids")), [8]);
    assert_eq!(dict(&output, 9).get_string(b"V"), Some(&b"value"[..]));
    assert_gone(&output, &[7]);
}

#[test]
fn a_field_stays_where_it_is_shown_itself_or_by_a_widget_it_does_not_list() {
    let source = form(
        "/Fields [9 0 R 10 0 R]",
        "7 0 R 8 0 R 9 0 R 11 0 R",
        &[
            annotation(
                9,
                &format!("{WIDGET} {OUTSIDE} /FT /Tx /T (a) /V (one) /Kids [7 0 R]"),
            ),
            annotation(7, &format!("{WIDGET} {INSIDE} /Parent 9 0 R")),
            (10, "<< /FT /Tx /T (b) /V (two) /Kids [8 0 R] >>".into()),
            annotation(8, &format!("{WIDGET} {INSIDE} /Parent 10 0 R")),
            annotation(11, &format!("{WIDGET} {OUTSIDE} /Parent 10 0 R")),
        ],
    );
    let output = redacted(&source);
    assert_eq!(field_names(&source), ["a", "b"]);
    assert_eq!(field_names(&output), ["a", "b"]);
    assert_eq!(annotations(&output, 0), [9, 11]);
    assert_eq!(numbers(acroform(&output).get(b"Fields")), [9, 10]);
    assert_eq!(dict(&output, 9).get_string(b"V"), Some(&b"one"[..]));
    assert!(dict(&output, 9).contains_key(b"Rect"));
    assert_eq!(dict(&output, 10).get_string(b"V"), Some(&b"two"[..]));
}

#[test]
fn a_field_with_a_type_of_its_own_goes_as_any_other() {
    let output = redacted(&form(
        "/Fields [9 0 R]",
        "7 0 R",
        &[
            (
                9,
                "<< /Type /Field /FT /Tx /T (a) /V (secret) /Kids [7 0 R] >>".into(),
            ),
            annotation(7, &format!("{WIDGET} {INSIDE} /Parent 9 0 R")),
        ],
    ));
    assert_eq!(numbers(acroform(&output).get(b"Fields")), []);
    assert_gone(&output, &[7, 9]);
}

fn two_widgets(second_page: &str) -> Vec<u8> {
    source(
        "/AcroForm << /Fields [9 0 R] >>",
        &["/Annots [6 0 R 7 0 R]", second_page],
        &[
            (
                9,
                "<< /FT /Tx /T (a) /V (secret) /Kids [7 0 R 8 0 R] >>".into(),
            ),
            annotation(7, &format!("{WIDGET} {INSIDE} /Parent 9 0 R")),
            annotation(
                8,
                &format!("{WIDGET} {OUTSIDE} /Parent 9 0 R /AP << /N 10 0 R >>"),
            ),
            (10, stream("/Subtype /Form", "(secret look)")),
        ],
    )
}

#[test]
fn a_widget_on_no_page_does_not_keep_a_field() {
    let listed = two_widgets("/Annots [8 0 R]");
    let output = redacted(&listed);
    assert_eq!(dict(&output, 9).get_string(b"V"), Some(&b"secret"[..]));
    let output = redacted(&two_widgets(""));
    assert_eq!(numbers(acroform(&output).get(b"Fields")), []);
    assert_gone(&output, &[7, 8, 9]);
    assert_not_in_file(&output, b"secret");

    let doc = PdfDocument::from_bytes(listed).unwrap();
    for edit in [
        |modifier: &mut DocumentModifier| modifier.delete_page(1),
        |modifier: &mut DocumentModifier| modifier.select_pages(&[0]),
    ] {
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        edit(&mut modifier).unwrap();
        apply_redactions(&mut modifier, &doc, 0).unwrap();
        assert_not_in_file(&modifier.build().unwrap(), b"secret");
    }
}

#[test]
fn a_widget_on_no_page_goes_with_the_value_it_would_show() {
    let source = |value: &str| {
        form(
            "/Fields [9 0 R]",
            "7 0 R 11 0 R",
            &[
                (
                    9,
                    "<< /FT /Tx /T (a) /V (secret) /Kids [7 0 R 8 0 R 11 0 R 12 0 R 13 0 R] >>"
                        .into(),
                ),
                annotation(7, &format!("{WIDGET} {INSIDE} /Parent 9 0 R")),
                annotation(
                    8,
                    &format!("{WIDGET} {OUTSIDE} /Parent 9 0 R /AP << /N 10 0 R >>"),
                ),
                (10, stream("/Subtype /Form", "(secret look)")),
                annotation(
                    11,
                    &format!("{WIDGET} {OUTSIDE} /T (b) {value} /Parent 9 0 R"),
                ),
                annotation(12, &format!("{WIDGET} {OUTSIDE} /T (c) /Parent 9 0 R")),
                (13, "<< /Parent 9 0 R >>".into()),
            ],
        )
    };
    let output = redacted(&source("/V (own)"));
    assert_eq!(numbers(dict(&output, 9).get(b"Kids")), [11, 12]);
    assert_not_in_file(&output, b"secret");
    let output = redacted(&source(""));
    assert_eq!(numbers(dict(&output, 9).get(b"Kids")), [8, 11, 12, 13]);
    assert_eq!(dict(&output, 9).get_string(b"V"), Some(&b"secret"[..]));
}

#[test]
fn a_widget_on_no_page_does_not_keep_a_field_that_lists_it_alone() {
    let output = redacted(&form(
        "/Fields [9 0 R]",
        "7 0 R",
        &[
            annotation(7, &format!("{WIDGET} {INSIDE} /Parent 9 0 R")),
            annotation(8, &format!("{WIDGET} {OUTSIDE} /Parent 9 0 R")),
            (9, "<< /FT /Tx /T (a) /V (secret) /Kids 10 0 R >>".into()),
            (10, "[8 0 R]".into()),
        ],
    ));
    assert_gone(&output, &[7, 8, 9]);
}

#[test]
fn what_the_redaction_does_not_meet_keeps_its_widgets() {
    let output = redacted(&form(
        "/Fields [9 0 R 10 0 R]",
        "7 0 R 8 0 R",
        &[
            (
                9,
                "<< /FT /Tx /T (a) /V (value) /Kids [7 0 R 8 0 R] >>".into(),
            ),
            annotation(7, &format!("{WIDGET} {INSIDE}")),
            annotation(8, &format!("{WIDGET} {OUTSIDE} /V (own)")),
            (10, "<< /FT /Tx /T (b) /V (kept) /Kids [11 0 R] >>".into()),
            annotation(11, &format!("{WIDGET} {OUTSIDE}")),
            (12, "<< /Type /Pages /Kids [7 0 R] /Count 1 >>".into()),
        ],
    ));
    assert_eq!(numbers(dict(&output, 9).get(b"Kids")), [8]);
    assert_eq!(dict(&output, 9).get(b"V"), None);
    assert!(dict(&output, 8).contains_key(b"Rect"));
    assert!(dict(&output, 11).contains_key(b"Rect"));
    assert!(dict(&output, 12).contains_key(b"Kids"));
}

#[test]
fn the_value_of_a_field_its_widget_does_not_name_goes() {
    let output = redacted(&form(
        "/Fields [9 0 R]",
        "7 0 R",
        &[
            (9, "<< /FT /Tx /T (a) /V 10 0 R /Kids [7 0 R] >>".into()),
            annotation(7, &format!("{WIDGET} {INSIDE}")),
            (10, "(secret)".into()),
        ],
    ));
    assert_not_in_file(&output, b"secret");
}

#[test]
fn a_widget_written_in_the_page_counts_as_any_other() {
    let field = "<< /FT /Tx /T (a) /V (value) >>";
    let written = |place: &str| format!("<< {WIDGET} {place} /Parent 9 0 R >>");
    let output = redacted(&form(
        "/Fields [9 0 R]",
        &written(INSIDE),
        &[(9, field.into())],
    ));
    assert_eq!(numbers(acroform(&output).get(b"Fields")), []);
    assert_gone(&output, &[9]);

    let listed = annotation(7, &format!("{WIDGET} {INSIDE} /Parent 9 0 R"));
    for pages in [
        &[&*format!("/Annots [6 0 R 7 0 R {}]", written(OUTSIDE))][..],
        &[
            "/Annots [6 0 R 7 0 R]",
            &format!("/Annots [{}]", written(INSIDE)),
        ],
    ] {
        let output = redacted(&source(
            "/AcroForm << /Fields [9 0 R] >>",
            pages,
            &[(9, field.into()), listed.clone()],
        ));
        assert_eq!(numbers(acroform(&output).get(b"Fields")), [9]);
        assert_eq!(dict(&output, 9).get_string(b"V"), Some(&b"value"[..]));
        assert_gone(&output, &[7]);
    }

    let own = format!("<< {WIDGET} {OUTSIDE} /V (own) /Parent 9 0 R >>");
    let output = redacted(&form(
        "/Fields [9 0 R]",
        &format!("7 0 R {own}"),
        &[(9, field.into()), listed],
    ));
    assert_eq!(dict(&output, 9).get(b"V"), None);
    assert_eq!(dict(&output, 9).get_string(b"T"), Some(&b"a"[..]));
}

#[test]
fn what_a_field_held_before_it_was_filled_goes_too() {
    let source = form(
        "/Fields [9 0 R] /DA (/Helv 12 Tf 0 g) \
         /DR << /Font << /Helv << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >>",
        "7 0 R 8 0 R",
        &[
            (
                9,
                "<< /FT /Tx /T (a) /V 11 0 R /Kids [7 0 R 8 0 R] >>".into(),
            ),
            annotation(
                7,
                &format!("{WIDGET} {INSIDE} /Parent 9 0 R /AP << /N 10 0 R >>"),
            ),
            annotation(
                8,
                &format!("{WIDGET} {OUTSIDE} /Parent 9 0 R /AP << /N 12 0 R >>"),
            ),
            (10, stream("/Subtype /Form", "(secret look)")),
            (11, "(secret)".into()),
            (12, stream("/Subtype /Form", "(secret look)")),
        ],
    );
    let doc = PdfDocument::from_bytes(source).unwrap();
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    let fields = parse_acroform(&doc).unwrap().unwrap();
    let new = PdfObject::String(b"new".to_vec());
    set_field_value(&mut modifier, &fields, "a", new).unwrap();
    apply_redactions(&mut modifier, &doc, 0).unwrap();
    let output = modifier.build().unwrap();
    assert_eq!(dict(&output, 9).get_string(b"V"), Some(&b"new"[..]));
    assert_not_in_file(&output, b"secret");
}

#[test]
fn what_another_page_draws_stays_whatever_its_resource_is_named() {
    for name in ["Im1", "Obj", "Stm", "StmOwn", "Perms"] {
        let output = redacted(&source(
            "",
            &[
                "/Annots [6 0 R 7 0 R]",
                &format!("/Resources << /XObject << /{name} 10 0 R >> >>"),
            ],
            &[
                annotation(7, &format!("/Subtype /Stamp {INSIDE} /AP << /N 10 0 R >>")),
                (10, stream("/Subtype /Form", "(drawn)")),
            ],
        ));
        assert_ne!(object(&output, 10), PdfObject::Null, "{name}");
    }
}

#[test]
fn a_kid_that_is_no_object_does_not_keep_a_field() {
    let output = redacted(&form(
        "/Fields [9 0 R]",
        "7 0 R",
        &[
            annotation(7, &format!("{WIDGET} {INSIDE} /Parent 9 0 R")),
            (9, "<< /T (a) /V (secret) /Kids 10 0 R >>".into()),
            (10, "[99 0 R]".into()),
        ],
    ));
    assert_eq!(numbers(acroform(&output).get(b"Fields")), []);
    assert_not_in_file(&output, b"secret");
}

#[test]
fn a_field_whose_widgets_are_on_two_pages_goes_when_both_are_redacted() {
    let source = source(
        "/AcroForm 11 0 R",
        &["/Annots [6 0 R 7 0 R]", "/Annots [6 0 R 8 0 R]"],
        &[
            (11, "<< /Fields 12 0 R >>".into()),
            (12, "[9 0 R]".into()),
            (9, "<< /FT /Tx /T (a) /V (secret) /Kids 13 0 R >>".into()),
            (13, "[7 0 R 8 0 R]".into()),
            annotation(7, &format!("{WIDGET} {INSIDE} /Parent 9 0 R")),
            annotation(8, &format!("{WIDGET} {INSIDE} /Parent 9 0 R")),
        ],
    );
    let output = redacted(&source);
    assert_eq!(numbers(Some(&object(&output, 12))), [9]);
    assert_eq!(numbers(Some(&object(&output, 13))), [8]);
    let output = redacted_pages(&source, &[0, 1]);
    assert_eq!(numbers(Some(&object(&output, 12))), []);
    assert_gone(&output, &[7, 8, 9]);
    assert_not_in_file(&output, b"secret");
}

#[test]
fn ancestors_left_empty_go_and_one_with_another_field_stays() {
    let output = redacted(&form(
        "/Fields [10 0 R 12 0 R]",
        "7 0 R 8 0 R 9 0 R",
        &[
            (10, "<< /T (only) /Kids [11 0 R] >>".into()),
            (11, "<< /T (inner) /Parent 10 0 R /Kids [7 0 R] >>".into()),
            (12, "<< /T (shared) /Kids [8 0 R 9 0 R 13 0 R] >>".into()),
            (13, "<< /T (no widget) /Parent 12 0 R /V (data) >>".into()),
            annotation(
                7,
                &format!("{WIDGET} {INSIDE} /FT /Tx /T (a) /Parent 11 0 R"),
            ),
            annotation(
                8,
                &format!("{WIDGET} {INSIDE} /FT /Tx /T (b) /Parent 12 0 R"),
            ),
            annotation(
                9,
                &format!("{WIDGET} {OUTSIDE} /FT /Tx /T (c) /Parent 12 0 R"),
            ),
        ],
    ));
    assert_eq!(numbers(acroform(&output).get(b"Fields")), [12]);
    assert_eq!(numbers(dict(&output, 12).get(b"Kids")), [9, 13]);
    assert_gone(&output, &[7, 8, 10, 11]);
}

#[test]
fn a_reference_that_does_not_show_an_annotation_does_not_keep_it() {
    let output = redacted(&source(
        "/StructTreeRoot 30 0 R /AcroForm << /Fields [7 0 R] >>",
        &["/Annots [6 0 R 7 0 R 8 0 R 9 0 R]"],
        &[
            annotation(
                7,
                &format!("{WIDGET} {INSIDE} /FT /Tx /T (a) /V (secret value) /AP << /N 10 0 R >>"),
            ),
            annotation(8, &format!("/Subtype /Text {INSIDE} /Contents (secret)")),
            annotation(
                9,
                &format!("/Subtype /Text {OUTSIDE} /Contents (kept reply) /IRT 8 0 R"),
            ),
            (10, stream("/Subtype /Form", "(secret appearance)")),
            (30, "<< /Type /StructTreeRoot /K 31 0 R >>".into()),
            (
                31,
                "<< /Type /StructElem /S /Form /P 30 0 R /K [\
                 << /Type /OBJR /Obj 7 0 R >> \
                 << /Type /OBJR /Obj 10 0 R >> \
                 << /Type /MCR /Stm 10 0 R /StmOwn 7 0 R /MCID 0 >>] >>"
                    .into(),
            ),
        ],
    ));
    assert_eq!(annotations(&output, 0), [9]);
    assert!(dict(&output, 31).get(b"K").is_some());
    assert_eq!(
        dict(&output, 9).get_string(b"Contents"),
        Some(&b"kept reply"[..])
    );
    assert_gone(&output, &[7, 8, 10]);
    assert_not_in_file(&output, b"secret");
}

#[test]
fn a_signature_goes_with_its_field_although_the_permissions_name_it() {
    for permissions in ["<< /DocMDP 10 0 R >>", "30 0 R"] {
        let output = redacted(&source(
            &format!("/Perms {permissions} /AcroForm << /Fields [7 0 R] >>"),
            &["/Annots [6 0 R 7 0 R]"],
            &[
                annotation(7, &format!("{WIDGET} {INSIDE} /FT /Sig /T (a) /V 10 0 R")),
                (10, "<< /Type /Sig /Name (secret) >>".into()),
                (30, "<< /DocMDP 10 0 R >>".into()),
            ],
        ));
        assert_not_in_file(&output, b"secret");
    }
}

#[test]
fn what_another_page_shows_stays() {
    let source = source(
        "/AcroForm << /Fields [7 0 R 8 0 R] >>",
        &["/Annots [6 0 R 7 0 R 8 0 R]", "/Annots [7 0 R 9 0 R]"],
        &[
            annotation(
                7,
                &format!("{WIDGET} {INSIDE} /FT /Tx /T (a) /V (kept) /AP << /N 10 0 R >>"),
            ),
            annotation(
                8,
                &format!("{WIDGET} {INSIDE} /FT /Tx /T (b) /V 11 0 R /AP << /N 10 0 R >>"),
            ),
            annotation(9, &format!("/Subtype /Text {INSIDE}")),
            (10, stream("/Subtype /Form", "(shared appearance)")),
            (11, "(secret)".into()),
        ],
    );
    let output = redacted(&source);
    assert_eq!(annotations(&output, 0), []);
    assert_eq!(annotations(&output, 1), [7, 9]);
    assert_eq!(numbers(acroform(&output).get(b"Fields")), [7]);
    assert_eq!(dict(&output, 7).get_string(b"V"), Some(&b"kept"[..]));
    assert!(object(&output, 10).as_stream().is_some());
    assert_not_in_file(&output, b"secret");
}

#[test]
fn a_page_deleted_before_the_redaction_shows_nothing() {
    let source = source(
        "/Outlines << /First 30 0 R >>",
        &["/Annots [6 0 R 7 0 R]", "/Annots [7 0 R]"],
        &[
            annotation(7, &format!("/Subtype /Text {INSIDE} /Contents (secret)")),
            (30, "<< /Title (t) /Dest [21 0 R /Fit] >>".into()),
        ],
    );
    let doc = PdfDocument::from_bytes(source).unwrap();
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    modifier.delete_page(1).unwrap();
    apply_redactions(&mut modifier, &doc, 0).unwrap();
    assert_not_in_file(&modifier.build().unwrap(), b"secret");
}

#[test]
fn an_annotation_kept_for_another_page_goes_when_that_page_is_deleted() {
    let source = source(
        "",
        &["/Annots [6 0 R 7 0 R]", "/Annots [7 0 R]"],
        &[
            annotation(
                7,
                &format!("/Subtype /Text {INSIDE} /Contents (secret) /AP << /N 10 0 R >>"),
            ),
            (10, stream("/Subtype /Form", "(secret appearance)")),
        ],
    );
    let doc = PdfDocument::from_bytes(source).unwrap();
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    apply_redactions(&mut modifier, &doc, 0).unwrap();
    modifier.delete_page(1).unwrap();
    assert_not_in_file(&modifier.build().unwrap(), b"secret");
}

#[test]
fn a_page_a_removed_link_leads_to_is_no_content_of_the_link() {
    let source = source(
        "",
        &["/Annots [6 0 R 7 0 R]", "/Contents 10 0 R"],
        &[
            annotation(7, &format!("/Subtype /Link {INSIDE} /Dest [21 0 R /Fit]")),
            (10, stream("", "q Q")),
        ],
    );
    let doc = PdfDocument::from_bytes(source).unwrap();
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    apply_redactions(&mut modifier, &doc, 0).unwrap();
    modifier.delete_page(1).unwrap();
    let output = modifier.build().unwrap();
    assert!(object(&output, 21).is_dict());
    assert!(object(&output, 10).is_stream());
}

#[test]
fn a_value_no_widget_left_shows_goes() {
    let output = redacted(&form(
        "/Fields [10 0 R 11 0 R]",
        "7 0 R 8 0 R 9 0 R 12 0 R",
        &[
            (
                10,
                "<< /T (own) /FT /Tx /V (secret) /DV (secret) /Kids [7 0 R 8 0 R] >>".into(),
            ),
            (
                11,
                "<< /T (inherited) /FT /Tx /V (kept) /Kids [9 0 R 12 0 R] >>".into(),
            ),
            annotation(7, &format!("{WIDGET} {INSIDE} /Parent 10 0 R")),
            annotation(
                8,
                &format!("{WIDGET} {OUTSIDE} /T (b) /V (other) /Parent 10 0 R"),
            ),
            annotation(9, &format!("{WIDGET} {INSIDE} /Parent 11 0 R")),
            annotation(12, &format!("{WIDGET} {OUTSIDE} /T (d) /Parent 11 0 R")),
        ],
    ));
    assert_eq!(numbers(dict(&output, 10).get(b"Kids")), [8]);
    assert_not_in_file(&output, b"secret");
    assert_eq!(dict(&output, 11).get_string(b"V"), Some(&b"kept"[..]));
}

#[test]
fn a_field_in_the_area_that_has_another_widget_stays_as_a_field() {
    let output = redacted(&form(
        "/Fields [7 0 R]",
        "7 0 R 8 0 R",
        &[
            annotation(
                7,
                &format!(
                    "{WIDGET} {INSIDE} /FT /Tx /T (a) /V (kept) /Kids [8 0 R] /AP << /N 10 0 R >>"
                ),
            ),
            annotation(8, &format!("{WIDGET} {OUTSIDE} /Parent 7 0 R")),
            (10, stream("/Subtype /Form", "(secret)")),
        ],
    ));
    assert_eq!(annotations(&output, 0), [8]);
    assert_eq!(numbers(acroform(&output).get(b"Fields")), [7]);
    assert_eq!(dict(&output, 7).get_string(b"V"), Some(&b"kept"[..]));
    assert_eq!(dict(&output, 7).get(b"Rect"), None);
    assert_not_in_file(&output, b"secret");
}

#[test]
fn a_field_only_its_widget_names_goes_and_a_page_named_as_parent_stays() {
    let output = redacted(&source(
        "/Names << /Other 9 0 R >>",
        &["/Annots [6 0 R 7 0 R 8 0 R]"],
        &[
            annotation(7, &format!("{WIDGET} {INSIDE} /Parent 9 0 R")),
            annotation(8, &format!("{WIDGET} {INSIDE} /Parent 20 0 R")),
            (9, "<< /FT /Tx /T (a) /V (secret) >>".into()),
        ],
    ));
    assert_eq!(annotations(&output, 0), []);
    assert_not_in_file(&output, b"secret");
}

#[test]
fn fields_that_name_each_other_do_not_keep_each_other() {
    let output = redacted(&form(
        "/Fields [9 0 R]",
        "7 0 R",
        &[
            (9, "<< /T (a) /V (secret) /Kids [7 0 R 10 0 R] >>".into()),
            (10, "<< /T (b) /Kids [9 0 R 11 0 R] >>".into()),
            annotation(7, &format!("{WIDGET} {INSIDE} /Parent 9 0 R")),
        ],
    ));
    assert_eq!(numbers(acroform(&output).get(b"Fields")), []);
    assert_not_in_file(&output, b"secret");
}

#[test]
fn a_page_tree_that_cannot_be_walked_is_an_error_that_changes_nothing() {
    let source = one_page(
        "7 0 R",
        &[annotation(7, &format!("/Subtype /Text {INSIDE}"))],
    );
    let doc = PdfDocument::from_bytes(source).unwrap();
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    let pages = dict(&one_page("", &[]), 2);
    let mut looped = pages.clone();
    let itself = PdfObject::Reference(IndirectRef {
        obj_num: 2,
        gen_num: 0,
    });
    looped.insert(b"Kids".to_vec(), PdfObject::Array(vec![itself]));
    modifier.set_object(2, PdfObject::Dict(looped));
    let page = modifier.find_object_pub(20).cloned();
    assert!(matches!(
        apply_redactions(&mut modifier, &doc, 0),
        Err(JustPdfError::CircularReference { .. })
    ));
    assert_eq!(modifier.find_object_pub(20).cloned(), page);
    assert!(modifier.find_object_pub(7).is_some());
}

#[test]
fn what_annots_lists_that_is_no_annotation_is_not_taken_for_one() {
    let output = redacted(&source(
        "/AcroForm << /Fields [9 0 R] >>",
        &["/Annots [6 0 R 7 0 R 9 0 R 21 0 R]", "/Annots [9 0 R]"],
        &[
            annotation(7, &format!("{WIDGET} {INSIDE} /Parent 9 0 R")),
            (9, "<< /FT /Tx /T (a) /V (secret) /Kids [7 0 R] >>".into()),
        ],
    ));
    assert_eq!(annotations(&output, 0), [21]);
    assert_eq!(numbers(acroform(&output).get(b"Fields")), []);
    assert_eq!(dict(&output, 21).get_name(b"Type"), Some(&b"Page"[..]));
    assert_not_in_file(&output, b"secret");
}
