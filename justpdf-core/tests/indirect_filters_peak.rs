#[path = "common/alloc.rs"]
mod alloc;
#[path = "common/pdf.rs"]
mod pdf;

use justpdf_core::object::{IndirectRef, PdfObject};
use justpdf_core::{JustPdfError, PdfDocument};

#[global_allocator]
static ALLOCATOR: alloc::Counting = alloc::Counting;

#[test]
fn an_array_of_references_does_not_copy_its_object_once_per_element() {
    let keys: String = (0..2000).map(|i| format!("/K{i} 1 ")).collect();
    let stream = format!(
        "<< /Filter [{}] /DecodeParms [{}] /Length 4 >>\nstream\ndata\nendstream",
        "/Crypt ".repeat(2000),
        "6 0 R ".repeat(2000)
    );
    let bytes = pdf::pdf(&[
        (1, "<< /Type /Catalog >>".to_string()),
        (5, stream),
        (6, format!("<< {keys} >>")),
    ]);
    let doc = PdfDocument::from_bytes(bytes).unwrap();
    let stream_ref = IndirectRef {
        obj_num: 5,
        gen_num: 0,
    };
    let PdfObject::Stream { dict, data } = doc.resolve(&stream_ref).unwrap() else {
        panic!("object 5 is not a stream");
    };
    let (peak, decoded) = alloc::peak_during(|| doc.decode_stream(&dict, &data));
    assert!(matches!(decoded, Err(JustPdfError::LimitExceeded { .. })));
    assert!(peak < 32 << 20, "peak {peak} bytes");
}
