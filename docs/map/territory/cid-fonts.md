# CID fonts (reading Type0)

## What it is
The path that reads Type0 composite fonts and their descendant CIDFont: the encoding CMap (codes to CIDs and the writing mode), the `/W` and `/DW` widths, the `/W2` and `/DW2` vertical metrics, and `/CIDToGIDMap`. The CMap, the widths and the vertical metrics are read in core; `/CIDToGIDMap` is still read by each consumer that needs it.

## Governing decisions
- [ADR 0008](../../adr/0008-predefined-cmaps-are-bundled-in-core.md) — Adobe's predefined CMaps are bundled in core behind the default feature `predefined-cmaps`.
- No record: the spec-over-MuPDF call for CMap decoding was the maintainer's on #303 (2026-10-08) and is written under the design model.

## Design model
Status: from reading the source and the tests, plus the maintainer's judgement on #303.

- **Codes become CIDs in core** (#303). `font::type0_encoding_cmap(font, resolve, decode)` reads a Type0 font's `/Encoding` into an `EncodingCMap`:
  - a predefined CMap's name (`named_cmap`): `Identity-H`/`-V` as an identity two-byte CMap (`EncodingCMap::identity`), and a bundled one by the next item;
  - an embedded CMap stream (`embedded_cmap`): codespace ranges of 1–4 bytes, `cidrange`/`cidchar`, `notdefrange`/`notdefchar`, `/WMode`, and the CMap it uses — `/UseCMap` as an embedded stream (followed at most `MAX_USE_CMAP_DEPTH` = 8 deep, a reference already followed refused) or a name, else the `usecmap` operator's name. The used CMap's mappings come after the CMap's own, and its codespace is taken when the CMap has none (`EncodingCMap::use_cmap`).
  - **The bundled CMaps** (#306, feature `predefined-cmaps`): the 189 files of Adobe's `cmap-resources` outside `deprecated/`, each one zlib stream in `justpdf-core/cmaps/adobe/`, found by name in the sorted table of `encoding_cmap/predefined.rs`. All three routes reach them: `/Encoding`, `/UseCMap` and `usecmap`. `EncodingCMap::parse` reads them as it reads an embedded stream; their own `usecmap` chains are at most 2 deep, and no file has both `usecmap` and a codespace (*measured* 2027-01-01 on the files).
    - Each is parsed on first use and kept for the process, its mappings behind an `Arc` that every font naming it shares, also as the parent of another (*measured*, `a_cmap_is_parsed_once_also_as_the_parent_of_another`). *Measured* 2027-01-01, release, macOS aarch64, on a busy machine: inflating and parsing one takes 0.10 ms of CPU time for `90ms-RKSJ-H`, 3.5 ms for `UniJIS-UCS2-H`, 6.3 ms for `UniGB-UCS2-H` and at most 7.1 ms (`UniCNS-UCS2-H`), 150 ms for all 189 (medians of 7); a later use takes 2.7 µs on average.
    - Adobe's `Identity-H`/`-V` are among the files and map as the built-in ones do (*measured*, `the_built_in_identity_cmaps_map_as_adobes_do`); `named_cmap` uses the built-in ones, which need no feature.
    - Mappings the tests rest on, read from the files: `90ms-RKSJ-H` takes `<20>`–`<7D>` from CID 231, `<829F>`–`<82F1>` from 842 and `<A0>`–`<DF>` from 326, so `A` is 264, `あ` 843 and the half-width `ｱ` 343; `UniJIS-UCS2-H` maps `<3042>` to 843, `<4E9C>` to 1125 and `<2010>` to 662, and `UniJIS-UCS2-V` of these only `<2010>`, to 7893; `UniGB-UCS2-H` maps `<0041>` to 34 and `<4E00>` to 4162.
    - Checked against poppler 26.06.0 and its own copies of the CMaps (*measured* 2027-01-01, `pdftotext -bbox` and `justpdf text --format json` on synthetic pages whose `/W` gives each CID a width): 21,693 codes sampled from 115 horizontal CMaps are as wide as the file's CID makes them. Poppler 26.06.0 lacks 5 of the CMaps, drops some 4-byte codes, and gives the same width for the rest but `<C2AD>` in `UniGB-UTF8-H`, which its older copy does not map.
    - The data costs a release binary that reads fonts 2,626,400 bytes (*measured* 2027-01-01, a probe calling `type0_encoding_cmap`, 499,952 bytes without the feature). What it adds to the package is in [Crate publishing](crate-publishing.md).
  - A CMap with no codespace at all gets `<0000> <FFFF>`, as MuPDF does.
  - Within one CMap a mapping defined later replaces the codes it shares with an earlier one — a broad `cidrange` followed by single-code exceptions is common — as MuPDF's `add_range` does (`Ranges::from_definitions` keeps disjoint segments).
  - A CID past 2³²−1 reads as 0 (`CidRange::cid_of`).
  - `/WMode` in the stream dictionary wins over a `/WMode … def` in the stream, as in MuPDF's `pdf_load_embedded_cmap`.
  - An unknown name, a missing encoding, or a stream that does not decode falls back to Identity-H, the behaviour before #303. Adobe's `deprecated/` CMaps are unknown names, and with `predefined-cmaps` off so is every name but `Identity-H`/`-V`.
  - The parser uses `content::parse_past_deep_operands` as its PostScript tokenizer ([Content stream parsing](content-stream-parsing.md)): an operand nested past the limit, which no CMap operator read here takes, costs the CMap nothing else. Dropping the CMap for it, as the first change of #122 did, read `ABCD` under a one-byte CMap as two codes in text extraction, and redaction left the two glyphs inside its area in the file, both without an error (*measured* 2026-12-24, 65 deep). Before #122 the CMap was read.
- **Strings are split and mapped as ISO 32000 §9.7.6.2–9.7.6.3 says** (`EncodingCMap::next_code`; read in ISO 32000-1:2008 on 2026-10-08, ISO 32000-2 assumed the same and not read, #303): the shortest whole code matching a codespace range, compared **byte by byte** (each byte between the corresponding bytes of the bounds, `Codespace::matches`); a valid code with no mapping takes its notdef mapping, else CID 0; bytes matching no range take the length of the best partial match (the shortest range length when the first byte begins none; else the range with the longest partial match, the shortest such range on a tie; `invalid_code_len`) and their notdef mapping, else CID 0.
  - **Following the spec over MuPDF is the maintainer's judgement** (2026-10-08, #303), made on this comparison: MuPDF (`pdf_decode_cmap`, `pdf_lookup_cmap` in `source/pdf/pdf-cmap.c`, call site in `pdf-op-run.c`, read raw 2026-10-08) compares a code to a range as one number, skips the glyph of a code with no mapping (no advance), does not parse notdef mappings, and takes one byte as code 0 for bytes matching no range. #303's triage brief said "shortest range length, CID 0, as MuPDF does", which matches neither.
  - One behaviour moved for Identity-H: an odd byte left at the end of a string used to be read as a one-byte code; it is now an invalid code (CID 0, its width), as the spec says (#303).
- **Consumers.** Text extraction (`show_string`), the raster renderer and the SVG renderer (`render_text_string`) read Type0 strings through the CMap and look up widths by CID. The raster renderer also selects the glyph by CID (`/CIDToGIDMap`, or a CID-keyed CFF's charset through `cff_cid_to_gid`); a CID past 65535 draws `.notdef` (GID 0) rather than a CID cut to 16 bits (`u16::try_from(cid)` in `render_text_string`). ToUnicode, and the code-32 test for word spacing, stay keyed by the **code**. Each consumer holds the CMap in its own resolved-font struct (`ResolvedFont::encoding` in core, `cid_encoding` in render); `FontInfo` does not carry it, to keep that public struct unchanged (#303). `FontEncoder` reads it too, to write codes at a whole-code length ([Font encodings](font-encodings.md)).
- **Vertical metrics** (#313): `VerticalMetrics::parse` reads `/W2` and `/DW2` of the descendant after `resolve_font_entries` ([Font loading](font-loading.md)) has resolved them, and `VerticalMetrics::get(cid, w0)` gives a glyph's `w1y`, `v_x` and `v_y`. A CID `/W2` does not list gets `/DW2`, `[880 −1000]` without one, and `v_x` = `w0` / 2 (ISO 32000-1 §9.7.4.3). A value that is missing or not a number is 0, and the entries after it stay in place (*measured*, `tests/vertical_writing.rs`). A CID written as a real is rounded, as in `/W` (#516); one outside `u32` is taken as the nearest `u32`, where `/W` wraps it (`a_w2_range_ending_outside_the_cids_covers_those_inside`). Of overlapping entries the first wins, as for `/W` (inferred).
  - They are a type of their own because the public `FontInfo` and `FontWidths` keep their fields, as `EncodingCMap` is (#303), and public so that `justpdf-render` can use them (#324).
  - Filling a short `/DW2` with 880 and −1000 instead left glyphs in the file that PDFium draws inside a redaction area (*measured* 2026-12-22, `/DW2 [900]` and `/DW2 [880 /bad]`).
  - `load_font` reads them only when `EncodingCMap::wmode` is 1.
- **Widths are read in core** (#222), the same for text extraction, both renderers and `FontEncoder`. `font::descendant_font(dict, resolve)` takes the first `/DescendantFonts` element (the array and the element each resolved when indirect, a direct dictionary accepted); `resolve_font_entries` resolves what is indirect in them ([Font loading](font-loading.md)); and `parse_font_info` on a `CIDFontType0`/`CIDFontType2` dictionary returns `FontWidths::CID` (`parse_cid_widths`): both `/W` forms, `/DW` 1000 when absent, and a non-number inside a list 0 wide so the widths after it keep their CIDs — what MuPDF's `pdf_array_get_int` gives (`source/pdf/pdf-font.c`, read raw 2026-10-08, #222).
  - A malformed `c_first c_last w` entry stops `/W` parsing at that point; the entries after it are lost (inferred, `break` in `parse_cid_widths`).
  - `FontWidths::get_width` returns the first `/W` entry that covers a CID, so an earlier entry wins over a later overlapping one (inferred).
  - Before #222 only text extraction read `/W` and `/DW`; it dropped a non-number from a list, shifting the rest by one CID, and read a descendant only when it was a reference, while both renderers advanced every glyph by 1000. A glyph with `/W` 2000 at 10 pt extracted 20.0 wide but rendered a 10-unit placeholder (measured 2026-10-06 on a synthetic Type0 page during #45's triage); `render_cid_widths.rs` now pins the 20-unit box.
  - A descendant reference that does not resolve leaves the Type0 font with its own default widths; before #222 the renderers failed to resolve the whole font and drew none of its text.
- `resolve_type0_descendant` forces `FontInfo::encoding` to `Identity` for a Type0 font and takes the descendant's descriptor when the Type0 dictionary has none. The encoding field then only drives the decoding fallback for a code ToUnicode does not map (inferred).
- **`/CIDToGIDMap` is read in three places**, each on its own: the raster renderer (`parse_cid_to_gid_map`, `parse_cid_gid_stream`), compress subsetting (`cid_font_glyph_ids`, [Font subsetting](font-subsetting.md)) and `FontEncoder` (`cid_to_gid_map`, indexing the stream two bytes per CID). Text extraction does not need it. The old note named two; `FontEncoder` was added by #178.
- **Input bounds.** The CMap stream and the font dictionaries come from the file. Codes are at most 4 bytes and `usecmap` chains at most 8 deep. Nothing bounds the number of codespace ranges, CID ranges, or `/W` and `/W2` entries; `Ranges::from_definitions` sorts the mappings and passes over them once, so a CMap of n mappings costs O(n log n) (inferred); 80,000 single codes listed last first take 52 ms of CPU time, and 80,000 nested ranges 59 ms (*measured* 2027-01-01, release). Inserting each mapping into a sorted vector took 4.7 s and 4.9 s, and 30 ms for the bundled `UniGB-UTF8-H`, which lists its `cidchar` before its `cidrange`, against 5.2 ms.

## Code
- `justpdf-core/src/font/encoding_cmap.rs` — `EncodingCMap`, `EncodingCMap::identity`, `EncodingCMap::next_code`, `EncodingCMap::decode`, `EncodingCMap::is_whole_code`, `EncodingCMap::wmode`, `invalid_code_len`, `CMapCode`, `Codespace`, `CidRange`, `Ranges`, `Ranges::from_definitions`, `type0_encoding_cmap`, `embedded_cmap`, `named_cmap`, `MAX_USE_CMAP_DEPTH`
- `justpdf-core/src/font/encoding_cmap/predefined.rs` — `BUNDLED`, `find`, `read`; tests `every_cmap_beside_the_source_is_bundled_and_read` (every file is in the table, has a codespace and as many mappings as it declares), and the two above
- `justpdf-core/cmaps/adobe/` — the CMap files, Adobe's `LICENSE.md`, and a `README.md` naming the source commit; written by `scripts/pack-cmaps.py`
- `justpdf-core/src/font/vertical_metrics.rs` — `VerticalMetrics`, `VerticalMetrics::parse`, `VerticalMetrics::get`, `VerticalMetric`
- `justpdf-core/src/font/mod.rs` — `descendant_font`, `parse_cid_widths`, `resolve_font_entries`, `CIDWidthEntry`
- `justpdf-core/src/content/interpret.rs` — `resolve_type0_descendant`, `load_font`, `show_string`
- `justpdf-render/src/interpreter.rs` — `parse_cid_to_gid_map`, `parse_cid_gid_stream`, `render_text_string`
- `justpdf-core/tests/cid_cmap.rs` — `a_code_advances_by_the_width_of_the_cid_the_cmap_maps_it_to`, `mixed_one_and_two_byte_codes_split_by_the_codespace`, `an_operand_nested_too_deep_costs_the_cmap_nothing_else`, `identity_h_is_unchanged`, `a_predefined_cmap_splits_one_and_two_byte_codes`, `a_code_advances_by_the_width_of_the_cid_a_predefined_cmap_maps_it_to`
- `justpdf-core/tests/cid_widths.rs` — `both_w_forms_place_the_glyphs`, `an_indirect_width_inside_a_w_list_is_read`, `a_non_number_in_a_w_list_keeps_the_widths_after_it_in_place`, `a_direct_descendant_font_is_read`
- `justpdf-core/tests/vertical_writing.rs` — both `/W2` forms, `/DW2`, `/WMode` in an embedded CMap, spacing and `TJ`, at text extraction, against coordinates worked out by hand
- `justpdf-core/tests/common/type0.rs` — `type0_page`, `cid_font`, `stream`, `round`: the one-page Type0 document the Type0 extraction tests read; `common/to_unicode.rs` adds a ToUnicode CMap to it, and `common/vertical.rs` sets it in vertical writing
- `justpdf-render/tests/render_cid_cmap.rs` — `a_raster_box_is_as_wide_as_the_mapped_cids_width`, `an_svg_placeholder_is_as_wide_as_the_mapped_cids_width`, `the_raster_glyph_comes_from_cid_to_gid_map_at_the_mapped_cid` (the two width tests through an embedded and a predefined CMap)
- `justpdf-render/tests/render_cid_widths.rs` — `a_raster_box_is_as_wide_as_w`, `raster_glyphs_advance_by_both_w_forms`, `an_svg_placeholder_is_as_wide_as_w`
- `scripts/make-cid-cff-fixture.py` — builds the CID-keyed CFF fixtures (`cid-test.cff`, `cid-test-half.cff`) that test CID → GID through a CFF charset ([CFF parser](cff.md))

Measured: the tests in `cid_cmap.rs`, `cid_widths.rs`, `render_cid_cmap.rs` and `render_cid_widths.rs` pass at 88b2a08 (2026-10-30).

## Reference behaviour
- MuPDF `source/pdf/pdf-cmap.c` (`pdf_decode_cmap`, `pdf_lookup_cmap`, `add_range`, `pdf_load_embedded_cmap`) and `pdf-op-run.c`, read raw 2026-10-08 (#303) — the comparison behind following the spec on code splitting, and the source of the later-wins, default-codespace and `/WMode` precedence rules.
- MuPDF `source/pdf/pdf-cmap-load.c` (`pdf_load_builtin_cmap`, `pdf_load_system_cmap`), read raw 2026-10-08 (#306) — predefined CMaps compiled into the build, found by name, and left out by `NO_CJK`.
- MuPDF `source/pdf/pdf-font.c` `pdf_array_get_int`, read raw 2026-10-08 (#222) — a non-number in a `/W` list is 0.
- MuPDF `source/pdf/pdf-font.c` (`load_cid_font`'s `/W2` and `/DW2` loop), read raw 2026-12-22 (#313) — a non-number or a missing value is 0, in `/DW2` too.
- ISO 32000-1:2008 §9.7.6.2–9.7.6.3, read 2026-10-08 (#303), and §9.7.4.3, read 2026-12-22 (#313). ISO 32000-2 §9.7 not compared.

## Cross-cutting invariants
- [Font resolution](../invariant/font-resolution.md) — the CMap and widths are shared since #303 and #222; GID mapping is still read per consumer.
- [Integers written as reals](../invariant/integers-written-as-reals.md) — the CIDs in `/W` and `/W2`.

## Blast radius
- [Content interpreter](content-interpreter.md), [Text extraction](text-extraction.md), [Glyph rendering](glyph-rendering.md), [SVG renderer](svg-renderer.md) — all split strings with `next_code` and advance by CID widths; a change in either moves glyphs on every path at once, and a consumer that splits on its own would drift.
- [Font loading](font-loading.md) — `parse_font_info` fills CID widths; it and `VerticalMetrics::parse` rely on `resolve_font_entries` having resolved the entries they read.
- [Font subsetting](font-subsetting.md) — reads `/CIDToGIDMap` on its own and rewrites `/W`; a different reading of the map here keeps or drops other glyphs.
- [Font encodings](font-encodings.md) — `FontEncoder` writes codes at the length `is_whole_code` accepts and reads `/CIDToGIDMap` on its own.
- [CJK font embedding](cjk-font-embedding.md) — this path reads the Identity-H Type0 fonts the writing side makes; a writer change must still decode here.
- [Redaction](redaction.md) — erases per glyph by the CID width this path gives; a width too small under-erases (ADR 0004).

## Known holes / open
- `predefined-cmaps` cannot be turned off from a crate above core ([Crate layering](crate-layering.md)).
- A Type0 font without ToUnicode extracts raw bytes; there is no CID → Unicode step through the character collection. Tracked: #328.
- What is left of vertical writing is under the holes of [Text extraction](text-extraction.md), [Render interpreter](render-interpreter.md) and [SVG renderer](svg-renderer.md).
- Word spacing (Tw) is added to any code 32, also a two-byte one. Tracked: #324.
- A malformed range entry in `/W` drops every entry after it (inferred).
