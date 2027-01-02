use justpdf_core::PdfDocument;
use justpdf_core::annot::redact::apply_redactions;
use justpdf_core::error::JustPdfError;
use justpdf_core::writer::{DocumentModifier, incremental_save};

pub fn result_that_changes_nothing(source: &[u8]) -> Result<(), JustPdfError> {
    let doc = PdfDocument::from_bytes(source.to_vec()).unwrap();
    let apply = || {
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        let result = apply_redactions(&mut modifier, &doc, 0);
        (result, modifier)
    };
    assert_eq!(incremental_save(&doc, apply().1).unwrap(), source);
    let untouched = DocumentModifier::from_document(&doc).unwrap();
    let (result, modifier) = apply();
    assert_eq!(modifier.build().unwrap(), untouched.build().unwrap());
    result
}
