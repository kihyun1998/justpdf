# Compress stripping (metadata and extras)

## What it is
Two knobs, both handled by `strip_non_essential` (`writer/compress/strip.rs`). `strip_metadata` removes the catalog's `/Metadata`, `/StructTreeRoot`, `/OutputIntents`, `/PieceInfo` and `/MarkInfo`, and each page's `/Thumb`, `/PieceInfo` and `/LastModified`. `strip_extras` removes embedded files (the `/EmbeddedFiles` name tree and the `/AF` references to embedded files) and JavaScript (the `/JavaScript` name tree, the catalog's and each page's `/AA`, and JavaScript actions wherever an action can stand). What a standard the document declares needs is kept and reported. GC then removes the objects nothing references any more.

## Governing decisions
Decided on #58 (maintainer, 2026-10-07 and, for those marked +, 2026-12-22):
- A document's declaration decides, not a validation of it, and the presets' values stay as they are.
- PDF/A or a catalog `/AF` keeps `/Metadata`, `/OutputIntents`, the `/EmbeddedFiles` name tree, `/AF` and the files. PDF/A level A and PDF/UA keep `/StructTreeRoot` and `/MarkInfo`. + PDF/UA keeps `/Metadata` too, since the declaration is in it. The rest still goes, JavaScript included.
- + PDF/UA also keeps the `/AF` of structure elements and the files it names, such as the MathML of a formula in PDF/UA-2. Whether ISO 14289 requires that association was not confirmed: the standard was not read, and no rule for it was found in veraPDF's UA-2 profile.
- What was held back is reported (`CompressStats::conformance_preserved`).
- + Without a declaration, the `/AF` references of pages and other dictionaries go with the name tree; a FileAttachment annotation is visible page content, so it and its file stay.
- JavaScript goes from every place an action stands, + form fields and outline items included, and other action types stay. + The two actions of a page's presentation steps (`/PresSteps`, a navigation node's `/NA` and `/PA`) are such places too.
- + Reading along `/Next` is bounded by four times the size of the document's objects plus a fixed allowance, so that documents whose links share actions keep them and a file built to multiply its actions stays bounded.

`dev/pdf-compress-wasm-design.md` §7 records "Structure tree removal — loses accessibility — high/extreme only", and Phase F lists the keys removed at first. It is a design doc, not a decision record.

## Design model
- **Declaration** (`conformance::declared_conformance`, `declarations`): PDF/A is a non-empty `pdfaid:part` in the catalog's XMP, with `pdfaid:conformance` as its level; PDF/UA is a non-empty `pdfuaid:part`; associated files are a non-empty catalog `/AF`. Only the ASCII letters and digits of a value count, and the level is read in upper case. Several can hold at once; each has a table of the keys it needs (`STRUCTURE_FILES` stands in it for the `/AF` of structure elements), and the report names those of which a needed key was held back (*measured*, `tests/compress_strip.rs`). `declared_conformance` takes the decoded XMP bytes and is a function of its own so that [Sanitize](sanitize.md) (#310) can use it.
- **The XMP is decoded before it is read**, since `compress_raw_streams` runs earlier and may have Flate-encoded it (*measured*: the Factur-X test asserts the packet has a `/Filter` in the output). An XMP stream that does not decode declares nothing (inferred).
- **The XMP is scanned, not parsed**: `each_property` visits attributes and element texts, up to the first malformed tag, without a namespace table, so only the literal prefixes `pdfaid` and `pdfuaid` count. Both standards require them: veraPDF's profiles test `partPrefix == "pdfaid"` (PDF/A-1A, 3B, 4, 4F), `partPrefix == "pdfuaid"` (ISO 14289-1 clause 5 test 3) (read raw from veraPDF-validation-profiles, branch `integration`, 2026-12-22). No XML crate was added to core for it. Only the three values are kept, so a packet of many small tags costs no more memory than its text: 30 MiB of `<a>` in a 31 KB file peaked at 806 MB when every property was listed and at 52 MB now (*measured* 2026-12-22, debug CLI, `medium --strip-metadata`).
- **The XMP may be UTF-16**, either byte order, with a byte order mark or without one, told from its first two bytes (*measured*, `a_declaration_is_read_from_utf_16`). PDF/A-2 requires UTF-8 (`actualEncoding == "UTF-8"`, PDF/A-2A, read raw as above), while no such rule was found in veraPDF's PDF/A-1 and PDF/UA profiles (read through a summarising tool by check-it's reviews, 2026-12-22). A UTF-32 packet declares nothing (inferred).
- PDF/A-4 has no level A; its level is absent, `E` or `F` (same profiles). Level F requires the `/EmbeddedFiles` key.
- **References** (`ReferenceStripper`): every dictionary of every object is visited, not the annotation, field and outline trees, so an action is found by where it stands (`/A`, `/AA` entries, `/OpenAction`, `/Next`, `/NA`, `/PA`) and what it is (`/S /JavaScript`). That needs no tree walk, and a key of the same name in another role, such as an outline item's `/Next` or a structure element's `/A`, holds no such action and stays (*measured*). With the `/JavaScript` name tree these are all the places the Arlington PDF model lets an ECMAScript action stand (`ActionECMAScript` in `tsv/latest`, read raw 2026-12-22). An object with none of the keys is not copied.
- **An object whose whole value is a reference** counts as the object at the end of the chain (`positions`), so an action or a list behind one is found, and a long chain or a loop of them takes no recursion (*measured*, 5,000 references).
- **`/Next` chains**: a JavaScript action is replaced by the actions its `/Next` leads to, in the order a viewer runs them. Where one action must stand for several, the first is copied to a new object with the others appended to its `/Next`; the original may be shared. A replacement that is not a reference already becomes an object of its own, added after the source objects and stripped in its turn, so a script nested in it goes whichever object came first. The replacement of an indirect action is made once and reused (*measured*).
- An indirect `/AA`, `/Next` array or `/AF` array is stripped once, in place, for all its users ([Shared object rewrite](../invariant/shared-object-rewrite.md)). What goes from it is decided by what an entry is, not by the key that led there, so a list used both as `/AF` and as `/Next` loses files and scripts alike. A list a structure element of a PDF/UA document names keeps its files for every user (*measured*). A structure element is told by its `/S` name.
- An `/AF` entry goes when its file specification has `/EF`, whether or not the name tree lists it; one that names a file outside the document stays (*measured*). The Agent Brief said "those filespecs" of the name tree; an embedded file reachable only through a page's `/AF` is taken as the same promise.
- **Counting**: `metadata_items_stripped` counts places, not scripts: a key removed whole is one, a JavaScript action or embedded file reference removed from a dictionary entry or a list is one, and an indirect group shared by several users counts once. A copy made for a chain counts nothing, since its original does.
- Removing `/StructTreeRoot` and `/MarkInfo` from a tagged document that declares neither level A nor PDF/UA makes it untagged.
- Only the catalog's `/Metadata` goes. `/Metadata` streams on pages, images, fonts and other objects stay, and so does the trailer `/Info` dictionary (`DocumentModifier` keeps `info_num`; inferred, read at 88b2a08).
- Pages are found by scanning every object for `/Type /Page`.
- **Input bounds**: one pass over all dictionaries. Reading along `/Next` is iterative, and each object read there is charged its size: about its written length, the bytes of names, strings and keys included, a stream's data not. One document may read four times the size of all its objects plus 1 MiB (`READS_PER_BYTE`, `EXTRA_READS`); a read past that is refused, and a removed JavaScript action then takes the rest of its chain with it. It is not the `VisitBudget` of [Tree traversal cycles](../invariant/tree-traversal-cycles.md): that one allows four reads of a shared node, a sharing no page or field tree may have, while links may share an action, and with it the fifth link to share one lost it (*measured* by check-it, 2026-12-22). It also counts a string as 1, so a shared 20 KB URI could be copied for every link.
- Measured 2026-12-22 (debug build), links each with a direct script leading to a shared SubmitForm and a URI action: a form of 40 fields keeps both actions on all of 20,000 links; one of 1,000 fields on 200 links, and on 234 of 500. Each such link gets its own copy of the form, so the output grows (0.15 MB to 2.0 MB for 1,000 fields and 200 links). Without the bound, `a_long_chain_reached_from_every_link_stays_within_bounds` and the two bound tests beside it fail.

## Code
- `justpdf-core/src/writer/compress/strip.rs` — `strip_non_essential`, `remove_keys`, `Declaration`, `declarations`, `has_associated_files`, `Protection`, `ReferenceStripper`, `positions`, `is_structure_element`, `size`
- `justpdf-core/src/conformance.rs` — `DeclaredConformance`, `PdfA`, `declared_conformance`, `text`, `each_property`
- `justpdf-core/src/writer/compress.rs` — `CompressStats::conformance_preserved`, `create_pdf_with_metadata_and_jpeg`, `test_strip_metadata_low_noop`, `test_strip_metadata_high_valid`, `test_strip_extras_extreme_valid`, `test_strip_metadata_text_preserved`, `test_strip_preset_config`, `test_strip_metadata_images_preserved`
- `justpdf-core/tests/compress_strip.rs` — what is kept and removed, through `compress_pdf`

## Reference behaviour
**None.** The identification rules above come from veraPDF's profiles; no output was run through a validator. Through the CLI on 2026-12-22 a Factur-X-shaped file kept its name tree, `/AF`, `/Metadata`, `/OutputIntents` and file bytes under all four presets, a file with a page `/AF` and no declaration lost both under `extreme` (1.14 KB to 0.59 KB), and a file with JavaScript in nine places kept none of it (*measured*).

## Cross-cutting invariants
- [Shared object rewrite](../invariant/shared-object-rewrite.md)
- [Tree traversal cycles](../invariant/tree-traversal-cycles.md)

## Blast radius
- [Embedded files](embedded-files.md), [ZUGFeRD](zugferd.md) — read the name tree this pass keeps or removes.
- [Actions](actions.md) — this pass has its own rule for what a JavaScript action is and how a `/Next` chain runs; it does not use that model.
- [Document modifier](document-modifier.md) — stripping finds the catalog through `catalog_ref`, which holds only while no stage renumbers objects.
- [Compress presets](compress-presets.md) — `high` turns on `strip_metadata` and `extreme` adds `strip_extras`; the web's copy for Balanced claims a metadata strip `medium` does not do.
- [Compress WASM](compress-wasm.md), [CLI](cli.md) — each shows `conformance_preserved`.
- [Sanitize](sanitize.md) — ADR 0005's metadata, attachment and JavaScript categories remove what this pass strips by size rather than by promise, and both keep a PDF/A or PDF/UA declaration. Not built: #310.

## Known holes / open
- Before #58 (measured 2026-10-07 and 2026-12-22 on 361510f with the CLI): `high` removed the XMP and `/OutputIntents` of a Factur-X-shaped file and the structure tree of PDF/A-2A and PDF/UA files; `extreme` also dropped the name tree while `/AF` kept the bytes, and left JavaScript in seven of nine places. npm's compress-wasm still does until its next release.
- A script outside a JavaScript action stays: a Rendition action's `/JS` and scripts inside `/XFA` (*measured* 2026-12-22), and those inside a 3D stream (inferred). Tracked: #498
- A file embedded through another route stays: RichMedia assets, and the `/MCAF` property lists PDF 2.0 marked content uses for associated files (inferred).
- The structure tree root's own `/AF` (PDF 2.0) goes in a PDF/UA document; only its elements' stay (inferred).
- Every preset Flate-encodes the catalog's XMP, which PDF/A-1 forbids (veraPDF 1B, clause 6.7.2 test 2), while the report names the declared PDF/A-1 (*measured* by check-it, 2026-12-22). It was so before #58; not fixed there, since it changes what `low` and `medium` write. Tracked: #497
- An XMP whose `/Filter` is an indirect reference declares nothing and is removed, since compression decodes it without the document, and [Stream filters](stream-filters.md) then ignores references (*measured* by check-it, 2026-12-22; #443 left this read as it is). Not tracked by an issue.
- `metadata_items_stripped` can differ between two runs on one file where scripts reach the same nested actions through a shared `/Next` list, since the objects are stripped in an order that changes from run to run: 97 of 3,000 random action graphs, four runs each (*measured* 2026-12-22). No script was left in any of them. The order is #499.
- With `structural` off no GC runs, so what this pass unlinks is still written as unreferenced objects (inferred).
- Other stages are not checked against the declared standard; only the strip knobs hold back.
