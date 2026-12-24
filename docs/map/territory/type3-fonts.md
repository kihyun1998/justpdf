# Type3 fonts

## What it is
`font::type3` parses a Type3 font dictionary (`/FontBBox`, `/FontMatrix`, `/CharProcs`, `/Encoding /Differences`, `/FirstChar`, `/LastChar`, `/Widths`, `/Resources`) into a `Type3Font`, and maps a character code to its glyph name and CharProc stream. Both renderers draw a Type3 glyph by running its CharProc, which `justpdf-render`'s `type3` module reads through `Type3Font`. The widths and the glyph box go through `width_scale` and `text_space_bbox` instead (*Design model*).

## Governing decisions
**None.** No decision record.

## Design model
Status: from reading the source; no record.

- `parse_type3_font` returns `None` only without a direct `/CharProcs` dictionary; `font_bbox` is `None` unless `/FontBBox` is four numbers, and nothing that draws reads it (#226). `/FontMatrix` is `DEFAULT_FONT_MATRIX` `[0.001 0 0 0.001 0 0]` unless it is six numbers, (`numbers`; the matrix *measured*, `without_a_usable_font_matrix_widths_are_thousandths`). Read as 0, a non-number in the matrix's `a` would leave every glyph without width.
- `/Differences` is read with the general simple-font parser: `parse_encoding_differences` calls `font::parse_differences` (#221). `glyph_name` takes the last entry for a code, as `FontInfo::decode_simple_code` does ([Font encodings](font-encodings.md)), else the name the encoding `/Encoding` or `/BaseEncoding` names gives the code (*measured*, `the_last_difference_for_a_code_names_its_glyph`, `a_named_encoding_names_the_glyphs_differences_leave_out`). Until #226 it took the first and no base.
- The function takes a bare `PdfDict` and does not resolve references: an indirect `/Encoding`, `/CharProcs`, `/Widths` or `/FontMatrix` reads as absent, so a caller passes the dictionary through `resolve_font_entries` first, as both renderers do. A `/CharProcs` entry that is not a reference is dropped (inferred).
- `/FirstChar` and `/LastChar` are cast to `u8` (`as u8`), so a value above 255 wraps (inferred). `get_width` returns 0 outside the range.
- **Widths go through `/FontMatrix` once, in `parse_font_info`** (#312). `parse_widths` multiplies a Type3 font's `/Widths` by `width_scale`, the matrix's `a` × 1000, so `FontInfo::widths` is in 1/1000 text space units for every font and each reader still divides by 1000. Only the horizontal component counts, as ISO 32000-1 Table 112 says of a rotated matrix. A code outside `/Widths` advances 0, as Table 112 says (#482). *Measured* with `/FontMatrix [0.01 0 0 0.01 0 0]`, `/Widths` of 50 and size 10 at x 72:
  - extraction puts `(AB C)` at 72, 77, 82, 87 and `AB` is 10 wide (`tests/type3_font.rs`); before #312, 72, 72.5, 73, 73.5 and 1 (2026-10-11, master at 83a64aa);
  - a glyph in another font after `(AB)` lands at 82 in the raster and the SVG output (`render_font_widths.rs`); before, 73.
- **The glyph box is the font dictionary's `/FontBBox` through the whole `/FontMatrix`** (#312): `text_space_bbox` gives the bounds of its four transformed corners (`Rect::transformed_bounds`, [Page tree](page-tree.md)), so a flipped, skewed or moved box is still covered. A box with no height after that, such as `[0 0 0 0]`, is passed over for the `/FontBBox` of the font's descriptor, through the same matrix. How it becomes a glyph's box is in [Content interpreter](content-interpreter.md).
- **A glyph is drawn as a nested content stream** (#226, `render_type3_glyph` in each renderer), through the path a Form XObject takes: `with_form_or_glyph` and `nested_stream`, which each interpreter has. `Type3Glyphs` holds a font's glyphs and lives in `ResolvedFont`, so once per page; each CharProc is decoded and parsed once, when its code is first shown, and `/Resources` is resolved once per font.
  - Glyph space goes through `/FontMatrix`, then `[Tfs × Tz 0 0 Tfs 0 Ts]` (`Type3Glyphs::start`), the text matrix and the CTM. The advance is the one every font has, so it is not scaled again (*measured*, `a_glyph_goes_through_the_font_matrix_the_text_state_and_the_ctm`).
  - **`d1` anywhere in the CharProc makes the whole glyph a shape** (`CharProc::shape_only`): `sets_colour` operators are ignored in it and in the forms and glyphs it draws, strokes take the fill colour, pattern and alpha (`stroke_as_fill`), and a pattern the text selected stays placed where the text's stream places it, but not in a form or a `d0` glyph the glyph draws (*Known holes*). A tile and a soft mask `/G` form started from there obey their own colours again. With `d0`, or neither, the glyph paints in the colours it sets, starting from the text's, and a pattern it selects is placed in glyph space (*measured*, `render_type3.rs`). `sh` and images still paint after `d1` (inferred, `sets_colour`).
  - Text render modes 3 and 7 paint nothing (`TextState::is_invisible`) and every other mode paints the glyph once: ISO 32000-2 §9.3.6 as MuPDF `pdf-op-run.c` quotes it (read raw 2026-12-24).
  - A code with no name, no CharProc, or one that does not decode or parse draws nothing and advances.
  - A glyph whose stream is already running is skipped, and a glyph counts toward `nesting_depth` — [Content stream recursion](../invariant/content-stream-recursion.md). Names resolve in the font's `/Resources`, then outwards — [resource name scope](../invariant/resource-scope.md).
- **Input bound.** The dictionary comes from the file; nothing here bounds the number of CharProcs or `/Differences` entries beyond the object's size (inferred). A renderer keeps at most 256 parsed CharProcs per font and page.

## Code
- `justpdf-core/src/font/type3.rs` — `parse_type3_font`, `Type3Font`, `Type3Font::get_width`, `Type3Font::glyph_name`, `Type3Font::char_proc`, `Type3Font::resolve_char_proc`, `parse_encoding_differences`, `parse_font_matrix`, `parse_bbox`, `numbers`, `width_scale`, `text_space_bbox`, `parse_char_procs`, `DEFAULT_FONT_MATRIX`
- `justpdf-core/tests/type3_font.rs` — `widths_go_through_the_font_matrix`, `an_indirect_font_matrix_and_its_indirect_elements_are_read`, `without_a_usable_font_matrix_widths_are_thousandths`; `justpdf-core/tests/font_widths.rs` — `a_type3_code_outside_widths_does_not_advance`
- `justpdf-render/src/type3.rs` — `Type3Glyphs`, `Type3Glyphs::glyph`, `CharProc`, `Type3Glyphs::start`, `sets_colour`
- `justpdf-render/src/interpreter.rs`, `justpdf-render/src/svg_device.rs` — `render_type3_glyph`, `shape_only`, the `d0`/`d1` arm of the operator match (no-ops: `Type3Glyphs` reads `d1` before the glyph runs)
- `justpdf-render/src/graphics_state.rs` — `GraphicsState::stroke_as_fill`, `TextState::is_invisible`
- `justpdf-render/tests/render_type3.rs` — the drawing, in both renderers
- `justpdf-render/tests/render_font_widths.rs` — `raster_glyphs_advance_by_indirect_widths`, `raster_type3_glyphs_advance_through_the_font_matrix`, `svg_type3_glyphs_advance_through_the_font_matrix`

## Reference behaviour
- MuPDF `source/pdf/pdf-type3.c`, `pdf_load_type3_font` (read raw 2026-12-23, #312): the same width, `/Widths` × the matrix's `a`, and the same box, `/FontBBox` through the matrix as an axis-aligned rectangle (`fz_transform_rect`). When it draws, `source/fitz/font.c`, `fz_prepare_t3_glyph` (read raw 2026-12-23), it takes a glyph's own `d1` box, and computes the box from the glyph's content where there is no `d1`, where the font's box is invalid or where that box does not hold the `d1` one; justpdf trusts `/FontBBox` ([Redaction](redaction.md), *Known holes*). The loader throws for a font without `/Widths`, `/Encoding` or `/CharProcs`, where justpdf goes on.
- ISO 32000-1 §9.6.5, Table 112 (read raw 2026-12-23): the widths and the box as above. ISO 32000-2 §9.6.4 is not compared.
- PDFium 4.30.0 through pypdfium2, on synthetic pages with drawn CharProcs (*measured* 2026-12-23, #312): the same glyph origins for the matrices `0.01`, `1`, and `0.01` with d or a negative, with c 0.005, and moved by `0.1 -0.2`, and what it paints lies inside the box here. They differ for a matrix that turns by 90° (`[0 0.01 -0.01 0 0 0]`): PDFium still advances 5 pt, where Table 112 and MuPDF's rule give 0.
- Drawing, against MuPDF `pdf-op-run.c` and `font.c` and PDFium `cpdf_renderstatus.cpp` (read raw 2026-12-24, #226). All three paint a `d1` glyph, strokes included, in the text's fill colour. MuPDF and PDFium refuse a glyph while its **font** is running, justpdf while its **stream** is, so a glyph that shows another glyph of its own font is drawn here only.
- PDFium 4.30.0 through pypdfium2 on 33 pages of 14 local PDFs with Type3 fonts (9 by Hancom PDF, 4 by Skia/PDF, 1 by Marp), at 96 dpi (*measured* 2026-12-24, #226): the pixels more than 96 levels from PDFium fell on every page, on the text-heavy ones from 141,288 to 22,957 (Hancom) and from 34,891 to 21 (Skia). What is left on the Hancom pages is mostly strokes under a pixel wide, table rules and the 0.02 em outline its bold glyphs carry, which PDFium widens to a pixel (inferred from the pages and the CharProcs).
- Cost of drawing the glyphs instead of boxes, same pages (*measured* 2026-12-24, Windows x86_64, release, `justpdf render` with process start, minimum of 12 alternating runs): 67 → 108, 57 → 89 and 66 → 76 ms on three pages of mostly Type3 text, 188 → 171 ms on one with little of it.

## Cross-cutting invariants
- [Content stream recursion](../invariant/content-stream-recursion.md), [resource name scope](../invariant/resource-scope.md), [Hidden content keeps its state](../invariant/hidden-content-state.md) — a CharProc is a nested content stream.
- [Font resolution](../invariant/font-resolution.md) — the widths are shared by both paths.

## Blast radius
- [Render interpreter](render-interpreter.md), [Glyph rendering](glyph-rendering.md) — what `nested_stream` or `stream_start` resets reaches every glyph. Widths arrive already in 1/1000 text space units, so the advance must not go through `/FontMatrix` again.
- [SVG renderer](svg-renderer.md) — the same, in its own copy of the interpreter.
- [Content interpreter](content-interpreter.md), [Text extraction](text-extraction.md) — every position after a Type3 glyph follows `width_scale`.
- [Redaction](redaction.md) — the glyph box comes from `text_space_bbox` and the widths; a box made smaller there under-erases (ADR 0004).
- [Font encodings](font-encodings.md) — owns `parse_differences`; a change there changes Type3 glyph names.

## Known holes / open
- Distinct glyphs that each show several others run without a bound but the depth of 11, like forms — [Content stream recursion](../invariant/content-stream-recursion.md). Six, seven and eight glyphs that show each other took 1.6, 7.3 and 54.7 ms in a debug build (*measured* 2026-12-24, #226 check-it).
- An indirect `/Differences` inside `/Encoding` is not resolved, for any simple font, so such a Type3 font names no glyph and draws nothing (inferred, `resolve_font_entries`, `parse_differences`).
- A glyph drawn with an inline image (`BI`) is blank: inline images are not drawn. Tracked: #42. In SVG an `/ImageMask` XObject in a glyph is an opaque black image, not a stencil in the text colour ([SVG renderer](svg-renderer.md)). Until #226 SVG wrote both glyphs as `<text>` (*measured* 2026-12-24, #226 check-it).
- **A pattern the text selected is scaled down with the glyph** where a glyph without `d1` paints before it sets a colour, or a `d1` glyph paints through a form or a `d0` glyph: `stream_start` moves into the glyph, and `PatternSelection` does not keep where the pattern was selected. A 20 pt tile on a 40 pt glyph came out as one mixed colour; a scaled form without any Type3 font does the same (*measured* 2026-12-24, #226 check-it). MuPDF `pdf-op-run.c` keeps the state of the stream that selected the pattern (read raw 2026-12-24).
- A glyph with neither `d0` nor `d1` that sets a colour keeps it, where MuPDF `font.c` paints it in the text's ("Treat as masked"; read raw 2026-12-24).