# Modifying PDFs

## Using the Modifier

`Document::modify` returns a `Modifier` working on a copy of the document; the original `Document` is not changed. An encrypted document is modified as it was opened — open a file with a user password with `Document::open_with_password` — and is written without encryption unless you keep or set it (see [Encryption](#encryption)).

```rust
use justpdf::Document;

let doc = Document::open("input.pdf")?;
let mut m = doc.modify()?;
m.delete_page(2)?;          // 0-based
m.set_title("Edited");
m.garbage_collect();        // drop objects no longer referenced
m.save("output.pdf")?;
```

Other operations: `insert_page`, `reorder_pages`, `select_pages`, `set_author`, `set_subject`, `set_keywords`, and `build()` to get the bytes instead of saving.

Page indices are 0-based and count the pages in document order. An index that names no page is an error (`Error::PageOutOfRange`), and the document stays as it was. So is an edit of a damaged file whose pages cannot be counted for certain: part of its page tree cannot be read, and the number of pages found is not the one the file gives. `insert_page` takes the number of pages as an index too, to add a page at the end.

`reorder_pages` names every page once: `m.reorder_pages(&[2, 0, 1])` puts the third page first. To keep only some of the pages, use `select_pages` ([Splitting](#splitting)).

Bookmarks, page labels and form fields are not adjusted when pages are added, moved or removed.

With the core functions `apply_redactions` and `pack_object_streams`, keep this order: apply redactions, edit pages, pack. A page edit after packing is an error, and so is a redaction after an edit that made two pages of one.

## Unreadable Objects

An object of the source that cannot be read is not copied, and a reference to it reads as null in the output. `unreadable_objects()` lists such objects with their number, generation and error message:

```rust
let m = doc.modify()?;
for object in m.unreadable_objects() {
    eprintln!("object {} {}: {}", object.obj_num, object.gen_num, object.error);
}
```

`compress_pdf` returns the same list in `CompressStats::unreadable_objects`.

## Signed Documents

`build()` and `save()` write the whole file again, which invalidates every signature in it. A document whose `/AcroForm /SigFlags` has AppendOnly set (a signer asked for its file to be changed only by appending) is refused with `JustPdfError::SignedDocument`, and nothing is written. Call `allow_invalidating_signatures()` to write it anyway: the signature fields are kept, and viewers show the signatures as invalid.

```rust
let mut m = doc.modify()?;
m.allow_invalidating_signatures();
m.save("rewritten-signatures-invalid.pdf")?;
```

The same rule applies to `compress_pdf` (`CompressOptions::allow_invalidating_signatures`) and `linearize` (its second argument). `incremental_save` appends to the file and keeps its signatures valid, so it needs no opt-in.

## Merging Documents

```rust
let merged = justpdf::merge(&["doc1.pdf", "doc2.pdf"], false)?;
std::fs::write("merged.pdf", merged)?;
```

`justpdf::merge_bytes` does the same for in-memory PDFs. The second argument is `allow_invalidating_signatures`, the opt-in above: with `true`, a signed input is merged too. What its signatures look like stays on the page, but the merged file is not signed.

`DocumentMerger` also takes photos, and documents opened with a password:

```rust
use justpdf::DocumentMerger;
use justpdf::core::PdfDocument;

let mut contract = PdfDocument::open("contract.pdf")?;
contract.authenticate(b"secret")?;

let mut merger = DocumentMerger::new();
merger.add_document(&contract)?;
merger.add_image(&std::fs::read("receipt.jpg")?)?;
std::fs::write("merged.pdf", merger.build(false)?)?;
```

Each JPEG or PNG gets a page of its own proportions, as large as an A4 sheet holds. A JPEG is turned upright by its EXIF orientation; an orientation in a PNG is not read.

The output is never encrypted, also where an input was. It holds the pages and their annotations; outlines, named destinations, form fields, signatures, attachments, page labels and the structure tree (tags) are left out. So are layer settings: what a layer that is off hides in the input shows in the output.

## Splitting

```rust
let doc = Document::open("input.pdf")?;
for i in 0..doc.page_count() {
    let mut m = doc.modify()?;
    m.select_pages(&[i])?;    // keep only page i
    m.garbage_collect();      // drop what only the other pages used
    m.save(format!("page_{}.pdf", i + 1))?;
}
```

`select_pages` keeps the pages you name, in the order you name them; a page named twice becomes two pages. Bookmarks and links to a page that is not kept stay, and lead nowhere. Do not use it to hide content: form field values, bookmark titles and the like of the other pages stay in the file.

## Encryption

To keep an encrypted document's encryption, call `preserve_encryption`. The output is encrypted as the original is — same `/Encrypt` dictionary and file key — so both of its passwords still open it, even when you opened it with only one of them:

```rust
let doc = Document::open_with_password("locked.pdf", b"user")?;
let mut m = doc.modify()?;
m.set_title("Edited");
m.preserve_encryption();
m.save("still-locked.pdf")?;
```

To encrypt with new passwords, set the encryption on the core modifier through `inner_mut()`, and `build()`/`save()` then write the document encrypted. Of `preserve_encryption` and `set_encryption`, the later call wins. The document information dictionary is kept, and the first `/ID` element of the original stays as the file's permanent identifier.

```rust
use justpdf::core::crypto::{EncryptionConfig, EncryptionMethod, Permissions};

let mut m = doc.modify()?;
m.inner_mut().set_encryption(EncryptionConfig {
    user_password: b"user".to_vec(),
    owner_password: b"owner".to_vec(),
    permissions: Permissions::allow_all(),
    method: EncryptionMethod::AES256,
    encrypt_metadata: true,
});
m.save("encrypted.pdf")?;
```

The CLI does the same with `justpdf encrypt` (always AES-128); `justpdf decrypt` writes the plaintext copy. For a new document, use `DocumentBuilder::set_encryption`.
