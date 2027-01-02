#[path = "common/bytes.rs"]
mod bytes;
#[path = "common/file.rs"]
mod file;
#[path = "common/missing.rs"]
mod missing;
#[path = "common/pdf.rs"]
mod pdf;
#[path = "common/redact.rs"]
mod redact;
#[path = "common/unchanged.rs"]
mod unchanged;

use file::{assert_not_in_file, stream};
use justpdf_core::annot::redact::apply_redactions;
use justpdf_core::form::{parse_acroform, set_field_value};
use justpdf_core::object::{IndirectRef, PdfDict, PdfObject};
use justpdf_core::page::collect_pages;
use justpdf_core::writer::DocumentModifier;
use justpdf_core::{JustPdfError, PdfDocument};
use missing::without_object;
use redact::{document, with_redactions_applied};
use unchanged::result_that_changes_nothing;

const REDACT: (u32, &str) = (
    6,
    "<< /Type /Annot /Subtype /Redact /Rect [50 50 100 100] >>",
);
const INSIDE: &str = "/Rect [60 60 90 90]";
const OUTSIDE: &str = "/Rect [110 110 140 140]";

fn source(catalog: &str, pages: &[&str], objects: &[(u32, String)]) -> Vec<u8> {
    let pages: Vec<String> = pages.iter().map(|entries| entries.to_string()).collect();
    let mut all = vec![(REDACT.0, REDACT.1.to_string())];
    all.extend_from_slice(objects);
    document(catalog, "", 20, &pages, &all)
}

fn one_page(annots: &str, objects: &[(u32, String)]) -> Vec<u8> {
    source("", &[&format!("/Annots [6 0 R {annots}]")], objects)
}

fn annotation(num: u32, entries: &str) -> (u32, String) {
    (num, format!("<< /Type /Annot {entries} >>"))
}

fn redacted(source: &[u8]) -> Vec<u8> {
    with_redactions_applied(source).1.build().unwrap()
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
fn a_redact_annotation_whose_subtype_is_a_reference_is_applied() {
    let output = redacted(&source(
        "",
        &["/Annots [8 0 R 7 0 R]"],
        &[
            annotation(8, "/Subtype 9 0 R /Rect [50 50 100 100]"),
            (9, "/Redact".into()),
            annotation(7, &format!("/Subtype /Text {INSIDE} /Contents (secret)")),
        ],
    ));
    assert_eq!(annotations(&output, 0), []);
    assert_not_in_file(&output, b"secret");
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
fn a_popup_in_the_area_takes_its_annotation_along() {
    let by_popup = "/Popup 8 0 R";
    let by_parent = "/Parent 7 0 R";
    for (note, popup) in [(by_popup, by_parent), (by_popup, ""), ("", by_parent)] {
        for open in ["", "/Open true", "/Open false"] {
            let output = redacted(&one_page(
                "7 0 R 8 0 R 9 0 R",
                &[
                    annotation(
                        7,
                        &format!(
                            "/Subtype /Text {OUTSIDE} /Contents (secret) {note} /AP << /N 10 0 R >>"
                        ),
                    ),
                    annotation(8, &format!("/Subtype /Popup {INSIDE} {popup} {open}")),
                    annotation(9, &format!("/Subtype /Popup {OUTSIDE} /Parent 7 0 R")),
                    (10, stream("/Subtype /Form", "(secret appearance)")),
                ],
            ));
            assert_eq!(annotations(&output, 0), [], "{note} {popup} {open}");
            assert_gone(&output, &[7, 8, 9]);
            assert_not_in_file(&output, b"secret");
        }
    }
}

#[test]
fn a_popup_takes_its_annotation_along_however_it_is_written() {
    let note = |popup: &str| {
        annotation(
            7,
            &format!("/Subtype /Text {OUTSIDE} /Contents (secret) /Popup {popup}"),
        )
    };
    let unlisted = one_page(
        "7 0 R",
        &[
            note("8 0 R"),
            annotation(8, &format!("/Subtype /Popup {INSIDE}")),
        ],
    );
    let in_place = one_page("7 0 R", &[note(&format!("<< /Subtype /Popup {INSIDE} >>"))]);
    let named_by_reference = one_page(
        "7 0 R 8 0 R",
        &[
            annotation(7, &format!("/Subtype /Text {OUTSIDE} /Contents (secret)")),
            annotation(8, &format!("/Subtype 9 0 R {INSIDE} /Parent 7 0 R")),
            (9, "/Popup".into()),
        ],
    );
    for source in [unlisted, in_place, named_by_reference] {
        let output = redacted(&source);
        assert_eq!(annotations(&output, 0), []);
        assert_not_in_file(&output, b"secret");
    }
}

#[test]
fn an_annotation_whose_popup_misses_the_area_stays_with_its_text() {
    let output = redacted(&one_page(
        "7 0 R 8 0 R 9 0 R 10 0 R",
        &[
            annotation(
                7,
                &format!("/Subtype /Text {OUTSIDE} /Contents (kept) /Popup 8 0 R"),
            ),
            annotation(8, &format!("/Subtype /Popup {OUTSIDE} /Parent 7 0 R")),
            annotation(9, &format!("/Subtype /Text {INSIDE} /Parent 7 0 R")),
            annotation(10, &format!("/Subtype /Text {OUTSIDE} /Popup 9 0 R")),
        ],
    ));
    assert_eq!(annotations(&output, 0), [7, 8, 10]);
    assert_eq!(dict(&output, 7).get_string(b"Contents"), Some(&b"kept"[..]));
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
                &format!("/Contents 11 0 R /Resources << /XObject << /{name} 10 0 R >> >>"),
            ],
            &[
                annotation(7, &format!("/Subtype /Stamp {INSIDE} /AP << /N 10 0 R >>")),
                (11, stream("", &format!("/{name} Do"))),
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
    let (doc, mut modifier) = with_redactions_applied(&source);
    apply_redactions(&mut modifier, &doc, 1).unwrap();
    let output = modifier.build().unwrap();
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
    let (_, mut modifier) = with_redactions_applied(&source);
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
    let (_, mut modifier) = with_redactions_applied(&source);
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

fn packet(num: u32, text: &str) -> (u32, String) {
    (num, stream("", &format!("<a>{text}</a>")))
}

fn xfa_form(catalog: &str, form: &str, page: &str, objects: &[(u32, String)]) -> Vec<u8> {
    source(
        &format!("{catalog} /AcroForm << {form} >>"),
        &[page],
        objects,
    )
}

#[test]
fn the_xfa_form_goes_with_the_value_it_holds() {
    let array = "[(template) 31 0 R (datasets) 30 0 R]";
    let packets = || vec![packet(30, "secret"), packet(31, "secret template")];
    let mut listed = packets();
    listed.push((32, array.into()));
    for (xfa, xfa_objects) in [
        ("30 0 R", vec![packet(30, "secret")]),
        (array, packets()),
        ("32 0 R", listed),
    ] {
        let mut objects = vec![
            annotation(7, &format!("{WIDGET} {INSIDE} /FT /Tx /T (a) /V (secret)")),
            annotation(8, &format!("{WIDGET} {OUTSIDE} /FT /Tx /T (b) /V (kept)")),
        ];
        objects.extend(xfa_objects);
        let form = format!("/Fields [7 0 R 8 0 R] /NeedAppearances true /XFA {xfa}");
        let page = "/Annots [6 0 R 7 0 R 8 0 R]";
        let output = redacted(&xfa_form("/NeedsRendering true", &form, page, &objects));
        assert_not_in_file(&output, b"secret");
        assert_eq!(field_names(&output), ["b"]);
        assert_eq!(dict(&output, 8).get_string(b"V"), Some(&b"kept"[..]));
        assert_eq!(acroform(&output).get(b"XFA"), None);
        assert!(acroform(&output).contains_key(b"NeedAppearances"));
        assert_eq!(dict(&output, 1).get(b"NeedsRendering"), None);
    }
}

#[test]
fn the_xfa_form_goes_where_only_page_text_is_erased() {
    let text = "BT /F1 10 Tf 60 70 Td (XFALABEL) Tj ET";
    let page = "/Annots [6 0 R 8 0 R] /Contents 10 0 R \
                /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >>";
    let field = annotation(8, &format!("{WIDGET} {OUTSIDE} /FT /Tx /T (b) /V (kept)"));
    for (annots, fields, form) in [
        (page.to_string(), "[8 0 R]", vec!["b"]),
        (page.replace(" 8 0 R", ""), "[]", vec![]),
    ] {
        let output = redacted(&source(
            "/AcroForm 11 0 R",
            &[&annots],
            &[
                field.clone(),
                (10, stream("", text)),
                (11, format!("<< /Fields {fields} /XFA 30 0 R >>")),
                packet(30, "XFALABEL"),
            ],
        ));
        assert_not_in_file(&output, b"XFALABEL");
        assert_eq!(field_names(&output), form);
        assert_eq!(dict(&output, 11).get(b"XFA"), None);
        assert_gone(&output, &[30]);
    }
}

#[test]
fn a_form_that_exists_only_as_xfa_is_an_error_that_changes_nothing() {
    let signature = annotation(
        8,
        &format!("{WIDGET} {OUTSIDE} /FT /Sig /T (s) /Parent 9 0 R"),
    );
    let group = (9, "<< /T (group) /Kids [8 0 R 9 0 R] >>".to_string());
    for (fields, rendering) in [
        ("", "true"),
        ("/Fields []", "true"),
        ("/Fields [9 0 R]", "12 0 R"),
    ] {
        let result = result_that_changes_nothing(&xfa_form(
            &format!("/NeedsRendering {rendering}"),
            &format!("{fields} /XFA [(datasets) 30 0 R]"),
            "/Annots [6 0 R 8 0 R]",
            &[
                signature.clone(),
                group.clone(),
                (12, "true".into()),
                packet(30, "only"),
            ],
        ));
        let Err(JustPdfError::AnnotationError { detail }) = result else {
            panic!("{fields}: {result:?}");
        };
        assert!(detail.contains("only as XFA"), "{detail}");
    }
}

#[test]
fn a_form_with_fields_is_not_only_xfa() {
    let widget = format!("{WIDGET} {OUTSIDE} /T (a)");
    let typed = |kind: &str| vec![annotation(8, &format!("{widget} /FT {kind}"))];
    let forms = [
        ("[8 0 R]", typed("/Tx")),
        ("[8 0 R]", typed("/Btn")),
        ("[8 0 R]", typed("/Ch")),
        ("10 0 R", {
            let kind = (12, "/Tx".to_string());
            let mut objects = typed("12 0 R");
            objects.extend([(10, "[9 0 R]".into()), kind]);
            objects.push((9, "<< /T (group) /Kids 11 0 R >>".into()));
            objects.push((11, "[8 0 R]".into()));
            objects
        }),
    ];
    for (fields, mut objects) in forms {
        objects.push(packet(30, "secret"));
        let form = format!("/Fields {fields} /XFA 30 0 R");
        let page = "/Annots [6 0 R 8 0 R]";
        let output = redacted(&xfa_form("/NeedsRendering true", &form, page, &objects));
        assert_not_in_file(&output, b"secret");
        assert_eq!(dict(&output, 8).get_string(b"T"), Some(&b"a"[..]));
    }
}

#[test]
fn a_form_whose_xfa_cannot_be_found_is_an_error_that_changes_nothing() {
    let form = |acroform: &str, packets: &str| {
        source(
            "/AcroForm 11 0 R",
            &["/Annots [6 0 R]"],
            &[
                (11, acroform.into()),
                (32, packets.into()),
                packet(30, "secret"),
            ],
        )
    };
    let acroform = "<< /Fields [] /XFA 32 0 R >>";
    let packets = "[(datasets) 30 0 R]";
    for source in [
        form(acroform, "[(datasets) 30 0 R"),
        form("<< /Fields [] /XFA 32 0 R 7 >>", packets),
    ] {
        let result = result_that_changes_nothing(&source);
        assert!(
            matches!(result, Err(JustPdfError::InvalidObject { .. })),
            "{result:?}"
        );
    }
    for num in [11, 32] {
        let source = without_object(form(acroform, packets), num);
        let result = result_that_changes_nothing(&source);
        assert!(
            matches!(&result, Err(JustPdfError::ObjectNotFound { obj_num, .. }) if *obj_num == num),
            "{result:?}"
        );
    }
}

#[test]
fn an_xfa_entry_that_leads_to_no_stream_is_no_form_to_refuse() {
    for xfa in ["[]", "99 0 R"] {
        let form = format!("/Fields [] /XFA {xfa}");
        let page = "/Annots [6 0 R]";
        let output = redacted(&xfa_form("/NeedsRendering true", &form, page, &[]));
        assert_eq!(acroform(&output).get(b"XFA"), None);
    }
}

#[test]
fn an_xfa_form_on_a_page_without_redact_annotations_stays() {
    let source = xfa_form(
        "/NeedsRendering true",
        "/Fields [] /XFA 30 0 R",
        "/Annots []",
        &[packet(30, "kept")],
    );
    result_that_changes_nothing(&source).unwrap();
}

#[test]
fn an_xfa_form_goes_although_something_else_names_it_or_the_caller_took_it_out() {
    let source = xfa_form(
        "/Names << /Other 30 0 R >>",
        "/Fields [] /XFA [(datasets) 30 0 R]",
        "/Annots [6 0 R]",
        &[
            (30, stream("/Metadata 31 0 R", "secret")),
            packet(31, "secret"),
        ],
    );
    assert_not_in_file(&redacted(&source), b"secret");

    let doc = PdfDocument::from_bytes(source.clone()).unwrap();
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    let mut catalog = dict(&source, 1);
    catalog.remove(b"AcroForm");
    catalog.remove(b"Names");
    modifier.set_object(1, PdfObject::Dict(catalog));
    apply_redactions(&mut modifier, &doc, 0).unwrap();
    assert_not_in_file(&modifier.build().unwrap(), b"secret");
}

#[test]
fn an_xfa_form_goes_once_when_two_pages_are_redacted() {
    let source = source(
        "/NeedsRendering true /AcroForm << /Fields [7 0 R] /XFA 30 0 R >>",
        &["/Annots [6 0 R 7 0 R]", "/Annots [6 0 R]"],
        &[
            annotation(7, &format!("{WIDGET} {INSIDE} /FT /Tx /T (a) /V (secret)")),
            packet(30, "secret"),
        ],
    );
    let (doc, mut modifier) = with_redactions_applied(&source);
    apply_redactions(&mut modifier, &doc, 1).unwrap();
    assert_not_in_file(&modifier.build().unwrap(), b"secret");
}
