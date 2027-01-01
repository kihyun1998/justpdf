#[path = "../../justpdf-core/tests/common/adobe.rs"]
mod adobe;
#[path = "../../justpdf-core/tests/common/exif.rs"]
mod exif;
#[path = "../../justpdf-core/tests/common/jpeg.rs"]
mod jpeg;
#[path = "../../justpdf-core/tests/common/png.rs"]
mod png;

use adobe::adobe;
use exif::{exif, orientation};
use jpeg::flat_jpeg;
use justpdf_core::writer::{DocumentBuilder, PageBuilder, embed_jpeg, embed_png};
use justpdf_core::{IndirectRef, PdfDocument, Result};
use justpdf_render::{RenderOptions, render_page_to_pixmap};
use png::png;

type Embed = fn(&mut DocumentBuilder, &[u8]) -> Result<(String, IndirectRef)>;

/// Odd, so that a cell has a pixel in its exact middle.
const CELL: f64 = 21.0;
const COLUMNS: usize = 2;
const ROWS: usize = 3;
const UPRIGHT: [[u8; COLUMNS]; ROWS] = [[20, 60], [100, 140], [180, 220]];

/// The page filled by the image over a blue background.
fn page_with(embed: Embed, data: &[u8], columns: usize, rows: usize) -> PdfDocument {
    let (width, height) = (columns as f64 * CELL, rows as f64 * CELL);
    let mut doc = DocumentBuilder::new();
    let (name, image) = embed(&mut doc, data).unwrap();
    let mut page = PageBuilder::new(width, height);
    page.set_fill_rgb(0.0, 0.0, 1.0);
    page.fill_rect(0.0, 0.0, width, height);
    page.add_image(&name, image);
    page.draw_image(&name, 0.0, 0.0, width, height);
    doc.add_page(page);
    PdfDocument::from_bytes(doc.build().unwrap()).unwrap()
}

/// The colour at the middle of each cell, row by row from the top.
fn cells(doc: &PdfDocument, columns: usize, rows: usize) -> Vec<[u8; 3]> {
    let pixmap = render_page_to_pixmap(doc, 0, &RenderOptions::default()).unwrap();
    let middle =
        |cell: usize, cells: usize, side: u32| (cell as f64 + 0.5) * f64::from(side) / cells as f64;
    (0..rows * columns)
        .map(|cell| {
            let x = middle(cell % columns, columns, pixmap.width) as u32;
            let y = middle(cell / columns, rows, pixmap.height) as u32;
            let at = ((y * pixmap.width + x) * 4) as usize;
            [pixmap.data[at], pixmap.data[at + 1], pixmap.data[at + 2]]
        })
        .collect()
}

fn assert_cells(got: &[[u8; 3]], expected: &[[u8; 3]], what: &str) {
    assert_eq!(got.len(), expected.len(), "{what}");
    let close = |a: &[u8; 3], b: &[u8; 3]| (0..3).all(|i| a[i].abs_diff(b[i]) <= 2);
    assert!(
        got.iter().zip(expected).all(|(a, b)| close(a, b)),
        "{what}: {got:?} is not {expected:?}"
    );
}

fn upright_cells() -> Vec<[u8; 3]> {
    UPRIGHT.concat().into_iter().map(|gray| [gray; 3]).collect()
}

/// `UPRIGHT` as a camera stores it under an EXIF orientation: where the 0th
/// row and the 0th column of the stored image are on the upright one (TIFF
/// 6.0, *Orientation*).
fn stored(orientation: u16, segments: &[u8]) -> Vec<u8> {
    let (rows_from, columns_from) = [
        ("top", "left"),
        ("top", "right"),
        ("bottom", "right"),
        ("bottom", "left"),
        ("left", "top"),
        ("right", "top"),
        ("right", "bottom"),
        ("left", "bottom"),
    ][usize::from(orientation) - 1];
    let is_turned = orientation >= 5;
    let (rows, columns) = if is_turned {
        (COLUMNS, ROWS)
    } else {
        (ROWS, COLUMNS)
    };
    let grays: Vec<[u8; 1]> = (0..rows * columns)
        .map(|cell| {
            let (mut x, mut y) = (0, 0);
            for (side, steps) in [(rows_from, cell / columns), (columns_from, cell % columns)] {
                match side {
                    "top" => y = steps,
                    "bottom" => y = ROWS - 1 - steps,
                    "left" => x = steps,
                    _ => x = COLUMNS - 1 - steps,
                }
            }
            [UPRIGHT[y][x]]
        })
        .collect();
    let blocks: Vec<&[u8]> = grays.iter().map(|gray| &gray[..]).collect();
    flat_jpeg(0xC0, columns, &blocks, segments)
}

#[test]
fn every_orientation_is_drawn_upright() {
    for value in 1..=8 {
        for segment in [orientation(value), exif(false, 0x0112, 3, 1, value)] {
            let doc = page_with(embed_jpeg, &stored(value, &segment), COLUMNS, ROWS);
            let what = format!("orientation {value}");
            assert_cells(&cells(&doc, COLUMNS, ROWS), &upright_cells(), &what);
        }
    }
}

#[test]
fn every_jpeg_kind_that_is_embedded_shows_its_colours() {
    let gray: &[&[u8]] = &[&[40], &[200]];
    let red_and_gray: &[&[u8]] = &[&[76, 85, 255], &[120, 128, 128]];
    let black_and_white: &[&[u8]] = &[&[0, 0, 0, 255], &[0, 0, 0, 0]];
    let inverted: &[&[u8]] = &[&[255, 255, 255, 0], &[255, 255, 255, 255]];
    let inverted_ycck: &[&[u8]] = &[&[0, 128, 128, 0], &[0, 128, 128, 255]];
    let grays = [[40; 3], [200; 3]];
    let ink = [[0; 3], [255; 3]];
    for (what, jpeg, expected) in [
        ("gray", flat_jpeg(0xC0, 2, gray, &[]), grays),
        ("SOF1", flat_jpeg(0xC1, 2, gray, &[]), grays),
        ("progressive", flat_jpeg(0xC2, 2, gray, &[]), grays),
        ("fill bytes", flat_jpeg(0xC0, 2, gray, &[0xFF, 0xFF]), grays),
        (
            "YCbCr",
            flat_jpeg(0xC0, 2, red_and_gray, &[]),
            [[254, 0, 0], [120; 3]],
        ),
        ("CMYK", flat_jpeg(0xC0, 2, black_and_white, &[]), ink),
        ("Adobe CMYK", flat_jpeg(0xC0, 2, inverted, &adobe(0)), ink),
        (
            "Adobe YCCK",
            flat_jpeg(0xC0, 2, inverted_ycck, &adobe(2)),
            ink,
        ),
    ] {
        let doc = page_with(embed_jpeg, &jpeg, 2, 1);
        assert_cells(&cells(&doc, 2, 1), &expected, what);
    }
}

#[test]
fn every_png_kind_shows_its_colours() {
    const GRAY: u8 = 0;
    const RGB: u8 = 2;
    const PALETTE: u8 = 3;
    const GRAY_ALPHA: u8 = 4;
    const RGBA: u8 = 6;
    const BLUE: [u8; 3] = [0, 0, 255];
    let palette: (&[u8; 4], &[u8]) = (b"PLTE", &[200, 30, 10, 20, 180, 40]);
    let with_palette = [palette];
    let with_clear_palette: [(&[u8; 4], &[u8]); 2] = [palette, (b"tRNS", &[255, 0])];
    let red_green = [[200, 30, 10], [20, 180, 40]];
    let wide = |rows: &[u16]| -> Vec<u8> {
        let samples = rows.iter().flat_map(|sample| sample.to_be_bytes());
        std::iter::once(0).chain(samples).collect()
    };
    type Case<'a> = (
        &'a str,
        (u8, u8),
        bool,
        &'a [(&'a [u8; 4], &'a [u8])],
        Vec<u8>,
        [[u8; 3]; 2],
    );
    let cases: Vec<Case> = vec![
        (
            "gray",
            (8, GRAY),
            false,
            &[],
            vec![0, 40, 200],
            [[40; 3], [200; 3]],
        ),
        (
            "gray 1",
            (1, GRAY),
            false,
            &[],
            vec![0, 0b0100_0000],
            [[0; 3], [255; 3]],
        ),
        (
            "gray 2",
            (2, GRAY),
            false,
            &[],
            vec![0, 0b0110_0000],
            [[85; 3], [170; 3]],
        ),
        (
            "gray 4",
            (4, GRAY),
            false,
            &[],
            vec![0, 0x3C],
            [[51; 3], [204; 3]],
        ),
        (
            "gray 16",
            (16, GRAY),
            false,
            &[],
            wide(&[0x2800, 0xC8FF]),
            [[40; 3], [200; 3]],
        ),
        (
            "RGB",
            (8, RGB),
            false,
            &[],
            vec![0, 200, 30, 10, 20, 180, 40],
            red_green,
        ),
        (
            "RGB interlaced",
            (8, RGB),
            true,
            &[],
            vec![0, 200, 30, 10, 0, 20, 180, 40],
            red_green,
        ),
        (
            "RGB 16",
            (16, RGB),
            false,
            &[],
            wide(&[200 << 8, 30 << 8, 10 << 8, 20 << 8, 180 << 8, 40 << 8]),
            red_green,
        ),
        (
            "RGBA",
            (8, RGBA),
            false,
            &[],
            vec![0, 200, 30, 10, 255, 20, 180, 40, 0],
            [red_green[0], BLUE],
        ),
        (
            "gray and alpha",
            (8, GRAY_ALPHA),
            false,
            &[],
            vec![0, 40, 255, 200, 0],
            [[40; 3], BLUE],
        ),
        (
            "gray and alpha 16",
            (16, GRAY_ALPHA),
            false,
            &[],
            wide(&[40 << 8, 0xFFFF, 200 << 8, 0]),
            [[40; 3], BLUE],
        ),
        (
            "palette 8",
            (8, PALETTE),
            false,
            &with_palette,
            vec![0, 0, 1],
            red_green,
        ),
        (
            "palette 1",
            (1, PALETTE),
            false,
            &with_palette,
            vec![0, 0b0100_0000],
            red_green,
        ),
        (
            "palette with alpha",
            (4, PALETTE),
            false,
            &with_clear_palette,
            vec![0, 0x01],
            [red_green[0], BLUE],
        ),
        (
            "gray with a transparent value",
            (8, GRAY),
            false,
            &[(b"tRNS", &[0, 200])],
            vec![0, 40, 200],
            [[40; 3], BLUE],
        ),
        (
            "gray 2 with a transparent value",
            (2, GRAY),
            false,
            &[(b"tRNS", &[0, 2])],
            vec![0, 0b0110_0000],
            [[85; 3], BLUE],
        ),
        (
            "gray 16 with a transparent value",
            (16, GRAY),
            false,
            &[(b"tRNS", &[200, 1])],
            wide(&[200 << 8, (200 << 8) + 1]),
            [[200; 3], BLUE],
        ),
        (
            "RGB with a transparent colour",
            (8, RGB),
            false,
            &[(b"tRNS", &[0, 20, 0, 180, 0, 40])],
            vec![0, 200, 30, 10, 20, 180, 40],
            [red_green[0], BLUE],
        ),
    ];
    for (what, kind, is_interlaced, chunks, rows, expected) in cases {
        let data = png((2, 1), kind, is_interlaced, chunks, &rows);
        let doc = page_with(embed_png, &data, 2, 1);
        assert_cells(&cells(&doc, 2, 1), &expected, what);
    }
}
