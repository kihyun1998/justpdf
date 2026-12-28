# Compress images (re-encoding and downscaling)

## What it is
Decodes each image XObject, works out a target size from the largest size it is drawn at on a page (CTM), resizes it, and re-encodes it as an RGB JPEG. The image is replaced only when the JPEG is smaller than the stream's encoded bytes.

## Governing decisions
**None.** `dev/pdf-compress-wasm-design.md` §7 records the skips this stage applies (CMYK JPEG skipped for colour-conversion risk, images with an SMask skipped because JPEG has no alpha, inline images not handled, a larger result not replaced). It is a design doc, not a decision record; how far the code follows it is under Design model.

## Design model
- **Which images**: every stream in the modifier with `/Subtype /Image` (`recompress_images`), whether or not a page draws it. Inline images (`BI`…`EI`) are not touched.
- **Skipped** (`should_skip_image`): an encoded stream smaller than `skip_below_bytes`; an image whose `/ColorSpace` is the *name* `DeviceCMYK` or `CMYK`; and an image a JPEG cannot stand in for (`can_become_jpeg`, next item). `image_info` reads a name for the colour space, directly or by reference (#489), and assumes `DeviceRGB` for an array, so an `[/ICCBased N=4]` space is not skipped as CMYK — it is converted to RGB and re-encoded (inferred). Until #489 an image whose `/ColorSpace` refers to `/DeviceCMYK` was converted too (*measured* 2026-12-28; pinned by `a_cmyk_image_is_not_recompressed_however_its_space_is_named`), and one whose `/Width` or `/Height` is a reference was skipped.
- **A JPEG cannot stand in for** (`can_become_jpeg`, shared with [Compress grayscale](compress-grayscale.md)):
  - an `/ImageMask` stencil, its flag direct or by reference, and an image with `/SMask`;
  - an image whose `/Mask` is a colour-key array, direct or by reference: its ranges are in the original samples, and a lossy JPEG no longer matches them (maintainer decision on #421, 2026-12-02; for a reference, 2026-12-22, during its implementation). A `/Mask` that refers to a stencil stream does not stop the image;
  - an image with a non-zero `/SMaskInData`, whose opacity is inside the JPEG 2000 data (maintainer decision of 2026-12-22, during the implementation of #421). Pinned with a codestream that has no opacity channel, so the test shows that the key is read, not what a real one would have lost;
  - an image whose data is in an external file (`/F`): the bytes in the stream are to be ignored (ISO 32000-1 Table 5; the same decision).
- **Decoding** runs the whole filter chain before the codec (`image::decode_image`, #229), so a `[/FlateDecode /DCTDecode]` image is recompressed (`compression_recompresses_a_flate_wrapped_jpeg`). References inside the image dictionary resolve against the **original** `PdfDocument`, not the modifier (inferred from the `doc` argument).
- **Pixels become RGB through `DecodedImage::to_rgb8`** (#46), so Indexed, 1/2/4/16-bit and array-colour-space images keep their colours; `to_rgb_pixels` only resizes (Lanczos3). Before #46 a 16-bit RGB image panicked (`Invalid buffer length: expected 6 got 12`) and a 64 × 64 Indexed image was skipped (measured 2026-10-06, #46; pinned by `compressing_a_sixteen_bit_image_does_not_panic` and `a_compressed_indexed_image_keeps_its_colours`).
- **Target size** (`compute_target_dimensions_with_ctm`): with a measured display size, effective DPI is the larger of `pixels / (points / 72)` over the two axes; above `max_image_dpi` both axes scale down to it. An image drawn in several places takes **the largest width and the largest height seen**, each axis on its own (`collect_image_display_sizes`). With no measured size it falls back to a pixel budget: the longer side is capped at `max_dpi × 14` pixels when `max_dpi ≥ 72`; below 72 every image scales by `max_dpi / 72`.
- **Display sizes** are collected from page content only: `q`/`Q`/`cm` are tracked and each `Do` of a name in the page's own `/XObject` resources records the CTM's unit-square size (`collect_image_display_sizes`, `extract_xobject_map`, `multiply_matrix`). Forms, annotation appearances and inherited `/Resources` contribute nothing.
- **A page whose content cannot be read whole** (content that does not parse, such as an operand nested past the limit, [Content stream parsing](content-stream-parsing.md), or what [Page content assembly](../invariant/page-content-assembly.md) lists, #138) shows no sizes, so every image it can reach keeps its pixel size and is only re-encoded (`ImageDisplaySizes::unknown`, `reachable_from_resources`; maintainer decision, 2026-12-24, #122). Reach is every reference followed from the page's `/Resources`, or from those it inherits: forms, patterns and the rest. Until then the image took the size another page draws it at: 600 × 600 became 150 × 150 (*measured* 2026-12-24). An image only in one of the page's annotation appearances is sized as on any other page.
- **Quality**: `jpeg_quality`, or 75 when it is `None`. So setting only a DPI still re-encodes every eligible image.
- **The replacement dictionary is the original one with the entries about the samples changed** (`jpeg_image`, shared with [Compress grayscale](compress-grayscale.md); maintainer decision on #421, 2026-12-02):
  - replaced: `/Width`, `/Height`, `/BitsPerComponent` (8), `/ColorSpace`, `/Filter` (`/DCTDecode`), `/Length`;
  - removed: `/DecodeParms`; `/Decode`, which `to_rgb8` has already applied, given directly or by reference, or which a JPX image does not have (#489: until then it was applied, and the JPEG showed the changed colours in PDFium too, *measured* 2026-12-28); `/DL`, the decoded length of the old data (maintainer decision of 2026-12-22);
  - kept: every other key, among them `/OC`, a stencil `/Mask`, `/Interpolate`, `/Intent`, `/Metadata`, `/Alternates` and `/StructParent`.

  The two lists were checked against ISO 32000-1 Tables 5 and 89; ISO 32000-2 was not read for it. Of the keys there that describe the encoded data, `/FFilter` and `/FDecodeParms` mean nothing without `/F`, and a zero `/SMaskInData` means nothing outside JPEG 2000, so they are kept like any other. Until #421 the dictionary was built from eight keys: a masked image became opaque and an image hidden by `/OC` became visible (dictionary *measured* 2026-10-30, effect inferred).
- **Input bounds**: nothing in this stage bounds an image's width, height or decoded size; it converts whatever `decode_image` returns ([Image decoding](image-decoding.md)). The image count is the number of image streams in the file.

## Code
- `justpdf-core/src/writer/compress.rs` — `recompress_images`, `should_skip_image`, `can_become_jpeg`, `jpeg_image`, `compute_target_dimensions_with_ctm`, `compute_target_dimensions`, `collect_image_display_sizes`, `ImageDisplaySizes`, `reachable_from_resources`, `multiply_matrix`, `extract_xobject_map`, `to_rgb_pixels`, `encode_jpeg_rgb`, `test_compress_medium_with_image`, `test_compress_high_downscale`, `test_compress_skip_small_image`, `test_safety_no_replace_if_larger`, `test_ctm_dpi_calculation`, `test_ctm_full_page_image`, `test_ctm_within_budget`, `test_ctm_fallback_no_display_size`, `test_multiply_matrix`, `test_images_a_page_that_does_not_parse_reaches_keep_their_size`, `test_images_of_a_page_read_through_references_are_sized_by_it`
- `justpdf-core/tests/image_decode.rs` — `compression_recompresses_a_flate_wrapped_jpeg`
- `justpdf-core/tests/compress_image_dict.rs` — both stages: the keys kept, replaced and removed, the images left alone, an image whose filters (#443) or size and depth (#489) are references, and the `/Decode` of a JPX image (#489)
- `justpdf-render/tests/render_image_colour.rs` — `compressing_a_sixteen_bit_image_does_not_panic`, `a_compressed_indexed_image_keeps_its_colours`, `compression_applies_decode_exactly_once`

## Reference behaviour
**None.** No record compares the result with Ghostscript's downsampling.

## Cross-cutting invariants
- [Image pixel layout](../invariant/image-pixel-layout.md) — samples become RGB through `DecodedImage::to_rgb8`.
- [Shared object rewrite](../invariant/shared-object-rewrite.md) — `recompress_images` downscales an image object for the page draws it measured only. Tracked: #300
- [Page content assembly](../invariant/page-content-assembly.md) — `collect_image_display_sizes` reads through `page_ops`.
- [Filter parameters](../invariant/filter-parameters.md) — `jpeg_image` removes the original's.
- [Indirect dictionary values](../invariant/indirect-dictionary-values.md) — `can_become_jpeg` and `image_info` follow references (#421, #489).

## Blast radius
- [Image decoding](image-decoding.md) — this stage trusts `image_info` (name-only colour space, `has_smask`) and the shape of `decode_image`'s output; a change there changes what is skipped and what is converted.
- [Content stream parsing](content-stream-parsing.md) — the display size depends on `cm` operands parsing as numbers; a non-number operand counts as 0.
- [Compress grayscale](compress-grayscale.md) — runs next on the JPEG this stage wrote; `can_become_jpeg` and `jpeg_image` serve both stages, so a skip or a kept key changed there changes both.
- [Compress dedup](compress-dedup.md) — runs later; two images that shared bytes before can be re-encoded to equal bytes and merged.
- [Optional content](optional-content.md) — the replacement keeps `/OC`, so an image an OCG hides stays hidden after compression.
- [Compress presets](compress-presets.md) — `jpeg_quality`, `max_image_dpi` and `skip_below_bytes` mean what this stage does with them.
- [Content interpreter](content-interpreter.md) — the walk that #139 and #300 decided to move display-size collection onto (Form recursion, CTM, form `/Resources`). The day this stage calls it, it inherits that interpreter's rules — [Content stream recursion](../invariant/content-stream-recursion.md) and [Resource scope](../invariant/resource-scope.md) — and what it does not report (images are not interpreted there today).
- [Render annotations](render-annotations.md), [Form flatten](form-flatten.md) — measuring `/AP` appearances (#300) means mapping each onto its `/Rect` as `annot::placement` does for both; a second mapping written here would disagree with them.

## Known holes / open
- Only the *name* `DeviceCMYK` or `CMYK` is skipped, so CMYK in an array space such as ICCBased is converted to RGB, against the design doc's "CMYK JPEG — skip" (inferred). No issue tracks this.
- `compute_target_dimensions` is `#[allow(dead_code)]`; only `test_compute_target_dimensions_no_limit` and `test_compute_target_dimensions_with_limit` call it.
- Sizes inside form XObjects do not count. Measured 2026-10-08 on #139 (`preset_high`, 1200 × 1200 gray image): drawn at 1 in on the page and 8 in inside a form, it is cut to 150 × 150 (18.75 dpi where the form draws it); drawn at 8 in inside a form only, it has no measured size, and the pixel-budget fallback keeps 1200 × 1200. Decided on #139: an image referenced from anything other than a page's own `/XObject` resources drops its page-measured size and takes the fallback (the guard font subsetting uses). The guard is not built for images: `object_referrers` is called by font subsetting and unused-resource removal only (grep, 2026-12-22). Tracked: #300. Measuring sizes inside forms and `/AP` appearances narrows the guard. Tracked: #300. The shared content interpreter with a form hook that both issues waited for has landed (#207, closed 2026-10-08; `content/interpret.rs`, `InterpretOptions::enter_forms`); `compress.rs` does not call it yet (grep, 2026-10-30).
