The refactoring standard: one line per choice, its reason and the issue it came from. `check-it`'s refactoring reviewer reads it; `ask-it` adds a line only where the person keeps it.

- Helpers repeated across integration-test binaries live in `justpdf-core/tests/common/`, each file included with `#[path]` where every item in it is used: copies drift apart, as `zlib_of` had (#161).
- A mapping written twice in one module becomes one function, each caller keeping its own default: the colour-space component counts of `image_info` and `decode_limit` (#161).
- A fact the map states lives in one item of one note, the note whose code owns it; other items and notes link to it instead of restating it: restated copies drift, as `signing.md`'s list of write sites did, and CCITT's alignment rule was written in two items of one note (#463, #213, #476).
- A value has one representation in a module: CCITT's pixel colour was a `bool` in 1D and `WHITE`/`BLACK` in 2D, and the run-table choice was written twice (#469, #246).
- Generated test data is described, and its expected result written, once: in the script that makes it, which the test reads; the CCITT fixture was described in three places and its image written in both Python and Rust (#469, #246).
- A test builds the smallest input that reaches the path it pins; a condition that needs a large input is pinned by its own test: a CCITT unit test built 98 KB of EOLs to read 12 bits (#471).
- State every mode keeps per line is kept by the loop the modes share, not copied into each mode's closure: CCITT decoding first wrote `after_eol` and the `start_line` call three times (#473).
- A rule a helper can derive from the parameters it already takes is derived there, not passed in by each caller: `start_line` first took `align` from three call sites (#473).
- The reference collectors of `modify.rs`, `linearize.rs`, `clean.rs` and `compress.rs` are not merged on the back of another change; merging them is an issue of its own: it widens the change to four modules (#39).
- A file that several open issues add to is split in one change decided with them, not at the first: `annot/redact.rs` waits for #210, #211 and #214 (#209).
- Helpers repeated across render tests live in `justpdf-render/tests/common/mod.rs`; older copies move there in a change of their own: `pixels` had six copies (#420).
- The page-dictionary loops of `writer/compress.rs` are not merged on the back of another change: six sites collect different things from the page (#420).
- The three SVG path writers of `svg_device.rs` are not merged on the back of another change: a fix to the output stays apart from a tidy-up of the code that writes it (#417, #418).
- The two blocks of `writer/compress.rs` that collect image streams, and the two functions that resolve an entry (`image::resolved`, `resolve_entry` of `annot/redact.rs`), are not merged on the back of another change: a fix stays apart from a tidy-up, and `redact.rs` is being changed by other work (#421).
- The `/W` and `/W2` readers (`parse_cid_widths`, `VerticalMetrics`) are not merged on the back of another change: it breaks the public `CIDWidthEntry` and can change the widths read from a malformed `/W` (#313).
- Existing code is not deleted because every test passes without it; an input that needs it is looked for first, and gets a test: the tie-break of the line sort was taken out that way, and horizontal lines came out split differently (#323).
- The text grouping code (`text/mod.rs`, `text/layout.rs`) is not tidied, nor its unused public `group_into_blocks_with_dehyphenation` removed, on the back of another change: a fix stays apart from a tidy-up (#323).
- The integer branch of `fmt_f` in `svg_device.rs` stays: without it integers format about five times slower (#486).
