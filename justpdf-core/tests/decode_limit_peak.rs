#[path = "common/alloc.rs"]
mod alloc;
#[path = "common/stream.rs"]
mod stream;

use justpdf_core::JustPdfError;
use justpdf_core::image::decode_image;
use justpdf_core::object::{PdfDict, PdfObject};
use justpdf_core::stream::decode_stream;
use stream::{MIB, empty_doc, filtered, image, zlib_of};

#[global_allocator]
static ALLOCATOR: alloc::Counting = alloc::Counting;

const LIMIT: usize = 100 * MIB;

fn ccitt_columns(columns: i64) -> PdfDict {
    let mut p = PdfDict::new();
    p.insert(b"K".to_vec(), PdfObject::Integer(-1));
    p.insert(b"Columns".to_vec(), PdfObject::Integer(columns));
    let mut d = filtered(&["CCITTFaxDecode"]);
    d.insert(b"DecodeParms".to_vec(), PdfObject::Dict(p));
    d
}

#[test]
fn a_bomb_is_refused_with_peak_memory_near_the_limit() {
    let cases = [
        (
            "Flate, 400 MiB of zeros",
            zlib_of(&[0], 400 * MIB),
            filtered(&["FlateDecode"]),
        ),
        (
            "RunLength after Flate, 256 MiB of zeros",
            zlib_of(&[129, 0], 4 * MIB),
            filtered(&["FlateDecode", "RunLengthDecode"]),
        ),
        (
            "CCITT, one byte, 200,000,000 columns",
            vec![0xFF],
            ccitt_columns(200_000_000),
        ),
    ];
    for (name, data, dict) in &cases {
        assert!(200 * data.len() < LIMIT, "{name}: {} bytes", data.len());
        let (peak, result) = alloc::peak_during(|| decode_stream(data, dict));
        eprintln!("{name}: peak {} MiB", peak / MIB);
        assert!(peak <= LIMIT * 7 / 4, "{name}: peak {} MiB", peak / MIB);
        assert!(
            matches!(result, Err(JustPdfError::DecodeLimitExceeded { .. })),
            "{name}: not refused"
        );
    }

    let image_len = 4000 * 10_000 * 3;
    let dict = image(
        4000,
        10_000,
        b"DeviceRGB",
        8,
        &["FlateDecode", "RunLengthDecode"],
    );
    let data = zlib_of(&[129, 0], 4 * MIB);
    let doc = empty_doc();
    let (peak, result) = alloc::peak_during(|| decode_image(&data, &dict, &doc));
    eprintln!("image, RunLength after Flate: peak {} MiB", peak / MIB);
    assert!(peak <= image_len * 7 / 4, "image: peak {} MiB", peak / MIB);
    assert!(
        matches!(result, Err(JustPdfError::DecodeLimitExceeded { limit, .. }) if limit == image_len),
        "image: not refused at the image size"
    );
}
