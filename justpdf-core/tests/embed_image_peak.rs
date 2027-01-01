#[path = "common/alloc.rs"]
mod alloc;
#[path = "common/png.rs"]
mod png;

use justpdf_core::writer::{DocumentBuilder, embed_png};

#[global_allocator]
static ALLOCATOR: alloc::Counting = alloc::Counting;

#[test]
fn the_pixels_of_a_png_with_transparency_are_held_once() {
    const SIDE: usize = 700;
    let rows = vec![0; (1 + SIDE.div_ceil(8)) * SIDE];
    let chunks: [(&[u8; 4], &[u8]); 2] = [(b"PLTE", &[0; 6]), (b"tRNS", &[0])];
    let data = png::png((SIDE as u32, SIDE as u32), (1, 3), false, &chunks, &rows);

    let mut builder = DocumentBuilder::new();
    let (peak, embedded) = alloc::peak_during(|| embed_png(&mut builder, &data));
    embedded.unwrap();
    let rgba_and_alpha = 5 * SIDE * SIDE;
    let codecs = 1 << 20;
    assert!(peak > rgba_and_alpha, "peak {peak} bytes");
    assert!(peak < rgba_and_alpha + codecs, "peak {peak} bytes");
}
