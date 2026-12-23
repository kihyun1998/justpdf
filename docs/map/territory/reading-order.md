# Reading order

## What it is
Takes the lines [Text extraction](text-extraction.md) built for a page and returns blocks in reading order (`detect_columns_and_reorder`): horizontal lines are split into columns, grouped into blocks and their hyphenated ends joined; vertical columns are grouped right to left; the two sequences are merged. The blocks are `PageText::blocks`, which plain text and every [Text output format](text-output-formats.md) print.

## Governing decisions
No decision record. The rules for vertical columns and mixed pages were settled in #323's triage (maintainer, 2026-10-22), against the sources under Reference behaviour.

## Design model
From reading the source (`text/layout.rs`) and its unit tests; no record or comparison sets these numbers. Columns, assigning lines and hyphens are rules for horizontal lines only.
- **Columns** (`detect_column_boundaries`): the line start positions (`TextLine::x`) are sorted and merged within 5 pt. A gap between consecutive starts wider than `(spread × 0.15).max(30.0)` starts a new column, where `spread` is the distance from the leftmost to the rightmost line start — not the page width, though the code names it `page_width`. A column's right edge is the furthest word end of the lines starting in it. Several columns are kept only if each has at least two lines starting in it; otherwise the page is one column.
- **Assigning lines**: each line goes to the column whose centre is nearest its start x (`find_column_for_line`); columns are read left to right, lines in each top to bottom.
- **Blocks** (`split_at_wide_gaps`, `is_far`): a new block starts where the distance to the previous line, between baselines or, for vertical columns, along x, exceeds twice the font size of that line's first word.
- **Hyphens** (`build_block_dehyphenated`): a line ending in `-` loses its trailing hyphens and is appended to the *previous* output line with a space; the next line still starts a new output line. So the two halves of the word are not joined, and the hyphen is gone (measured 2026-10-30, probe: lines `The exam-`, `ple works` give `"The exam\nple works"`; with `First line` before them, `"First line The exam\nple works"`). A hyphen that belongs to the word (`well-` / `known`) is dropped the same way.
- **Vertical columns** (`group_vertical_columns`, #323) are ordered right to left, by `TextLine::x`. They are split by the rule under Blocks, and hyphens stay. *Measured* 2026-12-22 at 10 pt: columns 15 pt apart are one block, 30 pt apart two.
- **Pages with both writing modes** (`merge_by_top_edge`, #323): the horizontal and the vertical block sequences are built apart, then merged by taking whichever next block has the higher top edge, so neither sequence's own order changes: title, vertical body, page number (*measured* 2026-12-22). A block's top edge is the highest `y + font size` of its words; on equal edges the horizontal block comes first. Those two are technical calls made on #323: the triage says only "top edge".
- `reading_order_sort` (public) sorts words top to bottom and left to right with a half-font-size tolerance; nothing outside the unit tests calls it. Its comparator is not transitive (the tolerance), which `sort_by` does not require of callers but may report by panicking on recent Rust versions (inferred, not run).
- **Bounds on input**: column detection is O(lines × columns); the line count is whatever extraction produced. No input is bounded here.

## Code
- `justpdf-core/src/text/layout.rs` — `detect_columns_and_reorder`, `merge_by_top_edge`, `top_edge`, `group_horizontal_lines`, `group_vertical_columns`, `dehyphenated_blocks`, `split_at_wide_gaps`, `is_far`, `ColumnBound`, `detect_column_boundaries`, `find_max_x_for_cluster`, `find_column_for_line`, `group_into_blocks_with_dehyphenation`, `build_block_dehyphenated`, `reading_order_sort`

## Reference behaviour
No comparison of output is recorded. The order of vertical columns was decided against these, read in the source at master on 2026-12-22 (inferred, #323):
- poppler `TextOutputDev.cc` (596a1bb) sorts them right to left: `TextLine::secondaryCmp` puts the larger base, there an x, first. justpdf follows it.
- MuPDF `source/fitz/stext-device.c` (2053410) leaves lines in content-stream order; its page segmentation is an option.
- pdf.js `src/core/evaluator.js` (fee7cd0) returns items in content-stream order.

## Cross-cutting invariants
**None.**

## Blast radius
- [Text extraction](text-extraction.md) — builds the lines this reads; its line grouping across the whole page width and `TextChar::width` (through word widths) decide what columns can be found here.
- [Text output formats](text-output-formats.md) — print `PageText::blocks` as they come; a change in block boundaries or joined text changes every format's output.
- [Facade](facade.md), [CLI](cli.md), [Language bindings](language-bindings.md) — plain text is `PageText::plain_text`, the blocks joined; a change here changes every text call's output.

## Known holes / open
- Columns that share baselines are not detected: [Text extraction](text-extraction.md) has already merged the words of both columns into one line, so every line starts in the left column (measured 2026-10-30, probe: three rows of `LeftN` at x 50 and `RightN` at x 350 on the same baselines extract as `LeftOne RightOne\nLeftTwo RightTwo\n…`). Tracked: #520.
- Labels of a figure beside a text column mix into the lines of that column, whether the page draws them itself or a Form XObject does: 6 pt labels at x 60 beside a 10 pt column at x 300, on the same baselines, extract as `label a right one`, `label b right two` both ways (*measured* 2026-12-23). In arXiv 1512.03385, page 2 reads `weight layer 1st places on: ImageNet detection, …` since forms are entered (#48). Accepted in #48 (maintainer, 2026-12-23). Tracked: #520.
- De-hyphenation drops the hyphen without joining the word, and moves the first half onto the previous line (measured, above). Not tracked by an issue.
- Open question for the maintainer: is de-hyphenation meant to join the halves (`example`), or to keep line breaks and only drop the hyphen? The unit test `test_dehyphenation` checks only that `para-\n` is gone.
