use justpdf_core::page::collect_pages;
use justpdf_core::{PdfDocument, PdfObject};

pub fn page_content(doc: &PdfDocument, index: usize) -> Vec<u8> {
    let pages = collect_pages(doc).unwrap();
    let page = doc.resolve(&pages[index].page_ref).unwrap();
    let contents = page.as_dict().unwrap().get_ref(b"Contents").unwrap();
    match doc.resolve(contents).unwrap() {
        PdfObject::Stream { dict, data } => doc.decode_stream(&dict, &data).unwrap(),
        other => panic!("/Contents is {other:?}"),
    }
}
