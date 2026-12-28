# Page labels

## What it is
Reads the `/PageLabels` number tree into `PageLabelRange`s (`read_page_labels`), computes a page index's display label from them (`label_for_page`, with `to_roman` and `to_alpha`), and writes ranges back (`set_page_labels`).

## Governing decisions
**None.** [ADR 0005](../../adr/0005-sanitizing-removes-unpainted-text-by-category.md)'s navigation category removes the `/P` prefixes of `/PageLabels` and keeps `/S` and `/St`; it decides [Sanitize](sanitize.md), not this module.

## Design model
From reading the source; no record governs it.
- **Number tree** (`parse_number_tree`): kids that point at an ancestor and indirect kids past the visit budget are skipped; an indirect root is put among the ancestors first — [Tree traversal cycles](../invariant/tree-traversal-cycles.md). A direct dictionary kid is walked without the budget (it cannot form a cycle). Entries are sorted by key.
- **A range**: `/S` (an unknown name is no numbering), `/P` decoded lossily — [Text string encoding](../invariant/text-string-encoding.md) — and `/St`, default 1. A negative key is cast to `usize` and so becomes a range no page reaches (inferred).
- **`label_for_page`**: the last range starting at or before the index; no ranges, or none before the index, gives `index + 1`. The number is `/St + (index − start)`; roman and letters give the empty string for values below 1.
- **Writing** (`set_page_labels`): a new indirect number tree with one sorted `/Nums` array, `/S` when there is a style, `/P` as the Rust string's UTF-8 bytes when non-empty, `/St` when not 1; the catalog's `/PageLabels` points at it. A catalog missing from the modifier, or not a dictionary, is reported as `FormError`.
- **Bounds on input**: kids are counted by the visit budget; a node past the shared nesting limit, kids written inside their parent counted, is `LimitExceeded` ([Tree traversal cycles](../invariant/tree-traversal-cycles.md)). A `/Nums` value that is a reference is charged as a value there. **A `/St` above `i32::MAX` reads as the default 1**, `/St + offset` stops at `i64::MAX`, and `to_roman` leaves out whole millions, so a roman label has at most 999 `M`s (`test_a_start_past_the_32_bit_range_reads_as_1`, `test_label_for_page_stops_at_the_largest_number`, `test_to_roman_leaves_out_the_millions`). Until 2026-12-28 `/St 9223372036854775807` panicked a debug build on the range's second page and gave a negative label in release, and `to_roman(1_000_000_000)` was 1,000,000 characters (*measured*).

## Code
- `justpdf-core/src/page_label.rs` — `PageLabelStyle`, `PageLabelRange`, `parse_number_tree`, `build_nums_array`, `read_page_labels`, `label_for_page`, `to_roman`, `to_alpha`, `set_page_labels`

## Reference behaviour
- PDFium (`cpdf_pagelabel.cpp`, main, read 2026-12-28) reads `/St` as a 32-bit integer and takes a roman number modulo 1,000,000, as `to_roman` does here. pdf.js (`catalog.js`, master, read 2026-12-28) throws for a `/St` that is not an integer of at least 1.
- Clause to compare against: ISO 32000-2 §12.4.2 (not read).

## Cross-cutting invariants
- [Text string encoding](../invariant/text-string-encoding.md)
- [Tree traversal cycles](../invariant/tree-traversal-cycles.md)

## Blast radius
- [Page tree](page-tree.md) — keys are 0-based page indices in page-tree order; a change to how pages are counted or ordered shifts every label.
- [Document modifier](document-modifier.md) — `delete_page`, `insert_page`, `reorder_pages` and `select_pages` do not adjust `/PageLabels`, so labels after an edit belong to the old page order, and `merge_documents` writes a catalog without `/PageLabels` (inferred, code read at 88b2a08).
- [Sanitize](sanitize.md) — ADR 0005 strips `/P` and keeps `/S` and `/St`; `read_page_labels` and `set_page_labels` are the path it would take (not built: #310).
- [Facade](facade.md) — `Document::page_labels` returns `PageLabelRange`, so a field change is a public API change.

## Known holes / open
- Ranges sharing a very large value are dropped past the budget, without an error, and their pages take the label of the range before (inferred; [Tree traversal cycles](../invariant/tree-traversal-cycles.md)).
- Page edits do not move labels; merging drops them (inferred).
- Prefixes are written as BOM-less UTF-8 and read as lossy UTF-8. Tracked: #33
