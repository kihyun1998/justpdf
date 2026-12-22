# Redaction (applying redactions)

## What it is
Applies a page's Redact annotations (`apply_redactions`): filters the page content inside each **redaction area** (GLOSSARY), appends filled cover rectangles, and removes the Redact annotations. The promise it is held to is an **applied redaction** (GLOSSARY, [ADR 0004](../../adr/0004-redaction-never-under-erases.md)): nothing that would paint inside an area can be recovered from the file. The code at HEAD does not keep that promise; the gap is below.

## Governing decisions
- [ADR 0004 — Redaction never under-erases](../../adr/0004-redaction-never-under-erases.md): the promise and the rules for text, paths, images, Form XObjects, optional content, other annotations and incremental save, and the shared interpreter. The code predates it; #203, which tracked the gaps, is closed and split into #209, #210, #211, #212, #214 and #215 (geometry and the other rules), beside #39 and #213, which are built.
- [ADR 0005 — Sanitizing removes unpainted text by category](../../adr/0005-sanitizing-removes-unpainted-text-by-category.md): what redaction leaves alone. **Unpainted text** (metadata, bookmarks, attachments, scripts, annotation text) has no position for an area to decide, so [Sanitize](sanitize.md) removes it by category and redaction does not.

## Design model
### ADR 0004's rules against the code at HEAD
| ADR 0004 rule | At 88b2a08 | Evidence | Tracked |
|---|---|---|---|
| Text erased per glyph, glyph box through the text rendering matrix and the CTM | **Not built.** A whole `BT…ET` block is removed when the start point of any of its text-showing operators is inside an area | `filter_content_ops`; measured below | #209 |
| `Tr 3` text erased the same way | Only as a side effect: the block rule ignores `Tr` (inferred) | `filter_content_ops` | #209 |
| `/ActualText`, `/Alt` on marked content enclosing an erased glyph removed | **Not built**; `BMC`/`BDC` are passed through | `filter_content_ops` | #215 |
| Vector paths and shadings painting inside the area removed | **Not built**: paths and `sh` are kept | measured below | #210 |
| Image pixels in the area overwritten, image re-stored | **Not built**: a `Do` or `BI` whose box overlaps an area is removed whole | `filter_content_ops` | #211 |
| Form XObjects entered and filtered per call | **Not built**: a form's `Do` is treated as an image (removed whole on overlap, never entered) | `filter_content_ops` | #214 |
| Optional content judged by geometry, not visibility | Holds: the filter never reads `/OC` (inferred) | `filter_content_ops` | — |
| Other annotations overlapping the area removed; widgets detached; `/Thumb` removed | **Not built**: only Redact annotations are removed | `apply_redactions` | #212 |
| Incremental save refused after applying redactions | Absent at 88b2a08; holds since #213: `incremental_save` returns `RedactionsApplied` for a modifier on which `apply_redactions` applied a Redact annotation (*measured*, `tests/redaction_incremental_save.rs`) | `writer/modify.rs — incremental_save`; `apply_redactions` | #213 (built) |
| Glyph positions from the interpreter text extraction uses | The shared interpreter exists (`content/interpret.rs — interpret`, `ContentVisitor`, `Glyph` with its `quad`), and text extraction uses it (`text/mod.rs`); `redact.rs` does not | grep: `interpret(` has no caller in `annot/` | #207 (built), #209 |
| Nothing recoverable from the file | **Not held** for what the rules above leave in the new content. The replaced content itself stayed in the output at 88b2a08; since #39 it does not (*The replaced content*, below) | `tests/redaction_incremental_save.rs` | #39 (built) |
| Structure tree `/Alt`, `/ActualText` | Out of ADR 0004's scope; not touched | — | #215 |
| Drawing `OverlayText` | Out of ADR 0004's scope; `RedactInfo::overlay_text` is read and never used (`dead_code`) | `RedactInfo` | — |

Measured 2026-10-30 at 88b2a08 with a scratch probe (`add_annotation` of a Redact, then `apply_redactions`, then `build`):
- `q 1 0 0 1 300 300 cm BT … 0 0 Td (Secret) Tj ET Q` with the area at the painted spot `[290 290 400 320]`: the new page content still holds `Secret`. With the area at the untransformed origin `[−5 −5 20 20]`, it is removed. The CTM is not applied to text.
- `14 TL … 50 100 Td (a) Tj T* T* T* T* T* (Secret) Tj` (the second string at y = 30): an area over y 25…35 leaves it; an area over y 38…42 removes it, because `T*` moves by a fixed 12 units.
- `1 0 0 rg 100 100 50 50 re f` under an area `[90 90 160 160]`: the path is kept, and the cover is appended after it.
- In every case the output bytes still held `Secret` in the old stream object, which #39 removes.

### What the filter does (`filter_content_ops`)
- **Text position**: computed from `Tm` (its `e f` only), `Td`/`TD` (added) and `T*` (−12, "approximate leading"); `'` and `"` do not move it. Neither the CTM nor the font size enters it.
- **Removal**: when a showing operator's start point is in an area (edges included, `point_in_rect`), the operators of the block already emitted are drained back to its `BT` and the rest up to `ET` are skipped.
- **Images and forms**: the box is `[e, f, e + a, f + d]` from the most recent `cm`'s operands, not composed with earlier ones and ignoring `b` and `c`; there is no `q`/`Q` stack. The box is normalised (`Rect::normalized`) for a flipped image. `rects_overlap` needs an overlap with some area; touching edges do not count. The areas come normalised from `Rect::from_pdf_array` (#345; until then `point_in_rect` and `rects_overlap` each normalised their arguments by hand).
- **Inline images** are filtered by the same rule as `Do` (maintainer decision, 2026-09-25, #29 check-it; the alternative offered was a comment on #39). Before #29 the rewrite destroyed every inline image on the page; once it preserved them, images inside the area stayed under the cover, so they were added (#29).
- **Rewrite**: the kept operators go through `write_content`, so content outside the areas reads back unchanged, inline images and strings with unbalanced parentheses included (`test_redaction_keeps_content_outside_the_area_unchanged`, #29) — [Object syntax roundtrip](../invariant/object-syntax-roundtrip.md). The cover is `q`, one `rg`/`g`/`k` and `re f` per area from `/IC` (black without one), `Q`, written as `Number` (#90).
- **Page content** is read by its own `get_page_content`, which takes a stream or an array, each direct or through a reference, and ends each stream with `\n` — [Page content assembly](../invariant/page-content-assembly.md).

### The replaced content (#39)
- After the page points at its new stream, `apply_redactions` hands the old `/Contents` value to `DocumentModifier::remove_replaced_content`; which objects go and when is the [Document modifier](document-modifier.md)'s (*Replaced page content*). The numbers handed over are those `/Contents` names, also through nested arrays and references to references and whatever the generation, not only those `get_page_content` reads: an entry it reads as no content (`4 1 R` for an object at generation 0, `[[4 0 R]]`) would otherwise leave its stream in the file while the Redact annotation goes (*measured*, `a_contents_entry_that_is_not_content_leaves_no_stream_behind`).
- **Targeted removal, not a full `garbage_collect`**: maintainer decision, #39 triage (2026-10-06).
- A stream another page shares stays while that page still paints it, and goes once redactions are applied to that page too, on the same modifier, or the page is deleted and nothing else reaches it (*measured*, `a_stream_another_page_shares_stays_until_redactions_are_applied_there`, `a_shared_stream_goes_when_its_other_page_is_deleted_later`). A deleted page that a bookmark's `/Dest` still names is reachable, so its content stays in the file (*measured*, 2026-12-22, #39 check-it).
- **Not after `pack_object_streams`** (maintainer decision, 2026-12-22, #39 check-it): `apply_redactions` then returns `AnnotationError` and changes nothing (*measured*, `applying_redactions_after_packing_is_an_error_that_changes_nothing`), whether the method or the public `writer::pack_object_streams` packed them. References inside packed objects cannot be seen, so a stream a packed page still used was removed and that page lost its content without an error. Shown and not chosen: recording the references of packed objects, and documenting the limit only.
- A page without content (no `/Contents`, an empty stream, an empty array) goes through the same steps: it gets the cover, and its Redact annotations go (*measured*, `redact_annotations_leave_a_page_without_content`). #39 left drawing the cover there open; one path for every page was the technical choice.

### A Redact annotation without a usable `/Rect` (#39)
- A `/Rect` that is missing, `null` or not an array starting with four numbers makes `apply_redactions` return `AnnotationError`, naming the annotation's index in `/Annots`, before anything changes (maintainer decision, #39 triage, 2026-10-06; *measured*, `a_redact_annotation_without_a_usable_rect_is_an_error_that_changes_nothing`). Until #39 it vanished with nothing erased.
- An indirect `/Rect` is resolved, since ISO 32000 §7.3.10 lets any value be indirect (technical choice; *measured*, `an_indirect_rect_is_read`). An indirect number inside the array is not, and is an error (inferred, `Rect::from_pdf_array`).

### The incremental-save refusal (#213)
- `apply_redactions` marks the modifier with `DocumentModifier::mark_redactions_applied` (the field is [Document modifier](document-modifier.md)'s) once it has found at least one Redact annotation, each with a usable `/Rect`, and has read and parsed the page content, before it changes anything; [Incremental save](incremental-save.md) refuses a marked modifier. A page without Redact annotations returns before the mark, and so does an `Err` from a `/Rect` or from reading the content (*measured*, `incremental_save_accepts_a_page_without_redact_annotations`, `a_redact_annotation_without_a_usable_rect_is_an_error_that_changes_nothing`, `incremental_save_accepts_a_modifier_whose_redaction_could_not_decode_the_page`). The parse step cannot fail at HEAD: `content/mod.rs` constructs no error (inferred, 2026-12-07). No `?` follows the mark, so every `Err` leaves the modifier unchanged (inferred, `apply_redactions`).
- **Why before the page is changed, not at the `set_object` that rewrites it** (maintainer decision, 2026-12-07, #213 check-it): the mark set early fails toward refusing too often, which ADR 0004 (never under-erases) accepts, and a later erasing site (#212) cannot leak through a forgotten mark. The cost: a page with Redact annotations but no content is refused although nothing was erased (*measured*, `incremental_save_refuses_a_page_with_redact_annotations_and_no_content`). Marking at the `set_object` instead, which removes that cost but makes each new erasing site set the mark itself, was shown and not chosen.
- The variant is `RedactionsApplied`, not *Redacted…*: GLOSSARY's **Applied redaction** lists "redacted" under *Avoid*, and the flag records that `apply_redactions` ran, not that the page keeps the promise (#213).

### Inputs and bounds
- The whole page content is decoded and parsed into memory (`stream::decode_stream`, `parse_content_stream`); its decoded size is bounded by the decoded-size limit ([Stream filters](stream-filters.md), #161). The filter is one pass over the operators, testing each against every area: operators × areas (inferred).
- The page is found with `collect_pages`; an index past the last page is `AnnotationError`, not `PageOutOfRange` (decided in #150: look the page up with `get_page`, inheriting #134's `PageOutOfRange`/`InvalidObject` rule).

## Code
- `justpdf-core/src/annot/redact.rs` — `apply_redactions`, `RedactInfo`, `filter_content_ops`, `operand_f64`, `point_in_rect`, `rects_overlap`, `resolve_entry`, `get_page_content`
- `justpdf-core/tests/integration.rs` — `test_redaction_apply`, `test_redaction_keeps_content_outside_the_area_unchanged`
- `justpdf-core/src/writer/modify.rs` — `DocumentModifier::mark_redactions_applied`, `DocumentModifier::remove_replaced_content`, `DocumentModifier::has_packed_objects`, `incremental_save`
- `justpdf-core/tests/redaction_incremental_save.rs` — `incremental_save_refuses_a_modifier_that_applied_redactions`, `incremental_save_refuses_after_later_edits_too`, `incremental_save_accepts_a_page_without_redact_annotations`, `incremental_save_accepts_a_modifier_whose_redaction_could_not_decode_the_page`, `incremental_save_refuses_a_page_with_redact_annotations_and_no_content`, `build_writes_a_modifier_that_applied_redactions`, `save_writes_a_modifier_that_applied_redactions`, `append_only_with_redactions_applied_saves_only_by_an_opted_in_rewrite`, `build_writes_no_erased_content`, `build_writes_no_stream_of_a_contents_array`, `a_stream_another_page_shares_stays_until_redactions_are_applied_there`, `a_reference_from_an_abandoned_object_does_not_keep_an_erased_stream`, `redact_annotations_leave_a_page_without_content`, `a_redact_annotation_without_a_usable_rect_is_an_error_that_changes_nothing`, `an_indirect_rect_is_read`, `a_contents_entry_that_is_not_content_leaves_no_stream_behind`, `a_shared_stream_goes_when_its_other_page_is_deleted_later`, `packing_after_applying_redactions_keeps_a_stream_another_page_shares`, `applying_redactions_after_packing_is_an_error_that_changes_nothing`, `redactions_apply_to_a_source_that_has_object_streams`
- `justpdf-core/tests/common/page.rs`, `justpdf-core/tests/common/bytes.rs` — `page_content` (shared with `tests/integration.rs`), `contains` (shared with `tests/integration.rs` and `tests/unicode_font.rs`)
- `justpdf-core/src/annot/redact.rs` (tests) — `a_redact_rect_written_upper_right_first_still_erases_text`, `a_flipped_image_inside_the_redact_rect_is_removed`

## Reference behaviour
- MuPDF `pdf_redact_page` (per-glyph filtering with full graphics state; options for images and line art), as ADR 0004 records it. ADR 0004 departs from it on partially covered line art: removed, not kept.

## Cross-cutting invariants
- [Object syntax roundtrip](../invariant/object-syntax-roundtrip.md)
- [Page content assembly](../invariant/page-content-assembly.md)

## Blast radius
- [Content stream parsing](content-stream-parsing.md) — the filter relies on `parse_content_stream` and `write_content` round-tripping every operator it keeps; a lossy change there alters content outside the areas.
- [Content interpreter](content-interpreter.md) — ADR 0004 requires redaction to take glyph boxes from it (#209); a change to its glyph box (`Glyph::quad`) or form entry changes what redaction will erase once it does.
- [Text extraction](text-extraction.md) — ADR 0004's test property is that a glyph extraction reports inside an area is one redaction erases; the two must use the same positions. No test checks it today.
- [Document modifier](document-modifier.md) — the promise depends on `build` not writing the replaced content, which the modifier drops (#39); a change to what counts as reachable there, or a new output path that does not check again, changes what stays in the file.
- [Incremental save](incremental-save.md) — appends to the original revision, which holds the erased content, so it refuses a modifier on which this applied a Redact annotation (#213); a change that moves or drops `mark_redactions_applied` reopens the leak, and a step that changes the modifier goes after the mark, or an `Err` between the two leaves an unmarked change. A full rewrite of a signed document (AppendOnly set) is refused unless the caller opts in ([ADR 0007](../../adr/0007-a-full-rewrite-of-a-signed-file-is-refused-unless-opted-in.md)), so the opt-in is the only way to save a signed document with redactions applied (*measured*, `append_only_with_redactions_applied_saves_only_by_an_opted_in_rewrite`).
- [Annotations](annotations.md) — the Redact keys (`/Rect`, `/IC`, `/OverlayText`) that `AnnotationBuilder::redact` writes are the ones read here; ADR 0004 also makes every other annotation type an input (#212).
- [Sanitize](sanitize.md) — ADR 0005 divides the work: what has a position is redaction's, the rest sanitize's; sanitize's unseen-content categories filter page content through the same interpreter, and both are to share the incremental-save refusal (#213 built it for redaction). Not built: #310, #321.

## Known holes / open
- Every "Not built" row in the table above. Tracked: #209 text, #210 paths, #211 images, #214 Form XObjects, #212 other annotations and `/Thumb`, #215 structure tree.
- Reachability goes by object number, not generation, so a reachable reference to the erased stream's number at another generation, which reads as null, keeps the stream in the file (inferred, `collect_references`).
- Applying redactions, then `pack_object_streams`, then deleting the page that shares the erased stream leaves the stream in the file: nothing is checked again once objects are packed (measured, 2026-12-22, #39).
- A content stream whose `/Filter` is an indirect reference is read undecoded, so what it holds stays in the new content while the call returns `Ok` (measured, 2026-12-22, #39 check-it). `get_page_content` decodes through `PdfDocument::decode_stream`, which #443 is to fix. Tracked: #443
- An index past the last page is `AnnotationError`. Tracked: #150
- Unpainted text (metadata, bookmarks, attachments, scripts, annotation text) stays after redaction by design; removing it is sanitize's. Tracked: #310 (unseen content in the page: #321)
