use justpdf_core::PdfDocument;
use justpdf_core::sign::{SigningOptions, sign_pdf, verify_all_signatures};
use justpdf_core::writer::modify::{DocumentModifier, incremental_save};

use crate::signer::{CERT, KEY};

pub type Write = fn(&[u8]) -> Vec<u8>;

pub fn saved(pdf: &[u8]) -> Vec<u8> {
    let doc = PdfDocument::from_bytes(pdf.to_vec()).unwrap();
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    let nth = format!("save over {} bytes", pdf.len());
    modifier.set_info(b"Title", &nth);
    incremental_save(&doc, modifier).unwrap()
}

pub fn signed(pdf: &[u8]) -> Vec<u8> {
    sign_pdf(pdf, KEY, &[CERT], &SigningOptions::default()).unwrap()
}

pub fn assert_signatures_verify(case: &str, doc: &PdfDocument, count: usize) {
    let results = verify_all_signatures(doc).unwrap();
    assert_eq!(results.len(), count, "{case}");
    for result in results {
        assert!(result.digest_valid, "{case}: {:?}", result.validity);
        assert!(result.signature_valid, "{case}: {:?}", result.validity);
    }
}
