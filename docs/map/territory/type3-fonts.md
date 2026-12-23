# Type3 fonts

## What it is
`font::type3` parses a Type3 font dictionary (`/FontBBox`, `/FontMatrix`, `/CharProcs`, `/Encoding /Differences`, `/FirstChar`, `/LastChar`, `/Widths`, `/Resources`) into a `Type3Font`, and maps a character code to its glyph name and CharProc stream. Nothing in product code uses `Type3Font`: the renderers draw a Type3 glyph as a box and never run its CharProc. Product code uses only `width_scale` and `text_space_bbox` from here (*Design model*).

## Governing decisions
**None.** No decision record.

## Design model
Status: from reading the source; no record.

- `parse_type3_font` returns `None` without a four-element `/FontBBox` or a direct `/CharProcs` dictionary. `/FontMatrix` is `DEFAULT_FONT_MATRIX` `[0.001 0 0 0.001 0 0]` unless it is six numbers, and a `/FontBBox` that is not four numbers reads as absent (`numbers`; the matrix *measured*, `without_a_usable_font_matrix_widths_are_thousandths`). Read as 0, a non-number in the matrix's `a` would leave every glyph without width.
- `/Differences` is read with the general simple-font parser: `parse_encoding_differences` calls `font::parse_differences` (#221). `glyph_name` takes the **first** entry for a code (`find`), while `FontInfo::decode_simple_code` takes the last ([Font encodings](font-encodings.md)) (inferred).
- The function takes a bare `PdfDict` and does not resolve references: an indirect `/Encoding`, `/CharProcs`, `/Widths` or `/FontMatrix` reads as absent, and a `/CharProcs` entry that is not a reference is dropped (inferred).
- `/FirstChar` and `/LastChar` are cast to `u8` (`as u8`), so a value above 255 wraps (inferred). `get_width` returns 0 outside the range.
- **Widths go through `/FontMatrix` once, in `parse_font_info`** (#312). `parse_widths` multiplies a Type3 font's `/Widths` by `width_scale`, the matrix's `a` × 1000, so `FontInfo::widths` is in 1/1000 text space units for every font and each reader still divides by 1000. Only the horizontal component counts, as ISO 32000-1 Table 112 says of a rotated matrix. A code outside `/Widths` keeps an advance of one em, not scaled; Table 112 makes it 0. Tracked: #482. *Measured* with `/FontMatrix [0.01 0 0 0.01 0 0]`, `/Widths` of 50 and size 10 at x 72:
  - extraction puts `(AB C)` at 72, 77, 82, 87 and `AB` is 10 wide (`tests/type3_font.rs`); before #312, 72, 72.5, 73, 73.5 and 1 (2026-10-11, master at 83a64aa);
  - a glyph in another font after `(AB)` lands at 82 in the raster and the SVG output (`render_font_widths.rs`); before, 73.
- **The glyph box is the font dictionary's `/FontBBox` through the whole `/FontMatrix`** (#312): `text_space_bbox` gives the bounds of its four transformed corners (`Rect::transformed_bounds`, [Page tree](page-tree.md)), so a flipped, skewed or moved box is still covered. A box with no height after that, such as `[0 0 0 0]`, is passed over for the `/FontBBox` of the font's descriptor, through the same matrix. How it becomes a glyph's box is in [Content interpreter](content-interpreter.md).
- **Input bound.** The dictionary comes from the file; nothing here bounds the number of CharProcs or `/Differences` entries beyond the object's size (inferred).

## Code
- `justpdf-core/src/font/type3.rs` — `parse_type3_font`, `Type3Font`, `Type3Font::get_width`, `Type3Font::glyph_name`, `Type3Font::char_proc`, `Type3Font::resolve_char_proc`, `parse_encoding_differences`, `parse_font_matrix`, `parse_bbox`, `numbers`, `width_scale`, `text_space_bbox`, `parse_char_procs`, `DEFAULT_FONT_MATRIX`
- `justpdf-core/tests/type3_font.rs` — `widths_go_through_the_font_matrix`, `an_indirect_font_matrix_and_its_indirect_elements_are_read`, `without_a_usable_font_matrix_widths_are_thousandths`, `a_code_outside_widths_advances_one_em_whatever_the_font_matrix`
- `justpdf-render/src/interpreter.rs` — the `d0`/`d1` arm of the operator match (no-ops)
- `justpdf-render/tests/render_font_widths.rs` — `raster_glyphs_advance_by_indirect_widths` (a Type3 font with no CharProcs, drawn as boxes), `raster_type3_glyphs_advance_through_the_font_matrix`, `svg_type3_glyphs_advance_through_the_font_matrix`

## Reference behaviour
- MuPDF `source/pdf/pdf-type3.c`, `pdf_load_type3_font` (read raw 2026-12-23, #312): the same width, `/Widths` × the matrix's `a`, and the same box, `/FontBBox` through the matrix as an axis-aligned rectangle (`fz_transform_rect`). When it draws, `source/fitz/font.c`, `fz_prepare_t3_glyph` (read raw 2026-12-23), it takes a glyph's own `d1` box, and computes the box from the glyph's content where there is no `d1`, where the font's box is invalid or where that box does not hold the `d1` one; justpdf trusts `/FontBBox` ([Redaction](redaction.md), *Known holes*). The loader throws for a font without `/Widths`, `/Encoding` or `/CharProcs`, where justpdf goes on.
- ISO 32000-1 §9.6.5, Table 112 (read raw 2026-12-23): the widths and the box as above. ISO 32000-2 §9.6.4 is not compared.
- PDFium 4.30.0 through pypdfium2, on synthetic pages with drawn CharProcs (*measured* 2026-12-23, #312): the same glyph origins for the matrices `0.01`, `1`, and `0.01` with d or a negative, with c 0.005, and moved by `0.1 -0.2`, and what it paints lies inside the box here. They differ for a matrix that turns by 90° (`[0 0.01 -0.01 0 0 0]`): PDFium still advances 5 pt, where Table 112 and MuPDF's rule give 0.

## Cross-cutting invariants
- [Font resolution](../invariant/font-resolution.md) — the widths are shared by both paths.

## Blast radius
- [Render interpreter](render-interpreter.md), [Glyph rendering](glyph-rendering.md) — `d0`/`d1` are no-ops and CharProcs are not run; Type3 rendering would start from `Type3Font::resolve_char_proc`. Both take widths already in 1/1000 text space units, so a CharProc run through `/FontMatrix` must not have its advance scaled again.
- [Content interpreter](content-interpreter.md), [Text extraction](text-extraction.md) — every position after a Type3 glyph follows `width_scale`.
- [Redaction](redaction.md) — the glyph box comes from `text_space_bbox` and the widths; a box made smaller there under-erases (ADR 0004).
- [Font encodings](font-encodings.md) — owns `parse_differences`; a change there changes Type3 glyph names.

## Known holes / open
- No consumer of `Type3Font` in product code, only of the two `/FontMatrix` functions (measured, `git grep parse_type3_font`, 2026-12-23).
- Type3 glyphs are not drawn: CharProcs never run. Tracked: #226.
- `parse_type3_font` does not resolve indirect entries, so a future consumer must resolve them first (inferred).
