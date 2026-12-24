# Xref and the incremental update chain

## What it is
Finds `startxref`, follows the `/Prev` chain, and merges every section, classic xref table (with the hidden xref stream of a hybrid-reference file) or xref stream, into one `Xref { entries, trailer }`. It is the only source of the mapping from object number to file offset, or to an index inside an object stream.

## Governing decisions
**None.** The trailer rule (#26) and the hybrid precedence (#53) below were decided on issues, not in a record.

## Design model
Rules read from the code (*inferred* unless marked).
- **The newest section wins.** Sections are read newest first, and an entry from an earlier section does not overwrite a number already present (`merged.entries.entry(obj_num).or_insert`). This includes a free entry in the newer section.
- **Only the newest trailer is kept** (`if merged.trailer.is_empty()`). Keys from earlier trailers are not merged. This matches pdf.js and MuPDF, and not merging was the maintainer's decision on #26. So an incremental write must carry the keys over itself — [Incremental trailer](../invariant/incremental-trailer.md).
- **Hybrid-reference files** (#53; *measured* 2026-12-24 by `tests/hybrid_xref.rs` unless marked). A classic table whose trailer has an integer `/XRefStm` is one section with the hidden xref stream it points at. On an xref stream's own dictionary the key is ignored.
  - **Order:** the table's in-use entries, the hidden stream's entries, the table's free entries, then `/Prev`. An in-use table entry wins over the hidden stream and a free one does not (maintainer decision, 2026-10-06, #53): a free placeholder is there for pre-1.5 readers and must not hide the object from this one. ISO 32000-2:2020 §7.5.8.4 has the reader ignore a free entry "in the previous section" and does not mention one in the same table (text read 2026-12-24). A free entry in a *later* section still hides the object, so a deletion by an incremental save holds.
  - **Trailer:** no key of the hidden stream's dictionary reaches the merged trailer, and its `/Prev` is not followed.
  - **Robustness:** a `/XRefStm` that is negative, past EOF, or at something that does not read as an xref stream is skipped, and the file opens from the table and `/Prev`. A hidden stream is read once however many tables name it, told apart by where its object header ends: 100 tables naming one stream of 50,000 entries at offsets one byte apart (whitespace, or leading zeros of the object number) took 8 to 19 s to open in a release build when only the offset was compared, and 0.1 s at one offset. It is not counted as visited for the `/Prev` chain, so a stream named by both keys still leads to its own `/Prev`.
- A `/Prev` cycle is cut by a set of visited offsets. `startxref` is searched for only in the last 1024 bytes (`find_startxref`).
- A section offset at or past EOF is an `InvalidXref` error. `PdfDocument::open` does not fall back to [Repair](repair.md).
- A classic table is recognised only when the bytes at the offset start with `xref`. Anything else is parsed as an xref stream object, so an offset that lands on whitespace before `xref` fails. Table entries are read leniently: any digit runs and whitespace, then `n` or `f`; another type byte is an error (`parse_xref_table`). Because of this leniency the reader accepts 21-byte entries as well as the 20 bytes the spec requires, so a justpdf round trip cannot catch a writer that breaks [Xref entry format](../invariant/xref-entry-format.md).
- **An in-use entry at offset 0 is read as free**, in a table and in an xref stream (maintainer decision, 2026-12-24, #109 check-it). MuPDF does the same for both, after merging the sections: `check_xref_entry_offsets` in `pdf-xref.c` turns an `n` entry with `ofs == 0` into `f`, because "`0000000000 * n` means free, according to some producers (inc Quartz)" (read raw at master, 2026-12-24). Before, `justpdf clean` warned about such an unused number and exited 3 (*measured* 2026-12-24). In a table, only digits that read as 0 count; an offset too large for `u64` stays in use (`test_an_in_use_entry_at_offset_0_is_free`, `test_an_in_use_xref_stream_entry_at_offset_0_is_free`). An object the file does hold but lists at offset 0 is `Null` too and is not listed as unreadable (inferred).
- **Xref streams** (`parse_xref_stream`): the reader honours `/Index`, else `(0, /Size)`; `/W[0] == 0` means type 1; an unknown type is skipped; a field whose value passes 64 bits does not fit (`read_field`). The writer's layout (`write_xref_stream_with_generations` in [File serialization](file-serialization.md)) is `/W [1 w2 w3]` with no `/Index`, which this reader reads.
- **An xref-stream entry with a field that does not fit its type is skipped, never wrapped** (maintainer decision, 2026-10-07, #158; `xref_stream_entry`): `gen_num` above `u16::MAX`, and `next_free`, `obj_stream_num` or the type-2 index above `u32::MAX`. So is an entry whose object number, from `/Index` or `/Size`, is negative or above `u32::MAX` (maintainer decision, 2026-12-23, #158 check-it); `/Index [4294967296 3]` read as objects 0 to 2 before (*measured* 2026-12-23). A skipped entry is an absent one, so an earlier section's entry for that number shows through (inferred). Before #158 the fields wrapped; what that did to an index is in [Object streams](object-streams.md). The classic table is read as before: a generation that does not parse is 0, and `next_free` is narrowed with `as`.
- **Input bound:** the entry count of a table subsection or an xref-stream `/Index` pair is bounded by the bytes present: a table entry at EOF fails on its type byte, and a stream loop stops at the end of the decoded data. The decoded data is bounded by the decoded-size limit ([Stream filters](stream-filters.md), #161). The number of sections is bounded by the visited-offset set, and each hidden stream is read once. In the classic table `start_obj + i` is unchecked `u32` arithmetic, so a start number near `u32::MAX` overflows (inferred). A `/W` width that is negative, or widths whose sum overflows, are `InvalidXref` (maintainer decision, 2026-12-23, #158 check-it: such a file opened to nothing useful, hung or panicked). MuPDF `pdf_read_new_xref` (`pdf-xref.c`) warns, clamps each width to 0..8 and reads on. `/W [0 -1 5]` did not end in 15 s in a release build before (*measured* 2026-12-23; `test_xref_stream_widths_that_are_negative_or_overflow_are_an_error`).

## Code
- `justpdf-core/src/xref/mod.rs` — `find_startxref`, `load_xref`, `load_xref_at`, `parse_hidden_stream`, `parse_xref_stream`, `xref_stream_entry`, `read_field`, `test_xref_stream_widths_that_are_negative_or_overflow_are_an_error`, `test_an_xref_stream_field_at_the_limit_of_its_type_is_kept`, `test_an_in_use_xref_stream_entry_at_offset_0_is_free`, `test_an_xref_stream_entry_with_a_field_that_does_not_fit_is_skipped`, `test_an_xref_stream_entry_whose_object_number_does_not_fit_is_skipped`
- `justpdf-core/tests/hybrid_xref.rs`, `justpdf-core/tests/common/hybrid.rs`, `justpdf-render/tests/render_hybrid_xref.rs` — hybrid-reference files
- `justpdf-core/src/xref/table.rs` — `Xref`, `Xref::get`, `XrefEntry`, `XrefEntry::defined_generation`, `parse_xref_table`, `read_ascii_number`, `test_an_in_use_entry_at_offset_0_is_free`

## Reference behaviour
- Trailer merging: pdf.js and MuPDF keep only the newest trailer (#26, as the maintainer was shown it).
- Type-2 index width: pdf.js keeps the index unbounded and rewrites it from the object stream's header numbers (#158, 2026-10-07).
- Hybrid files (read raw at master, 2026-12-24): MuPDF `read_xref_section` (`pdf-xref.c`) reads `/XRefStm` before `/Prev` and throws its trailer away; a negative offset is an error there. pdf.js `readXRef` (`xref.js`) queues it before `/Prev` and reads each once; its first entry wins even when free (#53).
- Not compared otherwise. Clauses to compare against: ISO 32000-2 §7.5.4 (xref table), §7.5.5 (trailer), §7.5.6 (incremental updates), §7.5.8 (xref streams). These clause numbers were not checked against the spec text; §7.5.8.4 (hybrid files) was.

## Cross-cutting invariants
- [Incremental trailer](../invariant/incremental-trailer.md) — the read side is here: only the newest trailer survives.

## Blast radius
- [Document access](document-access.md) — every object lookup goes through `Xref::get`, and `defines` trusts the entry's generation. An entry at a wrong generation makes `resolve` return `Null`; one at a wrong place makes it look the object up by number.
- [Object streams](object-streams.md) — a type-2 entry's `index_within` indexes the ObjStm's pairs.
- [File serialization](file-serialization.md) — writes the tables and streams this code reads. A layout change on either side must stay readable by the other.
- [Incremental save](incremental-save.md), [Signing](signing.md) — call `find_startxref` (and `load_xref` for the previous trailer in `incremental_save`) to chain a new section by `/Prev`. A change to which trailer survives changes which keys they must carry.
- [Repair](repair.md) — builds the same `Xref` shape from a scan. A field added to `Xref` or `XrefEntry` must be filled there too.

## Known holes / open
**None.**
