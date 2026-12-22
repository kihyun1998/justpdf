#[path = "common/bytes.rs"]
mod bytes;
#[path = "common/page.rs"]
mod page;
#[path = "common/pdf.rs"]
mod pdf;

use bytes::contains;
use justpdf_core::PdfDocument;
use justpdf_core::annot::redact::apply_redactions;
use justpdf_core::annot::{AnnotationType, get_annotations};
use justpdf_core::error::JustPdfError;
use justpdf_core::object::PdfObject;
use justpdf_core::page::collect_pages;
use justpdf_core::sign::{SigningOptions, sign_pdf};
use justpdf_core::writer::object_stream::CompressedObjInfo;
use justpdf_core::writer::{DocumentModifier, incremental_save, pack_object_streams};
use page::page_content;
use pdf::{CERT, KEY, pdf};

const CONTENT: &str = "BT /F1 12 Tf 72 100 Td (Secret) Tj ET";
const REDACT_AND_NOTE: &str = "/Annots [6 0 R 7 0 R]";
const NOTE_ONLY: &str = "/Annots [7 0 R]";
const FIRST_PAGE: u32 = 20;

fn page_with(annots: &str) -> Vec<u8> {
    page("/Contents 4 0 R", "", CONTENT, annots)
}

fn page(contents: &str, filter: &str, content: &str, annots: &str) -> Vec<u8> {
    document(
        &[&format!("{contents} {annots}")],
        &[(4, stream(filter, content))],
    )
}

fn stream(filter: &str, content: &str) -> String {
    format!(
        "<< /Length {} {filter} >>\nstream\n{content}\nendstream",
        content.len()
    )
}

fn document(pages: &[&str], objects: &[(u32, String)]) -> Vec<u8> {
    let kids: String = (0..pages.len())
        .map(|i| format!("{} 0 R ", FIRST_PAGE + i as u32))
        .collect();
    let mut all = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (
            2,
            format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", pages.len()),
        ),
        (
            5,
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
        ),
        (
            6,
            "<< /Type /Annot /Subtype /Redact /Rect [60 90 150 120] >>".into(),
        ),
        (
            7,
            "<< /Type /Annot /Subtype /Text /Rect [10 10 30 30] /Contents (note) >>".into(),
        ),
    ];
    for (num, entries) in (FIRST_PAGE..).zip(pages) {
        all.push((
            num,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] \
                 /Resources << /Font << /F1 5 0 R >> >> {entries} >>"
            ),
        ));
    }
    all.extend_from_slice(objects);
    pdf(&all)
}

fn assert_nothing_erased_is_left(output: &[u8]) {
    assert!(
        !contains(output, b"Secret"),
        "the raw output holds the text"
    );
    let doc = PdfDocument::from_bytes(output.to_vec()).unwrap();
    for r in doc.object_refs() {
        if let PdfObject::Stream { dict, data } = doc.resolve(&r).unwrap() {
            let decoded = doc.decode_stream(&dict, &data).unwrap();
            assert!(
                !contains(&decoded, b"Secret"),
                "object {r:?} holds the text"
            );
        }
    }
}

fn with_redactions_applied(bytes: &[u8]) -> (PdfDocument, DocumentModifier) {
    let doc = PdfDocument::from_bytes(bytes.to_vec()).unwrap();
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    apply_redactions(&mut modifier, &doc, 0).unwrap();
    (doc, modifier)
}

fn annotation_types(output: Vec<u8>) -> Vec<AnnotationType> {
    let doc = PdfDocument::from_bytes(output).unwrap();
    let pages = collect_pages(&doc).unwrap();
    get_annotations(&doc, &pages[0])
        .unwrap()
        .into_iter()
        .map(|a| a.annot_type)
        .collect()
}

#[test]
fn incremental_save_refuses_a_modifier_that_applied_redactions() {
    let (doc, modifier) = with_redactions_applied(&page_with(REDACT_AND_NOTE));
    let err = match incremental_save(&doc, modifier) {
        Err(err) => err,
        Ok(output) => panic!("incremental_save wrote {} bytes", output.len()),
    };
    assert!(matches!(err, JustPdfError::RedactionsApplied), "{err:?}");
    let message = err.to_string();
    assert!(message.contains("redaction"), "{message}");
    assert!(message.contains("build or save"), "{message}");
}

#[test]
fn incremental_save_refuses_after_later_edits_too() {
    let (doc, mut modifier) = with_redactions_applied(&page_with(REDACT_AND_NOTE));
    modifier.set_info(b"Title", "edited after redacting");
    assert!(matches!(
        incremental_save(&doc, modifier),
        Err(JustPdfError::RedactionsApplied)
    ));
}

#[test]
fn incremental_save_accepts_a_page_without_redact_annotations() {
    for annots in [NOTE_ONLY, ""] {
        let source = page_with(annots);
        let (doc, mut modifier) = with_redactions_applied(&source);
        modifier.set_info(b"Title", "edited");
        let output = incremental_save(&doc, modifier).unwrap();
        assert!(output.len() > source.len(), "{annots:?}");
        assert_eq!(&output[..source.len()], &source[..], "{annots:?}");
    }
}

#[test]
fn incremental_save_accepts_a_modifier_whose_redaction_could_not_decode_the_page() {
    let source = page(
        "/Contents 4 0 R",
        "/Filter /FlateDecode",
        CONTENT,
        REDACT_AND_NOTE,
    );
    let doc = PdfDocument::from_bytes(source.clone()).unwrap();
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    assert!(matches!(
        apply_redactions(&mut modifier, &doc, 0),
        Err(JustPdfError::StreamDecode { .. })
    ));
    modifier.set_info(b"Title", "edited");
    let output = incremental_save(&doc, modifier).unwrap();
    assert!(output.len() > source.len());
    assert_eq!(&output[..source.len()], &source[..]);
}

#[test]
fn incremental_save_refuses_a_page_with_redact_annotations_and_no_content() {
    let (doc, modifier) = with_redactions_applied(&page("", "", CONTENT, REDACT_AND_NOTE));
    assert!(matches!(
        incremental_save(&doc, modifier),
        Err(JustPdfError::RedactionsApplied)
    ));
}

#[test]
fn build_writes_a_modifier_that_applied_redactions() {
    let (_, modifier) = with_redactions_applied(&page_with(REDACT_AND_NOTE));
    assert_eq!(
        annotation_types(modifier.build().unwrap()),
        vec![AnnotationType::Text]
    );
}

#[test]
fn save_writes_a_modifier_that_applied_redactions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("output.pdf");
    let (_, modifier) = with_redactions_applied(&page_with(REDACT_AND_NOTE));
    modifier.save(&path).unwrap();
    assert_eq!(
        annotation_types(std::fs::read(&path).unwrap()),
        vec![AnnotationType::Text]
    );
}

#[test]
fn append_only_with_redactions_applied_saves_only_by_an_opted_in_rewrite() {
    let signed = sign_pdf(
        &page_with(REDACT_AND_NOTE),
        KEY,
        &[CERT],
        &SigningOptions::default(),
    )
    .unwrap();

    let (doc, modifier) = with_redactions_applied(&signed);
    assert!(matches!(
        incremental_save(&doc, modifier),
        Err(JustPdfError::RedactionsApplied)
    ));

    let (_, modifier) = with_redactions_applied(&signed);
    assert!(matches!(
        modifier.build(),
        Err(JustPdfError::SignedDocument)
    ));

    let (_, mut modifier) = with_redactions_applied(&signed);
    modifier.allow_invalidating_signatures();
    let types = annotation_types(modifier.build().unwrap());
    assert!(!types.contains(&AnnotationType::Redact), "{types:?}");
    assert!(types.contains(&AnnotationType::Text), "{types:?}");
}

#[test]
fn build_writes_no_erased_content() {
    let source = page_with(REDACT_AND_NOTE);
    assert!(contains(&source, b"Secret"));
    let (_, modifier) = with_redactions_applied(&source);
    assert_nothing_erased_is_left(&modifier.build().unwrap());
}

#[test]
fn build_writes_no_stream_of_a_contents_array() {
    for (contents, streams_and_array) in [
        ("/Contents [4 0 R 8 0 R]", &[4, 8][..]),
        ("/Contents 9 0 R", &[4, 8, 9][..]),
    ] {
        let (_, modifier) = with_redactions_applied(&document(
            &[&format!("{contents} {REDACT_AND_NOTE}")],
            &[
                (4, stream("", "BT /F1 12 Tf 72 20 Td (Public) Tj ET")),
                (8, stream("", CONTENT)),
                (9, "[4 0 R 8 0 R]".into()),
            ],
        ));
        let output = modifier.build().unwrap();
        assert_nothing_erased_is_left(&output);
        let doc = PdfDocument::from_bytes(output).unwrap();
        for num in streams_and_array {
            assert!(
                doc.object_refs().all(|r| r.obj_num != *num),
                "{contents}: object {num} is written"
            );
        }
        let kept = String::from_utf8(page_content(&doc, 0)).unwrap();
        assert!(kept.contains("(Public) Tj"), "{contents}: {kept}");
    }
}

#[test]
fn a_stream_another_page_shares_stays_until_redactions_are_applied_there() {
    let page = "/Contents 4 0 R /Annots [6 0 R]";
    let source = document(&[page, page], &[(4, stream("", CONTENT))]);
    let (_, modifier) = with_redactions_applied(&source);
    let first_only = PdfDocument::from_bytes(modifier.build().unwrap()).unwrap();
    assert!(!contains(&page_content(&first_only, 0), b"Secret"));
    assert_eq!(page_content(&first_only, 1), CONTENT.as_bytes());

    let (doc, mut modifier) = with_redactions_applied(&source);
    apply_redactions(&mut modifier, &doc, 1).unwrap();
    assert_nothing_erased_is_left(&modifier.build().unwrap());
}

#[test]
fn a_reference_from_an_abandoned_object_does_not_keep_an_erased_stream() {
    let source = document(
        &["/Contents 4 0 R /Annots [6 0 R]"],
        &[
            (4, stream("", CONTENT)),
            (8, "<< /Abandoned 4 0 R >>".into()),
        ],
    );
    let (_, modifier) = with_redactions_applied(&source);
    let output = modifier.build().unwrap();
    assert_nothing_erased_is_left(&output);
    let doc = PdfDocument::from_bytes(output).unwrap();
    assert!(
        doc.object_refs().any(|r| r.obj_num == 8),
        "only the content goes"
    );
}

#[test]
fn redact_annotations_leave_a_page_without_content() {
    for contents in ["", "/Contents 4 0 R", "/Contents []"] {
        let built = |annots: &str| {
            let source = page(contents, "", "", annots);
            let (_, modifier) = with_redactions_applied(&source);
            modifier.build().unwrap()
        };
        assert_eq!(
            annotation_types(built(REDACT_AND_NOTE)),
            vec![AnnotationType::Text],
            "{contents:?}"
        );
        let doc = PdfDocument::from_bytes(built("/Annots [6 0 R]")).unwrap();
        let page = doc
            .resolve(&collect_pages(&doc).unwrap()[0].page_ref)
            .unwrap();
        assert!(
            page.as_dict().unwrap().get(b"Annots").is_none(),
            "{contents:?}: {page:?}"
        );
    }
}

#[test]
fn a_redact_annotation_without_a_usable_rect_is_an_error_that_changes_nothing() {
    for (rect, problem) in [
        ("", "no /Rect"),
        ("/Rect null", "no /Rect"),
        ("/Rect [60 90 150]", "/Rect that is not"),
        ("/Rect [60 90 150 /Top]", "/Rect that is not"),
    ] {
        let source = document(
            &["/Contents 4 0 R /Annots [6 0 R 8 0 R]"],
            &[
                (4, stream("", CONTENT)),
                (8, format!("<< /Type /Annot /Subtype /Redact {rect} >>")),
            ],
        );
        let doc = PdfDocument::from_bytes(source.clone()).unwrap();
        let untouched = DocumentModifier::from_document(&doc).unwrap();
        let redact = || {
            let mut modifier = DocumentModifier::from_document(&doc).unwrap();
            let err = apply_redactions(&mut modifier, &doc, 0).unwrap_err();
            (modifier, err)
        };
        let (modifier, err) = redact();
        assert!(
            matches!(err, JustPdfError::AnnotationError { .. }),
            "{err:?}"
        );
        let message = err.to_string();
        assert!(message.contains(problem), "{rect:?}: {message}");
        assert_eq!(modifier.build().unwrap(), untouched.build().unwrap());
        let (modifier, _) = redact();
        assert_eq!(incremental_save(&doc, modifier).unwrap(), source);
    }
}

#[test]
fn an_indirect_rect_is_read() {
    let source = document(
        &["/Contents 4 0 R /Annots [8 0 R]"],
        &[
            (4, stream("", CONTENT)),
            (8, "<< /Type /Annot /Subtype /Redact /Rect 9 0 R >>".into()),
            (9, "[60 90 150 120]".into()),
        ],
    );
    let (_, modifier) = with_redactions_applied(&source);
    assert_nothing_erased_is_left(&modifier.build().unwrap());
}

fn two_pages_sharing_a_stream() -> Vec<u8> {
    document(
        &["/Contents 4 0 R /Annots [6 0 R]", "/Contents 4 0 R"],
        &[(4, stream("", CONTENT))],
    )
}

#[test]
fn a_contents_entry_that_is_not_content_leaves_no_stream_behind() {
    for (contents, nine) in [
        ("4 1 R", "null"),
        ("9 1 R", "[4 0 R]"),
        ("[9 0 R]", "[4 0 R]"),
        ("[9 0 R]", "4 0 R"),
        ("[[4 0 R]]", "null"),
        ("[9 0 R 4 0 R]", "[9 0 R]"),
    ] {
        let source = document(
            &[&format!("/Contents {contents} {REDACT_AND_NOTE}")],
            &[(4, stream("", CONTENT)), (9, nine.into())],
        );
        let (_, modifier) = with_redactions_applied(&source);
        let output = modifier.build().unwrap();
        assert!(!contains(&output, b"Secret"), "{contents}, 9 = {nine}");
        assert_nothing_erased_is_left(&output);
    }
}

#[test]
fn a_shared_stream_goes_when_its_other_page_is_deleted_later() {
    type Write = fn(DocumentModifier) -> Vec<u8>;
    let writes: [(&str, Write); 3] = [
        ("build", |m| m.build().unwrap()),
        ("build_with_xref_stream", |m| {
            m.build_with_xref_stream(&[]).unwrap()
        }),
        ("pack_object_streams", |mut m| {
            let packed = m.pack_object_streams(100).unwrap();
            m.build_with_xref_stream(&packed).unwrap()
        }),
    ];
    for (name, write) in writes {
        let (_, mut modifier) = with_redactions_applied(&two_pages_sharing_a_stream());
        modifier.delete_page(1).unwrap();
        let output = write(modifier);
        assert!(!contains(&output, b"Secret"), "{name}");
        let doc = PdfDocument::from_bytes(output).unwrap();
        assert!(doc.object_refs().all(|r| r.obj_num != 4), "{name}");
    }
}

type Pack = fn(&mut DocumentModifier) -> Vec<CompressedObjInfo>;

const PACKERS: [(&str, Pack); 2] = [
    ("DocumentModifier::pack_object_streams", |modifier| {
        modifier.pack_object_streams(100).unwrap()
    }),
    ("writer::pack_object_streams", |modifier| {
        let catalog_num = modifier.catalog_ref().obj_num;
        let writer = modifier.writer();
        let packed = pack_object_streams(&writer.objects, 100, catalog_num, None, None).unwrap();
        writer.objects = packed.objects;
        packed.compressed
    }),
];

#[test]
fn packing_after_applying_redactions_keeps_a_stream_another_page_shares() {
    for (name, pack) in PACKERS {
        let (_, mut modifier) = with_redactions_applied(&two_pages_sharing_a_stream());
        let packed = pack(&mut modifier);
        assert!(packed.iter().any(|c| c.obj_num == FIRST_PAGE + 1), "{name}");
        let output = modifier.build_with_xref_stream(&packed).unwrap();
        let doc = PdfDocument::from_bytes(output).unwrap();
        assert_eq!(page_content(&doc, 1), CONTENT.as_bytes(), "{name}");
        assert!(!contains(&page_content(&doc, 0), b"Secret"), "{name}");
    }
}

#[test]
fn redactions_apply_to_a_source_that_has_object_streams() {
    let source = PdfDocument::from_bytes(two_pages_sharing_a_stream()).unwrap();
    let mut modifier = DocumentModifier::from_document(&source).unwrap();
    let packed = modifier.pack_object_streams(100).unwrap();
    let packed_source = modifier.build_with_xref_stream(&packed).unwrap();
    assert!(contains(&packed_source, b"/ObjStm"));
    let (_, mut modifier) = with_redactions_applied(&packed_source);
    modifier.delete_page(1).unwrap();
    assert!(!contains(&modifier.build().unwrap(), b"Secret"));
}

#[test]
fn applying_redactions_after_packing_is_an_error_that_changes_nothing() {
    let doc = PdfDocument::from_bytes(two_pages_sharing_a_stream()).unwrap();
    let packed_output = |pack: Pack, redact: bool| {
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        let packed = pack(&mut modifier);
        if redact {
            let err = apply_redactions(&mut modifier, &doc, 0).unwrap_err();
            assert!(
                matches!(err, JustPdfError::AnnotationError { .. }),
                "{err:?}"
            );
            assert!(err.to_string().contains("pack_object_streams"), "{err}");
        }
        modifier.build_with_xref_stream(&packed).unwrap()
    };
    for (name, pack) in PACKERS {
        assert!(
            packed_output(pack, true) == packed_output(pack, false),
            "{name}"
        );
    }
}
