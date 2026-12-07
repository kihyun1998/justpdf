#[path = "common/pdf.rs"]
mod pdf;

use justpdf_core::PdfDocument;
use justpdf_core::annot::redact::apply_redactions;
use justpdf_core::annot::{AnnotationType, get_annotations};
use justpdf_core::error::JustPdfError;
use justpdf_core::page::collect_pages;
use justpdf_core::sign::{SigningOptions, sign_pdf};
use justpdf_core::writer::{DocumentModifier, incremental_save};
use pdf::{CERT, KEY, pdf};

const CONTENT: &str = "BT /F1 12 Tf 72 100 Td (Secret) Tj ET";
const REDACT_AND_NOTE: &str = "/Annots [6 0 R 7 0 R]";
const NOTE_ONLY: &str = "/Annots [7 0 R]";

fn page_with(annots: &str) -> Vec<u8> {
    page("/Contents 4 0 R", "", CONTENT, annots)
}

fn page(contents: &str, filter: &str, content: &str, annots: &str) -> Vec<u8> {
    pdf(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into()),
        (
            3,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] \
                 /Resources << /Font << /F1 5 0 R >> >> {contents} {annots} >>"
            ),
        ),
        (
            4,
            format!(
                "<< /Length {} {filter} >>\nstream\n{content}\nendstream",
                content.len()
            ),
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
    ])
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
