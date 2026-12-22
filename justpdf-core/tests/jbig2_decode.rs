//! `image::decode_image` decodes `JBIG2Decode` images through justbig2 under
//! an allocation limit.

use justpdf_core::error::JustPdfError;
use justpdf_core::image::{DecodedImage, decode_image};
use justpdf_core::object::{PdfDict, PdfObject};

fn segment(number: u32, seg_type: u8, data: &[u8]) -> Vec<u8> {
    let mut b = number.to_be_bytes().to_vec();
    b.extend_from_slice(&[seg_type, 0x00, 1]);
    b.extend_from_slice(&(data.len() as u32).to_be_bytes());
    b.extend_from_slice(data);
    b
}

/// A blank page: page information, end of page.
fn blank_page(width: u32, height: u32) -> Vec<u8> {
    let mut info = [width.to_be_bytes(), height.to_be_bytes()].concat();
    info.extend_from_slice(&[0; 11]);
    [segment(0, 48, &info), segment(1, 49, &[])].concat()
}

fn decode_jbig2(data: &[u8]) -> Result<DecodedImage, JustPdfError> {
    let mut d = PdfDict::new();
    d.insert(b"Width".to_vec(), PdfObject::Integer(8));
    d.insert(b"Height".to_vec(), PdfObject::Integer(8));
    d.insert(b"Filter".to_vec(), PdfObject::Name(b"JBIG2Decode".to_vec()));
    decode_image(data, &d)
}

#[test]
fn a_blank_page_decodes_white() {
    let image = decode_jbig2(&blank_page(8, 8)).unwrap();
    assert_eq!((image.width, image.height), (8, 8));
    assert_eq!(image.data, [0xFF; 64]);
}

#[test]
fn a_page_past_the_limit_is_refused_before_it_allocates() {
    match decode_jbig2(&blank_page(200_000, 100_000)).unwrap_err() {
        JustPdfError::StreamDecode { filter, detail } => {
            assert_eq!(filter, "JBIG2Decode");
            assert!(detail.contains("allocation limit exceeded"), "{detail}");
        }
        other => panic!("{other:?}"),
    }
}
