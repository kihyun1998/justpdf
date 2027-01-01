# Page content assembly

## The fact
A page's `/Contents` is one stream or an array of streams, given directly or by reference. If it is an array, each stream must be decoded and read as a single content **joined with whitespace in between** (a token can straddle a stream boundary). Every place that reads page content must assemble it the same way to get the same operator list.

## Why it is cross-cutting
Core has one function for it, `read_page_content` (`justpdf-core/src/page/contents.rs`, #138), which text extraction, redaction and the four compression sites call. The render interpreter, the SVG renderer and the bbox device each have their own in `justpdf-render`, which cannot see a non-public core function (maintainer decision on #138, 2026-12-28: they stay as they are, and the public API does not change). Fixing the handling of indirect arrays, empty streams or decode failures in one of the four leaves the rest as they were.

## Territories it holds in
- [Render interpreter](../territory/render-interpreter.md) — `get_page_content`, `concat_content_streams`.
- [SVG renderer](../territory/svg-renderer.md) — `get_page_content`, `concat_content_streams`.
- [BBox device](../territory/bbox-device.md) — `get_page_content` ("simplified version"), `concat_streams`.
- Core, through `read_page_content`:
  - [Text extraction](../territory/text-extraction.md) — `get_page_content_data`.
  - [Redaction](../territory/redaction.md) — `get_page_content`; an array behind a reference is covered by `build_writes_no_stream_of_a_contents_array`. `Reader::page_content` in `writer/page_uses.rs` reads the other pages, as the modifier holds them, to tell what they use (#535).
  - Compression (`writer/compress.rs`) — `page_content` and `page_ops`, for [Compress images](../territory/compress-images.md) (`collect_image_display_sizes`), [Compress grayscale](../territory/compress-grayscale.md) (`rewrite_color_operators_to_gray`), [Font subsetting](../territory/font-subsetting.md) (`subset_embedded_fonts`) and [Compress unused resources](../territory/compress-unused-resources.md) (`page_used_names`).
- [Content stream parsing](../territory/content-stream-parsing.md) — the side that receives the assembled bytes.

Command to find them again: `rg -n 'read_page_content\(|fn get_page_content|fn concat_(content_)?streams' --glob '*.rs' --glob '!target' .` — it finds the shared function and its callers (`annot/redact.rs`, `text/mod.rs`, `writer/compress.rs`, `writer/page_uses.rs`), and the copies in `interpreter.rs`, `svg_device.rs` and `bbox_device.rs` (measured 2027-01-02).

## What the core reader does
- It takes the `/Contents` value and two closures, one that looks an object up and one that decodes a stream, since text extraction and redaction read a `PdfDocument` and compression and redaction's `Reader` a `DocumentModifier`. Both decoders follow references in `/Filter` and `/DecodeParms` ([Stream filters](../territory/stream-filters.md)), one deep. Where a reference leads to another, or stands inside a parameter dictionary (`/DecodeParms << /Predictor 10 0 R >>`), `PdfDocument::decode_stream` ignores it and goes on (#514), and compression's `decode_following_references` fails, so the page is not read whole. Before that check the font such a page draws was removed from its resources (*measured* 2026-12-28).
- Each stream ends with `\n`. Text extraction joined with a space until #138, so a comment at the end of one stream took the start of the next with it: `(Secret)% shown next` followed by a stream `Tj ET` extracted nothing (*measured* 2026-12-28).
- A stream that does not decode, and an object that cannot be looked up, is an error. An entry that is no stream is passed over and reported in `PageContent::skipped_an_entry`: text extraction and redaction go on without it, and compression takes the page for one not read whole.
- An absent or null `/Contents` and an empty array are read whole, with no content.
- **Compression takes a page it cannot read whole for one that may use anything** (maintainer decision on #138, 2026-12-28): its fonts, images and resources stay whole and its content is not turned gray. That covers a stream that does not decode, an entry that is missing or no stream, a filter or a filter parameter that is not read, and content that does not parse. The same holds for a reference to an object the modifier lists in `unreadable_objects` (`load_object`).
- A reference with the wrong generation is null to all of them: [Source generation](source-generation.md).
- ISO 32000-1 Table 30 (read 2026-12-28, Adobe's copy, pdftotext): "the effect shall be as if all of the streams in the array were concatenated, in order, to form a single stream", and the division between streams "may occur only at the boundaries between lexical tokens"; an operator's operands may so stand in the stream before it. ISO 32000-2 was not read for it.
- MuPDF (`pdf_open_contents_stream`, `pdf_open_object_array`, `source/pdf/pdf-stream.c` @ `1b9ef91`, read raw 2026-12-28) joins the streams with whitespace, and warns and goes on past a part it cannot load, where core fails.

## What a violation looks like
Content visible in rendering on the same page is missing from text extraction or redaction (or the reverse), or a single operator straddling a stream boundary breaks on one side only. It reproduces only with a `/Contents` made of several streams.

## Discovery history
On 2026-09-23, while the map was being written, the render and interactive research agents reported the copies. The differences in boundary handling between the copies have not been compared yet. #39 found redaction reading a reference to an array as no content, and fixed it there. #138 found the four compression sites taking such a page for one that uses nothing, and text extraction reading it as empty, and gathered the core readers into one.

## Where it will recur
**Any new feature that reads the content of a page (or a Form XObject) as operators is subject to this invariant.** In core, call `read_page_content`. Elsewhere, find the existing functions with the command above before writing a new one. Code that writes `/Contents` has to know its forms too, and the command does not find it: until #138 `add_drawn_content` took a reference to an array for a reference to a stream ([Form flatten](../territory/form-flatten.md)).
