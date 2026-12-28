#[path = "common/pdf.rs"]
mod pdf;
#[path = "common/signer.rs"]
mod signer;

use justpdf_core::PdfDocument;
use justpdf_core::error::JustPdfError;
use justpdf_core::object::{PdfDict, PdfObject};
use justpdf_core::sign::{SigningOptions, detect_signatures, sign_pdf};
use justpdf_core::writer::{
    CompressOptions, DocumentModifier, analyze_pdf, compress_pdf, incremental_save, linearize_pdf,
};
use pdf::pdf;
use signer::{CERT, KEY};

fn common_objects() -> Vec<(u32, String)> {
    vec![
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into()),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Annots [4 0 R] /Contents 6 0 R >>"
                .into(),
        ),
        (
            4,
            "<< /FT /Sig /T (Signature1) /Type /Annot /Subtype /Widget /Rect [0 0 0 0] /P 3 0 R /V 5 0 R >>"
                .into(),
        ),
        (
            5,
            "<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /adbe.pkcs7.detached /ByteRange [0 0 0 0] /Contents <0BADC0DE> >>"
                .into(),
        ),
        (6, "<< /Length 0 >>\nstream\n\nendstream".into()),
    ]
}

fn signed(sig_flags: &str) -> Vec<u8> {
    let mut objects = vec![(
        1,
        format!("<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] {sig_flags} >> >>"),
    )];
    objects.extend(common_objects());
    pdf(&objects)
}

fn signed_with_indirect_acroform() -> Vec<u8> {
    let mut objects = vec![(
        1,
        "<< /Type /Catalog /Pages 2 0 R /AcroForm 7 0 R >>".into(),
    )];
    objects.extend(common_objects());
    objects.push((7, "<< /Fields [4 0 R] /SigFlags 3 >>".into()));
    pdf(&objects)
}

fn modifier(bytes: &[u8]) -> (PdfDocument, DocumentModifier) {
    let doc = PdfDocument::from_bytes(bytes.to_vec()).unwrap();
    let modifier = DocumentModifier::from_document(&doc).unwrap();
    (doc, modifier)
}

fn is_refused<T: std::fmt::Debug>(result: justpdf_core::error::Result<T>) -> bool {
    matches!(result, Err(JustPdfError::SignedDocument))
}

fn acroform(doc: &PdfDocument) -> PdfDict {
    let catalog = doc.resolve(doc.catalog_ref().unwrap()).unwrap();
    match catalog.as_dict().unwrap().get(b"AcroForm").unwrap() {
        PdfObject::Dict(d) => d.clone(),
        PdfObject::Reference(r) => doc.resolve(r).unwrap().as_dict().unwrap().clone(),
        other => panic!("/AcroForm is {other:?}"),
    }
}

fn assert_signature_kept(output: Vec<u8>) {
    let doc = PdfDocument::from_bytes(output).unwrap();
    let form = acroform(&doc);
    assert_eq!(form.get_i64(b"SigFlags"), Some(3));
    let field_ref = match form.get(b"Fields") {
        Some(PdfObject::Array(fields)) => fields[0].as_reference().unwrap().clone(),
        other => panic!("/Fields is {other:?}"),
    };
    let field = doc.resolve(&field_ref).unwrap();
    let sig_ref = field.as_dict().unwrap().get_ref(b"V").unwrap().clone();
    let sig = doc.resolve(&sig_ref).unwrap();
    assert_eq!(
        sig.as_dict().unwrap().get_string(b"Contents"),
        Some(&[0x0B, 0xAD, 0xC0, 0xDE][..])
    );
}

#[test]
fn build_refuses_append_only_and_names_the_opt_in() {
    let (_, modifier) = modifier(&signed("/SigFlags 3"));
    let err = modifier.build().unwrap_err();
    assert!(matches!(err, JustPdfError::SignedDocument), "{err:?}");
    assert!(
        err.to_string().contains("allow_invalidating_signatures"),
        "{err}"
    );
}

#[test]
fn build_with_the_opt_in_keeps_the_signature_and_sig_flags() {
    let (_, mut modifier) = modifier(&signed("/SigFlags 3"));
    modifier.allow_invalidating_signatures();
    assert_signature_kept(modifier.build().unwrap());
}

#[test]
fn processing_an_opted_in_output_again_is_refused_again() {
    let (_, mut modifier) = modifier(&signed("/SigFlags 3"));
    modifier.allow_invalidating_signatures();
    let output = modifier.build().unwrap();
    let (_, again) = self::modifier(&output);
    assert!(is_refused(again.build()));
}

#[test]
fn signatures_exist_without_append_only_is_written() {
    for sig_flags in ["/SigFlags 1", "", "/SigFlags 0"] {
        let (_, modifier) = modifier(&signed(sig_flags));
        assert!(modifier.build().is_ok(), "{sig_flags:?}");
    }
}

#[test]
fn append_only_with_other_bits_is_refused() {
    for sig_flags in [
        "/SigFlags 2",
        "/SigFlags 6",
        "/SigFlags -1",
        "/SigFlags 3.0",
    ] {
        let (_, modifier) = modifier(&signed(sig_flags));
        assert!(is_refused(modifier.build()), "{sig_flags:?}");
    }
}

#[test]
fn an_indirect_acroform_is_read() {
    let (_, modifier) = modifier(&signed_with_indirect_acroform());
    assert!(is_refused(modifier.build()));
}

#[test]
fn an_indirect_sig_flags_is_read() {
    let mut objects = vec![(
        1,
        "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] /SigFlags 7 0 R >> >>".into(),
    )];
    objects.extend(common_objects());
    for sig_flags in ["3", "3.0"] {
        let mut objects = objects.clone();
        objects.push((7, sig_flags.into()));
        let (_, modifier) = modifier(&pdf(&objects));
        assert!(is_refused(modifier.build()), "{sig_flags}");
    }
}

#[test]
fn removing_the_acroform_after_from_document_still_refuses() {
    let (_, mut modifier) = modifier(&signed("/SigFlags 3"));
    let mut catalog = modifier
        .find_object_pub(1)
        .unwrap()
        .as_dict()
        .unwrap()
        .clone();
    catalog.remove(b"AcroForm");
    modifier.set_object(1, PdfObject::Dict(catalog));
    assert!(is_refused(modifier.build()));
}

#[test]
fn build_with_xref_stream_refuses_append_only() {
    let (_, mut modifier) = modifier(&signed("/SigFlags 3"));
    let compressed = modifier.pack_object_streams(100).unwrap();
    assert!(is_refused(modifier.build_with_xref_stream(&compressed)));

    let (_, mut modifier) = self::modifier(&signed("/SigFlags 3"));
    modifier.allow_invalidating_signatures();
    let compressed = modifier.pack_object_streams(100).unwrap();
    assert_signature_kept(modifier.build_with_xref_stream(&compressed).unwrap());
}

#[test]
fn save_refuses_append_only_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("out.pdf");
    let (_, modifier) = modifier(&signed("/SigFlags 3"));
    assert!(is_refused(modifier.save(&path)));
    assert!(!path.exists());

    let (_, mut modifier) = self::modifier(&signed("/SigFlags 3"));
    modifier.allow_invalidating_signatures();
    modifier.save(&path).unwrap();
    assert_signature_kept(std::fs::read(&path).unwrap());
}

#[test]
fn incremental_save_of_a_signed_document_needs_no_opt_in() {
    let source = signed("/SigFlags 3");
    let (doc, mut modifier) = modifier(&source);
    modifier.set_info(b"Title", "after signing");
    let output = incremental_save(&doc, modifier).unwrap();
    assert_eq!(&output[..source.len()], &source[..]);
}

#[test]
fn compress_refuses_append_only_unless_opted_in() {
    let source = signed("/SigFlags 3");
    let options = CompressOptions::preset_low();
    assert!(!options.allow_invalidating_signatures);
    assert!(is_refused(compress_pdf(&source, &options)));

    let options = CompressOptions {
        allow_invalidating_signatures: true,
        ..CompressOptions::preset_low()
    };
    let (output, _) = compress_pdf(&source, &options).unwrap();
    assert_signature_kept(output);

    let (_, _) = compress_pdf(&signed("/SigFlags 1"), &CompressOptions::preset_low()).unwrap();
}

#[test]
fn every_compress_preset_refuses_by_default() {
    for name in ["low", "medium", "high", "extreme"] {
        let options = CompressOptions::from_preset(name).unwrap();
        assert!(!options.allow_invalidating_signatures, "{name}");
    }
}

#[test]
fn analyze_reports_append_only() {
    assert!(
        analyze_pdf(&signed("/SigFlags 3"))
            .unwrap()
            .signatures_append_only
    );
    assert!(
        analyze_pdf(&signed_with_indirect_acroform())
            .unwrap()
            .signatures_append_only
    );
    assert!(
        !analyze_pdf(&signed("/SigFlags 1"))
            .unwrap()
            .signatures_append_only
    );
    assert!(!analyze_pdf(&signed("")).unwrap().signatures_append_only);
}

#[test]
fn linearize_refuses_append_only_unless_opted_in() {
    let doc = PdfDocument::from_bytes(signed("/SigFlags 3")).unwrap();
    assert!(is_refused(linearize_pdf(&doc, false)));
    assert_signature_kept(linearize_pdf(&doc, true).unwrap());

    let doc = PdfDocument::from_bytes(signed("/SigFlags 1")).unwrap();
    assert!(linearize_pdf(&doc, false).is_ok());
}

#[test]
fn a_file_signed_by_sign_pdf_is_refused_by_build() {
    let unsigned = pdf(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        (3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>"),
    ]);
    let (_, modifier) = modifier(&unsigned);
    assert!(modifier.build().is_ok());

    let signed = sign_pdf(&unsigned, KEY, &[CERT], &SigningOptions::default()).unwrap();
    let doc = PdfDocument::from_bytes(signed.clone()).unwrap();
    assert_eq!(detect_signatures(&doc).unwrap().len(), 1);

    let modifier = DocumentModifier::from_document(&doc).unwrap();
    assert!(is_refused(modifier.build()));
    assert!(is_refused(compress_pdf(
        &signed,
        &CompressOptions::preset_low()
    )));
}
