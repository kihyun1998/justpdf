# SVG renderer

## What it is
Outputs a page as an SVG document. It is not a device but a **second interpreter**: it has its own operator dispatch, font resolution, content assembly, XObject, image and ExtGState handling, and shares with the raster side only the `graphics_state` types, `ResourceScopes`, the `optional_content` helpers and `image_pixels`.

## Governing decisions
**None.** [ADR-0006](../../adr/0006-breaking-changes-are-allowed-before-1-0.md) keeps `svg_device` a public module; it does not decide its behaviour.

## Design model
Read from the source and the issues cited; no record states it.

- **What it leaves out** (re-verified, `SvgRenderer::execute_op`): shadings (`sh`, commented "skip for now") are skipped; pattern names are recorded in the state but never used, so a pattern fill paints in the fill colour; soft masks (`/SMask` in an ExtGState) and transparency groups are not read; annotations are not drawn (neither `render_page_to_svg` nor `svg_device.rs` reads `/Annots`). The `defs` field comment mentions "gradients" but there is no gradient code.
- **Every page starts with a white `<rect>`** the page's size (`build_svg`); there is no background option.
- Resource names resolve through the same scope stack as the raster side (`ResourceScopes`) — [resource name scope](../invariant/resource-scope.md).
- A Form XObject or a Type3 glyph is skipped when its stream is already running (`running_streams`), and when `nesting_depth > MAX_NESTING_DEPTH` (`with_form_or_glyph`) — [Content stream recursion](../invariant/content-stream-recursion.md).
- **Each helper that builds attributes returns them led by a space** (`svg_transform_attr`, `transform_attr`, `stroke_attrs`, `opacity_attrs`, `clip_attr`, `blend_mode_attr`), so an element's format string joins them with no separator of its own. Until #417 `svg_transform_attr` had no leading space and every stroked path was malformed XML (`stroke-miterlimit="10"transform=…`; measured 2026-12-22, roxmltree 0.21.2: "expected a whitespace not 't'"). Pinned by `tests/render_svg_xml.rs`.
- **Text becomes `<text>` elements, not glyph outlines** (`render_text_string`), but for a [Type3 font](type3-fonts.md), whose glyphs are the elements their CharProcs draw (`render_type3_glyph`, #226), so that text cannot be selected. The character is the ToUnicode mapping of the code; without ToUnicode, the code itself when it is below 128. A code with neither draws a rectangle placeholder `/Widths` wide. The element carries a position, a `font-family` from `/BaseFont` and a size taken from the matrix's y scale, so rotated or skewed text is drawn upright and `Tz` does not reach the glyphs (*Known holes*). A simple font's `/Encoding` is not read for this. Tracked: #297
- Its `resolve_xobject` passes image streams raw to `decode_image`, as the raster side does (#229). Until #229 it decoded every non-DCT image first, and a Flate image XObject produced no `<image>` element (measured 2026-10-06, #229).
- **An image is a PNG of the pixels the raster side draws** (`image_pixels`, #42; [Render images](render-images.md)): inline images, stencils in the fill colour and transparent elsewhere, and an image's own `/SMask`, or else its `/Mask`, as the PNG's alpha, which is not multiplied into the colours ([Premultiplied pixels](../invariant/premultiplied-pixels.md)). The fill colour is rounded as for a path (`fill_rgb`). Pinned by the tests of the *SVG* section of `tests/render_images.rs`, which decode the PNG and check its pixels and place; how a viewer paints it is not tested. Until #42 an inline image had no element, a stencil was an opaque black and white image, and the masks were ignored (*measured* 2026-12-24).
- Its `cs`/`CS` resolve colour spaces like the raster interpreter's (`colour_space`, #231). Until #231 its own `cs_from_name` fell back to DeviceGray for any other name, so even a resource naming `/DeviceRGB` filled black (measured 2026-10-06, #231).
- `gs` applies `/Font [font size]` through `select_font_ref`, the same rule as the raster interpreter ([Render interpreter](render-interpreter.md), #238), plus `LW`, `LC`, `LJ`, `ML`, `ca`, `CA` and `BM` (re-verified, `apply_extgstate`). Until #238 the font was ignored: with no prior `Tf` the text emitted no `<text>`; after `/F1 12 Tf` (Helvetica, width 500) it stayed Helvetica with advance 6 instead of Courier's 7.2; a `gs` font absent from `/Font` (Times-Roman 20) was drawn as the previous Helvetica 12 (measured 2026-10-07, #238).
- Optional content OFF in the default configuration is not emitted, by the same decision as the raster side (`optional_content`, #218) — [optional content](optional-content.md). `MP`, `DP`, `BMC` and tags other than `/OC` stay no-ops.
- **Each clip is one `<clipPath>` whose own `clip-path` names the clip in force before it** (`apply_clip`), so naming the last one gives the intersection of all (SVG 1.1 §14.3.5, read raw 2026-12-22). `q`/`Q` and forms save and restore the name (`active_clip_id`). Until #418 a clip replaced the one before: `q 0 0 100 200 re W n 50 0 150 200 re W n … re f Q` painted x 100–200 (measured 2026-10-30 with the CLI at `88b2a08`).
  - The chain is as long as the clips in force, and nothing bounds it. Measured 2026-12-22 in headless Edge 159, `0 0 50 100 re W n` repeated with no `Q`: 3,000 and 5,000 clips draw; 10,000 gave no screenshot in two runs (cause not found); 20,000 (a 2.76 MB SVG) end in `Abnormal renderer termination.` Before #418 the clips were not chained and 20,000 drew. Accepted by the maintainer for #418: a cap would have to drop clips and draw the page wrong.
- **The clip and the blend mode go on a `<g>` around each element, with no `transform`** (`clipped`). Two rules of SVG force it:
  - A `<clipPath>` is placed in the user space of the element that refers to it, that element's `transform` included (§14.3.5). Until #418 the element carried both, so a clip was transformed twice: `0 0 100 30 re W n` left the top of a 100 × 100 page painted instead of the bottom (measured 2026-12-22, Edge); only `<text>`, which has no `transform`, was clipped in the right place (measured, `render_svg_clip.rs` before the change).
  - A `clip-path` makes a stacking context (CSS Masking 1, read raw 2026-12-22), so a blend mode inside the `<g>` would not reach the page. This is why the `<g>` holds one element and not every element under the clip.
  - Measured 2026-12-22, Edge against the raster at 72 dpi: ten 100 × 100 pages (strokes, fills, an image, text, a form, nested, disjoint, even-odd and blended clips) agree on where every clip falls. They differ only in glyph shapes and in the rectangle drawn for a code without Unicode.
- **A Form XObject is clipped to its `/BBox`**, by the rule the raster side follows ([Render clipping](render-clipping.md), #365), which also says which boxes do not clip. `render_form_xobject` puts the four corners through `/Matrix`, the CTM and the page transform itself and hands `apply_clip` a path in page coordinates, with no `transform`, so its rounding is at most 0.00005 pt at any scale; a `W` clip is written in its own units with the `transform`. How a box combines with the other clips, and ends with the form, is in the `<clipPath>` item above. A box with no width or height hides the whole form.
  - Until #486 the box was not read: a form with `/BBox [0 0 20 20]` filling a 100 × 100 page showed at (50, 50) (measured 2026-12-22, Edge).
  - Measured 2026-12-22, headless Edge 159 against the raster at 72 dpi, twelve 100 × 100 pages (plain, `/Matrix` with a CTM, rotated, rotated under a skew, nested, a clip in force, content after the `Do`, no `/BBox`, a short one, reversed corners, no width, no area): no pixel differs by more than 64 in any channel.
- **A matrix coefficient is written to nine significant digits of the longer component of its column** (`transform_attr`, `fmt_unit_vector`), so its error stays a fraction of what the matrix draws and the rounding noise of a product is written as 0. The translation, and a column 100,000 or longer, keep `fmt_f`'s four decimals. No exponent is written.
  - Until #486 every coefficient had four decimals, so a matrix with a small scale put paths, images and `W` clips in the wrong place, while `<text>`, whose position is computed before it is written, stayed right. With the box clip written through such a matrix, content the box covers was cut. Measured 2026-12-22 in headless Edge at 72 dpi, painted pixels with that, as it is now, and before the box clip: an image at scale 0.00124 9,409 / 10,000 / 10,000; text at 0.00014 0 / 110 / 110; text at 0.00004 0 / 339 / 339; an A4 image at 0.0283465 500,394 / 500,990 / 500,990.
  - Page 1 of `testpdf.pdf`, `test_medium.pdf` and `interest_free_loans_brochure.pdf` grew by 128, 20 and 20 bytes with #486, box clip included (measured 2026-12-22).
- **When `W`/`W*` take effect** is in [Clip timing](../invariant/clip-timing.md); here it is `pending_clip` and `paint_path`.
- `nested_stream`, which runs forms and Type3 glyphs, floors the state stack like the raster interpreter (#128): an unmatched `Q` in a form cannot pop the caller's state, and the stack and clip-id stack are unwound to their depth on entry afterwards. Until #418 the current path leaked into the form ([Content stream recursion](../invariant/content-stream-recursion.md)): `0 0 100 30 re /Fm Do f` painted the rectangle inside the form (measured, `a_form_does_not_paint_the_path_the_page_has_begun`). Until #128 a form with content `q` moved what followed by the form's `/Matrix` (measured, #128: the next fill's transform `matrix(1,0,0,-1,50,200)` where `…,0,200)` is right). Pinned by `svg_*` in `tests/render_stream_floor.rs`.
- What bounds the input: the same as the raster interpreter's content (nothing in the renderer), and each image is embedded as a base64 PNG of the size `image_pixels` gives, its own or its larger mask's, with no cap below `image::rgba_len` (inferred, `render_image`).

## Code
- `justpdf-render/src/svg_device.rs` — `SvgRenderer`, `SvgRenderer::new`, `SvgRenderer::render_page`, `build_svg`, `execute_ops`, `execute_op`, `select_font`, `select_font_ref`, `resolve_font`, `get_page_content`, `concat_content_streams`, `pending_clip`, `paint_path`, `apply_clip`, `rect_path`, `rect_corners`, `quad_path`, `clipped`, `svg_transform_attr`, `transform_attr`, `fmt_unit_vector`, `stroke_attrs`, `fill_path`, `stroke_path`, `fill_and_stroke_path`, `do_xobject`, `resolve_xobject`, `render_image`, `render_form_xobject`, `with_form_or_glyph`, `nested_stream`, `render_type3_glyph`, `apply_extgstate`, `fill_rgb`, `colour_space`, `render_text_string`
- Tests calling `render_page_to_svg` (command: `rg -l render_page_to_svg justpdf-render/tests`): `render_cid_cmap.rs`, `render_cid_widths.rs`, `render_colour_spaces.rs`, `render_extgstate_font.rs`, `render_font_widths.rs`, `render_image_colour.rs`, `render_images.rs`, `render_optional_content.rs`, `render_recursion.rs`, `render_resources.rs`, `render_rotation.rs`, `render_stream_floor.rs`, `render_svg_clip.rs` (where each element's clip falls, worked out from the parsed XML), `render_svg_xml.rs`, `render_test.rs`, `render_type3.rs`

## Reference behaviour
**None.**

## Cross-cutting invariants
- [Image pixel layout](../invariant/image-pixel-layout.md)
- [Page content assembly](../invariant/page-content-assembly.md)
- [Font resolution](../invariant/font-resolution.md)
- [Content stream recursion](../invariant/content-stream-recursion.md)
- [resource name scope](../invariant/resource-scope.md)
- [Hidden content keeps its state](../invariant/hidden-content-state.md)
- [Clip timing](../invariant/clip-timing.md)

## Blast radius
- [Type3 fonts](type3-fonts.md) — `type3.rs` reads the glyphs for both interpreters; the code that runs them is a copy here.
- [Render interpreter](render-interpreter.md) — the same operators are dispatched there; a fix made on the raster side does not reach this copy.
- [Optional content](optional-content.md) — `optional_content` decides `BDC` sections and XObject `/OC` here as on the raster side.
- [Image decoding](image-decoding.md), [ToUnicode](tounicode.md), [Color spaces](color-spaces.md) — the decoded pixel layout, the Unicode it writes as text, and the colour conversion are taken from them unchanged.
- [Render API](render-api.md) — `render_page_to_svg` sizes the document from `page_frame`.
- [CLI](cli.md) — `render -F svg` and `convert` hand this output to users as a file.

## Known holes / open
- Path coordinates, those of a `W` clip included, are rounded to four decimals before the matrix scales them (`fmt_f`), so a path in very small units under a large scale moves, and one shorter than 0.00005 units vanishes (inferred). A form's box was written that way while #486 was in work: `/BBox [0 0 0.0033333333 0.0033333333]` at scale 30,000 left 9,801 of 10,000 pixels, and `[0 0 0.00004 0.00004]` at 2,500,000 left none; in page coordinates both leave 10,000 (measured 2026-12-22, Edge).
- Shadings, ExtGState soft masks, transparency groups and annotations are not drawn (above).
- Text without ToUnicode ignores the font's `/Encoding`. Tracked: #297
- Text turned by 90° through its matrix is written upright, and `50 Tz` and `200 Tz` give the same `<text>` as `100 Tz` (*measured* 2026-12-24 at 89f8256; Type3 glyphs follow both). Tracked: #523
- Vertical writing is drawn as a horizontal run. Tracked: #324
