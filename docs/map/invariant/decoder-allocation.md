# Decoder allocation

## The fact
A decoder allocates for the data it has, not for a size the file declares. A count, width or height read from a dictionary or a codestream header is attacker-chosen: a buffer sized from it before the data is seen lets a few bytes of input claim gigabytes, abort the process on allocation failure, or wrap a `u32` product. Each site holds the fact one of two ways:
- **Allocate as the data arrives**, so the buffer grows only with what was decoded: the PNG predictor's previous-row buffer only once the data holds a whole row (#413), the CCITT output only for the lines the data codes (#160).
- **Check the declared size against a bound before allocating**, in checked `usize` arithmetic: `check_size` refuses an image whose RGBA buffer would pass `i32::MAX` bytes before its stream or codec runs (#440), and every expanding stream filter stops at the decoded-size limit instead of decoding to the end and checking after (#161).

## Why it is cross-cutting
The sites are separate decoders that share no allocation helper (*inferred*, read at `e5abdbe`):
- `justpdf-core/src/stream/predictor.rs` — `apply_png_predictor`
- `justpdf-core/src/stream/ccitt.rs` — `decode_lines`
- `justpdf-core/src/stream/mod.rs`, `flate.rs`, `lzw.rs`, `run_length.rs`, `ascii85.rs` — `DecodeLimit`, `ChainLimit` and each decoder's stop
- `justpdf-core/src/image/mod.rs` — `rgba_len`, `check_size`, `decode_limit`
- `justpdf-core/src/writer/image.rs` — `png`
- `justpdf-core/src/linearized.rs` — `parse_hint_tables`

## Territories it holds in
- [Stream filters](../territory/stream-filters.md) — the predictor, CCITT and the decoded-size limit.
- [Image decoding](../territory/image-decoding.md) — `check_size`, the image limit, and the limits passed to the JPX (#466) and JBIG2 (#447) codecs.
- [Document builder](../territory/document-builder.md) — `embed_png`: `rgba_len`, and the size held to what the file's length can inflate to, before the pixel buffer is made (#538).
- [Linearization](../territory/linearization.md) — the page offset hints, held to the decoded-size limit (#516).

## Where it does not hold yet
Each is tracked:
- CCITT allocates `/Columns` bytes per line up front, so one byte of input can peak at twice the decoded-size limit. Tracked: #472
- Each filter of a chain still holds its whole output, so an intermediate stage needs its own bound (three times the image limit). Tracked: #467

## What a violation looks like
- 16 bytes of CCITT data with `/Columns 100000 /Rows 100000` decoded to 10 GB in 29 s; 1 byte with `/Columns 10000000` aborted the process (*measured* 2026-09-30 and 2026-10-07, #160).
- `/Columns -1` on the PNG predictor wrapped to a 2^61-byte row allocation and aborted the process (*measured* 2026-10-30, #413).
- A 685-byte PDF with a 40000 × 40000 image took 1.9 GB in `compress --grayscale` and 3.7 GB in `render --format svg` (*measured*, #440).
- A 400 MiB Flate bomb took 873 MB and 65 s in `justpdf text` before #161, and is refused at 138 MB in 2.5 s after it (*measured* 2026-12-02, #161).

## Discovery history
- #413 deferred the predictor's row buffer; #440 put `check_size` before decoding; #160 and #161 bounded CCITT and every expanding filter. #160's sweep named the shared fact, and the maintainer had the note written at the end of the #160/#161 run (2026-12-02).
- The codec halves (#447, #466) were split on 2026-12-02: the limit goes into the codec crates, since a pre-check in justpdf would reimplement their parsing.

## Where it will recur
**A decoder or codec that reads a size from its input and allocates from it.** Command: `rg -n 'with_capacity|vec!\[0' justpdf-core/src/stream justpdf-core/src/image`. Check whether the size comes from the data decoded so far or from a declared parameter; a declared one is bounded before the allocation, in checked arithmetic, or the buffer grows with the data instead.
