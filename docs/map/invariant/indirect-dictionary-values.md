# Indirect dictionary values

## The fact
The value of a dictionary entry, or an element of an array, may be written as a reference to an object that holds it (`/Width 6 0 R`): "Any object in a PDF file may be labelled as an indirect object", which others refer to "as an element of an array or as the value of a dictionary entry" (ISO 32000-1 §7.3.10, read 2026-12-28, Adobe's copy). The `PdfDict` getters do not follow it ([Object model](../territory/object-model.md)), so a site that reads an entry the file may hold resolves it first. A reference that leads to nothing is null (§7.3.10), and a null value is a missing entry (§7.3.9).

## Why it is cross-cutting
Each site reads its own keys, and a reference it does not follow looks like a missing entry: the site takes its default, with no error. There is no shared getter that resolves; each module has its own helper, listed below.

Outside the fact: what a reader needs before it can resolve anything, such as a cross-reference stream's own entries.

## Territories it holds in
- [Image decoding](../territory/image-decoding.md) — `image::resolved_without_data`: the entries `image_info` and `decode_image` read a value from, and the elements of `/Decode` (#421, #489). `ColorSpace::resolve` follows its own.
- [Render images](../territory/render-images.md) — `image_pixels` learns from `image_info` whether an image is a stencil (#489).
- [Compress images](../territory/compress-images.md) and [Compress grayscale](../territory/compress-grayscale.md) — `can_become_jpeg`, through `image::resolved_without_data` (#421).
- [Stream filters](../territory/stream-filters.md) — `with_direct_filters`: `/Filter`, `/DecodeParms` and the elements of their arrays (#443).
- [Content interpreter](../territory/content-interpreter.md) — a form's `/Matrix` and its elements, through `image::resolved_without_data`.
- [Font loading](../territory/font-loading.md) — `resolve_font_entries`, which replaces a font dictionary's references before it is parsed.
- [Redaction](../territory/redaction.md) — `resolve_entry`, an annotation's `/Subtype` among what it reads (found at #540); through `image::resolved_without_data`, an XObject's `/Subtype` and the elements of a colour-key `/Mask` (#211).
- [Document modifier](../territory/document-modifier.md) — `Objects::resolved` in `writer/page_tree.rs`: the boxes, their corners and `/Rotate` that page edits push into a page, and the root `/Count` they check (#80). `form/detach.rs` reads `/Kids`, `/V` and `/Subtype` of a field through it (#212), and `form/xfa.rs` `/XFA`, `/NeedsRendering`, `/Fields`, `/Kids` and `/FT` (#540).
- [Render transparency](../territory/render-transparency.md) — `dict_entry`: `/SMask` and `/Group` (#129).
- [Embedded files](../territory/embedded-files.md) — `array_at`: `/Names` and `/Kids` of a name tree node (#538).
- [Outlines](../territory/outlines.md) — `has_outlines`: `/Outlines` and its `/First` (#538); `read_outlines` follows them only as references.

## Where it does not hold yet
- The page tree ([Page tree](../territory/page-tree.md)): `/MediaBox` as a reference gives the default 612 × 792 page, `/CropBox` no crop box and `/Rotate` 0, with no error; `/Kids` of the root `/Pages` gives the error "page index 0 not found" (*measured* 2026-12-28). Tracked: #533
- A form's `/BBox` and `/Matrix` in the renderers and in annotation placement. Tracked: #485
- A stitching function's `/Functions` ([PDF functions](../territory/pdf-functions.md)). Tracked: #445
- Values inside a `/DecodeParms` dictionary, form appearances' font streams, and `/Crypt` at decryption ([Stream filters](../territory/stream-filters.md)). Tracked: #514
- `image::extract_jpeg_bytes` ([Stream filters](../territory/stream-filters.md)). Tracked: #533
- `/Next` and `/JS` of an action ([Actions](../territory/actions.md)), and an indirect `/Fields`, in `parse_acroform` ([AcroForm](../territory/acroform.md)) and `detect_signatures` ([Signature detection](../territory/signature-detection.md)), all inferred. Tracked: #533
- The `/Subtype` of an XObject: `resolve_xobject` (`interpreter.rs`) reads a direct name, so an image that gives it as a reference is not drawn (*measured* 2026-12-28); `is_image_xobject` (`writer/compress.rs`) reads it the same way (inferred). Tracked: #533

The direct reads in the rest of the code have not been gone through one by one.

## What a violation looks like
A value written as a reference changes the page where the same value written directly does not. *Measured* on the raster renderer, 2026-12-28, before and after #489, on 100 × 100 pt pages with the value in object 6:

| entry | before | after, as the direct value |
|---|---|---|
| `/ImageMask 6 0 R` | black all over | the stencil in the fill colour |
| `/BitsPerComponent 6 0 R`, 1 | black all over | black and white |
| `/Width 6 0 R`, `/Height 6 0 R` | not drawn | drawn |

## Discovery history
#421 found `/Decode` and `/ImageMask`, #443 the filters, #129 the soft mask's dictionaries, each fixed where it was found. #489 did the rest of an image's entries, and the maintainer had this note written (2026-12-28).

## Where it will recur
**Code that reads an entry of a dictionary from the file with a direct getter.** Command: `rg -n '\.get_(i64|name|array|dict|string)\(' justpdf-*/src`. For each hit ask where the dictionary comes from: one that was read from the file needs the entry resolved, one the code has just built does not. The half the command does not show is `dict.get(key)` followed by a match without an arm for `PdfObject::Reference`.

Traps when a site starts to follow references:
- **Resolving copies the object**, a stream with its data. Where only a number, a name or an array is wanted, use `resolve_without_data` ([Document access](../territory/document-access.md)), as `image::resolved_without_data` does.
- **An integer may be a real behind the reference too**: read the resolved value with `as_i64` ([Integers written as reals](integers-written-as-reals.md)).
- **A function without a document cannot resolve**, so it takes one, as `decode_image` (#46) and `image_info` (#489) do.
