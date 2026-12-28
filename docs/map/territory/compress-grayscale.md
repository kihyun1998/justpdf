# Compress grayscale

## What it is
Turns colour image XObjects into grayscale JPEGs at a fixed quality of 65, and rewrites the RGB and CMYK colour operators in page content streams as gray operators.

## Governing decisions
**None.** `dev/pdf-compress-wasm-design.md` §7 records that grayscale is reached only through an option flag and no preset turns it on; the code follows it (`preset_*`, read at 88b2a08). It is a design doc, not a decision record.

## Design model
- **Images** (`convert_images_to_grayscale`): every stream with `/Subtype /Image`, after image recompression has run, so a JPEG that stage just wrote is decoded and re-encoded again. Skipped: a colour space whose name is `DeviceGray`, an image a JPEG cannot stand in for (`can_become_jpeg`, [Compress images](compress-images.md)), an image `decode_image` cannot decode, and an image already gray by `DecodedImage::is_gray` (one component in DeviceGray, CalGray or an ICCBased standing in for one). Unlike [Compress images](compress-images.md) it does **not** skip CMYK, ignores `skip_below_bytes`, and does not downscale (inferred, read at 88b2a08).
- Pixels go through `DecodedImage::to_rgb8`, then Rec.601 weights (`0.299 R + 0.587 G + 0.114 B`) (#46). A one-component colour image (Indexed, Separation) is converted. Until #46 the pixels were grouped by the name-only component count, so an array colour space was read as RGB.
- The image is replaced only when the gray JPEG is smaller than the stream's encoded bytes. The replacement dictionary comes from `jpeg_image`, with `/ColorSpace /DeviceGray`; [Compress images](compress-images.md) lists what is replaced, removed and kept. No counter reports an image this stage skips.
- **Content** (`rewrite_color_operators_to_gray`): only `rg`/`RG`/`k`/`K` are rewritten, to `g`/`G`; CMYK goes to RGB as `(1 − c)(1 − k)` and so on, then Rec.601. `sc`/`SC`/`scn`/`SCN`, `cs`/`CS`, shadings and inline images are left as they are. Only streams a page's `/Contents` names are rewritten; colours inside form XObjects, patterns and annotation appearances stay.
- A rewritten stream is re-encoded with Flate at the best level whatever its filter was (`DecodeParms` dropped), and is written even if larger. A stream with no colour operator is left byte-identical.
- Operators other than the four are written back with `ContentOp::write_to`, so they read back the same (`test_grayscale_keeps_other_operators_unchanged`, #29). Before #29 its own `write_operand` did not escape names, rounded reals to 4 decimal places, and kept only `"BI "` of an inline image.
- New gray values are written by `write_gray`: rounded to 4 decimal places, then through `object::write_real` (always a decimal point, NaN → `0.0`, ±Inf → ±`f32::MAX`) (`test_gray_values_read_back_as_reals`). Before #29 a value close to an integer was written as an integer and others with `{:.4}`, so an infinite input became `inf g` — [Object syntax roundtrip](../invariant/object-syntax-roundtrip.md).
- **A page's content is read as one** ([Page content assembly](../invariant/page-content-assembly.md)). What a page not read whole looks like is under Known holes.
- **A stream is rewritten in place where the page's streams, each parsed alone, give the operators of the joined content** (`ops_by_stream`), so a stream several pages share is still written once. Otherwise an operator's operands stand in the stream before it, or an array or a string runs across the boundary, and the page gets its whole rewritten content in one new stream of its own. So does a page that shares a coloured stream with a page left as it is, whose streams must not change. Until #138 each stream was rewritten alone and the parser dropped the operands left over at its end: `… 1 0 0` followed by a stream `rg …` came out as `rg` without operands (*measured* 2026-12-28).
- The gray weights are Rec.601, while the renderer's luminosity soft masks use Rec.709 (`0.2126`, `0.7152`, `0.0722` in `Coverage::of`, `justpdf-render/src/image_pixels.rs`, and `pixmap_to_mask`, `interpreter.rs`).
- **Input bounds**: none of its own; it handles every image stream and every page content stream, at whatever size they decode to. A page of several streams that sets one of the four colours is parsed twice, once joined and once stream by stream; one that gets a stream of its own is read and parsed once more.

## Code
- `justpdf-core/src/writer/compress.rs` — `convert_images_to_grayscale`, `encode_jpeg_gray`, `rewrite_color_operators_to_gray`, `contents_streams`, `ops_by_stream`, `has_device_color`, `gray_stream`, `operand_to_f64`, `rgb_to_gray_from_operands`, `cmyk_to_gray_from_operands`, `write_gray`, `pdf_with_referenced_color_space`, `test_grayscale_conversion_reduces_size`, `test_grayscale_roundtrip_valid`, `test_grayscale_leaves_images_with_referenced_color_space`, `test_gray_values_read_back_as_reals`, `test_grayscale_keeps_other_operators_unchanged`, `test_grayscale_disabled`, `test_grayscale_text_only_noop`, `test_grayscale_converts_a_page_read_through_references`, `test_grayscale_leaves_a_page_not_read_whole_in_colour`, `test_grayscale_keeps_operands_in_the_stream_before_their_operator`, `test_grayscale_rewrites_a_stream_pages_share_once`, `test_grayscale_leaves_a_shared_stream_another_page_shows_as_text`
- `justpdf-core/tests/compress_image_dict.rs` — both stages, listed in [Compress images](compress-images.md)
- `justpdf-render/tests/render_image_colour.rs` — `compression_applies_decode_exactly_once`

## Reference behaviour
**None.**

## Cross-cutting invariants
- [Object syntax roundtrip](../invariant/object-syntax-roundtrip.md) — `ContentOp::write_to` and `write_real`.
- [Image pixel layout](../invariant/image-pixel-layout.md) — the image path reads samples through `DecodedImage::to_rgb8`.
- [Page content assembly](../invariant/page-content-assembly.md) — `rewrite_color_operators_to_gray` reads through `page_content`.
- [Filter parameters](../invariant/filter-parameters.md) — a rewritten content stream drops the original's.
- [Indirect dictionary values](../invariant/indirect-dictionary-values.md) — `can_become_jpeg` and `image_info` follow references (#421, #489).

## Blast radius
- [Content stream parsing](content-stream-parsing.md) — the rewrite is only as faithful as `parse_content_stream` plus `ContentOp::write_to`; an operand the parser drops or a form `write_to` changes is lost from the page.
- [Compress images](compress-images.md) — runs first and writes the JPEG this stage re-decodes; it shares `can_become_jpeg` and `jpeg_image`, so a skip or a kept key changed there changes both.
- [Render transparency](render-transparency.md) — the other side of the luminance formula mismatch (Rec.709 there, Rec.601 here).
- [Compress presets](compress-presets.md) — no preset sets `grayscale`; only WASM `compress_advanced`, the CLI and callers do.

## Known holes / open
- `test_grayscale_conversion_reduces_size` checks the size only `if stats.images_grayscaled > 0`, so it passes when nothing is converted.
- `test_grayscale_leaves_images_with_referenced_color_space` adds its colour space through the modifier, so the reference does not resolve in the original document `decode_image` reads, and decoding fails. The test passes for that reason, not the one its doc comment gives ("pixel data does not hold three or four bytes per pixel"), which #46 made stale (inferred, read at 88b2a08).
- Colours in form XObjects, patterns and `sc`/`scn` stay in colour, so a "grayscale" output can still show colour (inferred).
- A page that cannot be read whole stays in colour, all its streams included, while its images turn gray, without an error (*measured* 2026-12-24, #122, for an operand nested 65 deep; until #138 the page's other streams turned gray too).
