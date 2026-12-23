use std::io::Write;

pub fn stream_obj(dict_entries: &str, data: &[u8]) -> Vec<u8> {
    let mut o = format!("<< {dict_entries} /Length {} >>\nstream\n", data.len()).into_bytes();
    o.extend_from_slice(data);
    o.extend_from_slice(b"\nendstream");
    o
}

pub fn flate(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

pub fn red_8x8_jpeg() -> Vec<u8> {
    let rgb = [255u8, 0, 0].repeat(64);
    let mut buf = std::io::Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 90)
        .encode(&rgb, 8, 8, image::ExtendedColorType::Rgb8)
        .unwrap();
    buf.into_inner()
}
