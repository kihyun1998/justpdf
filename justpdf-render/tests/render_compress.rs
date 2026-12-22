mod common;

use common::{Plain, Stream, pdf, pixels};
use justpdf_core::PdfDocument;
use justpdf_core::writer::compress::{CompressOptions, compress_pdf};

#[test]
fn pages_sharing_resources_still_draw_their_text() {
    let doc = pdf(&[
        Plain("<< /Type /Catalog /Pages 2 0 R >>"),
        Plain("<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 100 100] >>"),
        Plain("<< /Type /Page /Parent 2 0 R /Resources 7 0 R /Contents 5 0 R >>"),
        Plain("<< /Type /Page /Parent 2 0 R /Resources 7 0 R /Contents 6 0 R >>"),
        Stream("", "BT /F1 40 Tf 10 40 Td (Wi) Tj ET"),
        Stream("", "BT /F2 40 Tf 10 40 Td (Wi) Tj ET"),
        Plain("<< /Font << /F1 8 0 R /F2 9 0 R >> >>"),
        Plain("<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>"),
        Plain("<< /Type /Font /Subtype /Type1 /BaseFont /Times-Roman >>"),
    ]);
    let (compressed, _) = compress_pdf(doc.raw_data(), &CompressOptions::preset_medium()).unwrap();
    let compressed = PdfDocument::from_bytes(compressed).unwrap();

    for page in 0..2 {
        let before = pixels(&doc, page);
        assert!(before.iter().any(|&v| v != 255), "page {page} draws text");
        assert!(pixels(&compressed, page) == before, "page {page} changed");
    }
}
