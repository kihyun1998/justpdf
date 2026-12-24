# Premultiplied pixels

## The fact
A tiny-skia pixmap holds colours **multiplied by their alpha**: (200, 0, 0) at alpha 0 is stored as (0, 0, 0, 0), and (100, 100, 0) at alpha 128 as (50, 50, 0, 128). A PDF image, its `/SMask` and a PNG hold colours that are not. Code that fills a pixmap's bytes itself multiplies first, and code that reads them for a straight-alpha format divides. tiny-skia does not check: `Pixmap::from_vec` tests only the length (its doc says "premultiplied RGBA pixels"; read in the local 0.11.4 crate, 2026-12-24).

## Why it is cross-cutting
Several places write or read pixmap bytes without going through a tiny-skia paint, and none calls another (inferred, read 2026-12-24):
- `justpdf-render/src/interpreter.rs`, `render_image` — `image_pixels` gives straight RGBA; an image with an `/SMask` or `/Mask` entry goes through `premultiply`, and any other is opaque, where the two forms are equal.
- `justpdf-render/src/image_pixels.rs`, `image_pixels`, for a stencil — every pixel is the fill colour at alpha 255, or (0, 0, 0, 0), so it needs no multiplication. An alpha between the two would.
- `justpdf-render/src/shading.rs`, `radial_table` — `Color::premultiply`.
- `shading.rs`, `rasterize_triangle` — writes the vertices' colours as they are. That holds only because `components_to_color` gives alpha 255; `PremultipliedColorU8::from_rgba` returns `None` for a channel above its alpha, and the pixel is then left out.
- Readers: `interpreter.rs`, `pixmap_to_mask` (a soft mask's luminosity), and `justpdf-render/src/device.rs`, `raw_rgba` and `encode_jpeg`, which hand the multiplied values on ([Raster device](../territory/raster-device.md), *Known holes*).

The SVG renderer is on the other side: `encode_rgba_to_png` takes straight RGBA, so it must not multiply (`the_svg_renderer_applies_an_images_own_masks`).

## Territories it holds in
- [Render images](../territory/render-images.md) — `premultiply`, `image_pixels`.
- [Render shading](../territory/render-shading.md) — `radial_table`, `rasterize_triangle`, `mask_over`.
- [Render transparency](../territory/render-transparency.md) — `pixmap_to_mask`.
- [Raster device](../territory/raster-device.md) — `raw_rgba`, `encode_jpeg`.

## What a violation looks like
A masked image lightens what is under it, the more so the darker the ground. *Measured* 2026-12-24 at 72 dpi, before the fix:
- a (200, 0, 0) image under an all-0 `/SMask`, or an all-masking `/Mask`, left (200, 0, 0) on black, where (0, 0, 0) is right;
- a (100, 100, 0) image under an `/SMask` of 0x80 gave (227, 227, 127) on white and (100, 100, 0) on black, where PDFium 4.30.0 gives (177, 177, 127) and (50, 50, 0).

On a white ground a fully masked image looks right, because the sum stops at 255. A test on white alone does not catch it: `a_flate_smask_of_zero_hides_the_image_and_of_255_shows_it` passed all along.

## Discovery history
Found and fixed 2026-12-24 while working on #226, in images only.

## Where it will recur
**Code that writes a pixmap's bytes or pixels, or hands them out.** Command: `rg -n 'Pixmap::from_vec|PixmapMut::from_bytes|pixels_mut\(|pixmap\.data(_mut)?\(|PremultipliedColorU8' justpdf-*/src`. A new one is tested with a colour at alpha 0 and at about 128, on a black and on a white ground: `a_fully_masked_image_leaves_the_ground_as_it_is` and `a_half_transparent_image_mixes_with_the_ground` in `justpdf-render/tests/render_images.rs`.
