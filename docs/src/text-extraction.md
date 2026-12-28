# Text Extraction

## Basic Extraction

```rust
use justpdf::Document;

let doc = Document::open("input.pdf")?;
let text = doc.text()?;
println!("{text}");
```

## Per-Page Extraction

```rust
for page in doc.pages() {
    println!("--- Page {} ---", page.index() + 1);
    println!("{}", page.text()?);
}
```

## Structured Text

`Page::text_structured` returns a `justpdf_core::text::PageText` with characters, lines and blocks, each carrying position information — useful for table extraction and layout analysis.

```rust
let structured = doc.page(0)?.text_structured()?;
println!(
    "{} chars, {} lines, {} blocks",
    structured.chars.len(),
    structured.lines.len(),
    structured.blocks.len()
);
```

On a page set in columns of body text, a line ends at the gutter between the columns, and the blocks, like the plain text, give the left column before the right one. A line across the columns, such as a title, ends the columns above it. A table row stays one line, except where its cells on both sides of the gutter read as body text, the table stands close to the columns, or it stands between them with no line across.

A word split by a hyphen at a line end is joined in the plain text and in `TextBlock::text`: `the token rep-`, `resentations are fed` give `the token representations`, `are fed`. The hyphen stays where the page spells the word only with it, or where a part already has one, as in `state-of-the-art`. A compound the page does not spell elsewhere loses its hyphen. Before an uppercase letter or a digit, or after a digit, the line stays as drawn. `PageText::lines` holds every line as drawn.

## Search

```rust
for (page_index, hits) in doc.search("keyword")? {
    for hit in &hits {
        println!("page {}: {:?}", page_index + 1, hit.matched_text);
    }
}

// Case-insensitive search on one page
let hits = doc.page(0)?.search_case_insensitive("Keyword")?;
```

Search sees a space where the extracted text has one, also where the page draws none and at a line end: `the Transformer` is found, `theTransformer` is not. After a Chinese or Japanese character or punctuation mark a line end is no space, and after a Hangul character, also with such marks after it as in `《책》`, both spellings are found. A word split by a hyphen at a line end is found joined and with the hyphen: `represen-`, `tations` by `representations` and `represen-tations`.

Each hit carries `quads`, one box for each line the match covers, and `quad`, the box around all of them. A match covers whole characters: where `ffi` is one glyph, `off` is reported as `offi`.
