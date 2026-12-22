use justpdf_core::PdfDocument;
use justpdf_core::object::PdfObject;

use crate::bytes::contains;

pub fn stream(entries: &str, content: &str) -> String {
    format!(
        "<< /Length {} {entries} >>\nstream\n{content}\nendstream",
        content.len()
    )
}

pub fn assert_not_in_file(output: &[u8], text: &[u8]) {
    assert!(!contains(output, text), "the raw output holds the text");
    let doc = PdfDocument::from_bytes(output.to_vec()).unwrap();
    for r in doc.object_refs() {
        let object = doc.resolve(&r).unwrap();
        if let PdfObject::Stream { dict, data } = &object {
            let decoded = doc.decode_stream(dict, data).unwrap();
            assert!(!contains(&decoded, text), "object {r:?} holds the text");
        }
    }
}
