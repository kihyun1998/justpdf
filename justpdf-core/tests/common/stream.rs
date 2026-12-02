use std::io::Write;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use justpdf_core::object::{PdfDict, PdfObject};

pub const MIB: usize = 1 << 20;

pub fn zlib_of(pattern: &[u8], total: usize) -> Vec<u8> {
    let chunk = pattern.repeat((MIB / pattern.len()).max(1));
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::best());
    let mut left = total;
    while left > 0 {
        let n = left.min(chunk.len());
        enc.write_all(&chunk[..n]).unwrap();
        left -= n;
    }
    enc.finish().unwrap()
}

pub fn filtered(filters: &[&str]) -> PdfDict {
    let mut d = PdfDict::new();
    let names = filters
        .iter()
        .map(|f| PdfObject::Name(f.as_bytes().to_vec()))
        .collect();
    d.insert(b"Filter".to_vec(), PdfObject::Array(names));
    d
}

pub fn empty_doc() -> justpdf_core::PdfDocument {
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let catalog = pdf.len();
    pdf.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");
    let pages = pdf.len();
    pdf.extend_from_slice(b"2 0 obj\n<< /Type /Pages /Kids [] /Count 0 >>\nendobj\n");
    let xref = pdf.len();
    pdf.extend_from_slice(
        format!(
            "xref\n0 3\n0000000000 65535 f \n{catalog:010} 00000 n \n{pages:010} 00000 n \n\
             trailer\n<< /Size 3 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n"
        )
        .as_bytes(),
    );
    justpdf_core::PdfDocument::from_bytes(pdf).unwrap()
}

pub fn image(width: i64, height: i64, color_space: &[u8], bpc: i64, filters: &[&str]) -> PdfDict {
    let mut d = filtered(filters);
    d.insert(b"Subtype".to_vec(), PdfObject::Name(b"Image".to_vec()));
    d.insert(b"Width".to_vec(), PdfObject::Integer(width));
    d.insert(b"Height".to_vec(), PdfObject::Integer(height));
    d.insert(
        b"ColorSpace".to_vec(),
        PdfObject::Name(color_space.to_vec()),
    );
    d.insert(b"BitsPerComponent".to_vec(), PdfObject::Integer(bpc));
    d
}
