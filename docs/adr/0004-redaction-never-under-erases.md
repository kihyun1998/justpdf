# Redaction never under-erases

Applying a redaction promises that **nothing that would paint inside a redaction area can be recovered from the file**. When a rule cannot tell whether content paints inside the area, the content is removed — erasing some content outside the area is accepted, leaving any inside it is not. This is a security promise, not a visual one: the overlay rectangle hides, the filter removes.

## Rules that follow

- **Text** is erased per glyph. A glyph is removed when its box — advance width by the font's `/FontBBox` height (−0.25…1.0 × size without one), through the text rendering matrix and the CTM — overlaps the area; the glyphs after it keep their positions through `TJ` adjustments. Invisible text (`Tr 3`) is erased the same way. `/ActualText`, `/Alt` and `/E` on marked content enclosing an erased glyph are removed.
- **Vector paths** whose painted box (stroke width included) overlaps the area are removed — except a single filled rectangle that covers the whole area, which carries nothing about the area but its colour. A shading (`sh`) follows the path rule using its clip box. Clip-only paths (`W n`) paint nothing and stay.
- **Images** have the pixels overlapping the area overwritten (boundary pixels included) with the Redact's `/IC` colour (black without one) in the image's colour space; soft masks, `/Mask` and stencil masks are painted opaque over the same pixels. The result is a new image object stored with `FlateDecode`; what becomes of the original is *Erased originals*, below. An image whose filter cannot be decoded is removed whole.
- **Form XObjects** are entered: each `Do` whose form overlaps the area is redirected to a copy filtered by these same rules under the form's `/Matrix` and resources. Past the depth limit or on a cycle, the `Do` is removed.
- **Optional content** is judged by geometry, never by visibility: a hidden layer is erased like a visible one.
- **Other annotations** whose `/Rect`, or whose Popup's, overlaps the area are removed with their Popup: an open Popup shows the annotation's text, and whether it is open is not read. A note whose icon lies outside the area then disappears too. A widget is also detached from the AcroForm field tree, and a field left without widgets is removed with its value. A redacted page's `/Thumb` is removed.
- **XFA.** Applying redactions removes the AcroForm's `/XFA` with its streams, whether or not a field goes: it can hold field values and page text a second time, and has no position to judge them by. The form stays as an AcroForm, and the catalog's `/NeedsRendering` goes along. A form that exists only as XFA, which would lose its whole content, is an error that changes nothing; so is an AcroForm or `/XFA` that cannot be read.
- **Erased originals.** An image, form, shading, pattern, soft mask group or property list that the page's old content used and its new content does not is removed from the file, with every `/Resources` entry that names it, once no page uses it. Whether another page uses it is read from that page's content, and from the forms, patterns, Type3 fonts and annotation appearances it runs; a name in a `/Resources` is no use. It stays while another page uses it, and goes when redactions are applied there too.
  - A page whose resources lead to an erased original and that cannot be read is an error that changes nothing and names the page. A page whose resources do not lead to one is not read.
  - A pattern goes with the `scn` or `SCN` that selects it. A graphics state whose soft mask goes is replaced by a copy without `/SMask`; its other parameters stay.
  - A reference from the structure tree (`/OBJR`) does not keep an erased original. The reference stays and reads as null.
- **Incremental save** of a document with applied redactions is refused: it appends to the original revision, which still holds what was erased.

## One interpreter for extraction and redaction

Glyph positions come from the same graphics- and text-state interpreter that text extraction uses, moved out of text extraction into a shared module in `justpdf-core`. A glyph that extraction reports inside an area is then, by construction, one redaction erases — the property the tests assert. `justpdf-render`'s interpreter is out of reach (render depends on core), and a redaction-only interpreter would be a fourth operator walker whose positions could drift from extraction's.

## Considered options

- **Exactly the area** (MuPDF's model: split glyphs, clip paths, keep partially covered line art). Rejected as the default: clipping Béziers, stroke joins and dashes is costly, and every approximation in it errs toward leaving content.
- **A documented approximation** (the pre-ADR filter: whole BT…ET blocks by start point, one `cm` for images, paths untouched). Rejected: it under-erases, which breaks the promise.
- **Removing a whole image or form on overlap.** Rejected: a scanned page is one image, so the redaction would erase the page.
- **Keeping the icon of a note whose Popup overlaps the area, without its text.** Rejected (2027-01-01): the note is removed whole, as one whose own `/Rect` overlaps.
- **Refusing every document with `/XFA`, or editing its XML.** Rejected (2027-01-01): the first refuses forms that work without it, the second needs an XML reader and the mapping from XFA to AcroForm names.
- **Documenting incremental save instead of refusing it.** Rejected: the promise would hold only for callers who read the documentation.

## Out of scope

The structure tree's `/Alt` and `/ActualText` (document-level), and drawing `OverlayText`.

Text the document carries but no page paints — metadata, bookmarks, destination names, attachments, scripts, action targets, annotation text — has no position for a redaction area to decide. Sanitizing removes it by category: [ADR 0005](0005-sanitizing-removes-unpainted-text-by-category.md).
