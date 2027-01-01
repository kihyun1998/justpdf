//! PDF digital signature support (Phase 6.3).
//!
//! Provides signature detection, verification, and creation.

mod appearance;
mod byterange;
mod cert;
mod detect;
mod sign_pdf;
mod timestamp;
mod types;
mod verify;

pub use detect::detect_signatures;
pub use sign_pdf::sign_pdf;
pub use timestamp::{create_timestamp_request, parse_timestamp_response};
pub use types::*;
pub use verify::verify_signature;

use crate::error::Result;
use crate::object::PdfObject;
use crate::parser::PdfDocument;

/// Whether the document says its signatures survive only an append: bit 2,
/// AppendOnly, of `/AcroForm /SigFlags` (ISO 32000-1 Table 219). A full rewrite
/// of such a document is refused unless the caller opts in.
pub fn signatures_append_only(doc: &PdfDocument) -> bool {
    let Some(acroform) = crate::form::parse::acroform_dict(doc).ok().flatten() else {
        return false;
    };
    let flags = match acroform.get(b"SigFlags") {
        Some(PdfObject::Reference(r)) => doc.resolve(r).ok(),
        other => other.cloned(),
    };
    flags
        .and_then(|flags| flags.as_i64())
        .is_some_and(|flags| flags & 2 != 0)
}

/// High-level: detect and verify all signatures in a PDF.
pub fn verify_all_signatures(doc: &PdfDocument) -> Result<Vec<VerificationResult>> {
    let signatures = detect_signatures(doc)?;
    let pdf_data = doc.raw_data().to_vec();
    let mut results = Vec::new();
    for sig in &signatures {
        results.push(verify_signature(&pdf_data, sig)?);
    }
    Ok(results)
}
