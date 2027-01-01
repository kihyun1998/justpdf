# CLI Tool

## Installation

```bash
cargo install justpdf-cli
```

Prebuilt binaries are attached to each GitHub release. Page numbers on the command line are **1-based**.

## Commands

### Document info
```bash
justpdf info input.pdf
justpdf info encrypted.pdf --password secret
```

### Extract text
```bash
justpdf text input.pdf
justpdf text input.pdf --page 1
justpdf text input.pdf --format markdown   # plain, html, json, markdown
```

### Render pages
```bash
justpdf render input.pdf -o page.png --dpi 300            # page 1
justpdf render input.pdf --page 3 -F jpeg --quality 90 -o page3.jpg
justpdf render input.pdf --all -o pages/                  # every page into a directory
justpdf render input.pdf -F svg -o page.svg
```

### Merge PDFs
```bash
justpdf merge doc1.pdf doc2.pdf -o merged.pdf

# A signed input that allows only appending needs an opt-in; its signatures are
# left out, and only their look stays
justpdf merge signed.pdf doc2.pdf -o merged.pdf --allow-invalidating-signatures
```

### Split (extract pages)
```bash
justpdf split input.pdf --pages 1-5 -o first-five.pdf     # also "1,3,5" or "2-"
```

The pages are written in the order given, and what only the other pages used is left out. Bookmarks and links to a page that is not written stay, and lead nowhere; form field values and bookmark titles stay too, so this does not hide content.

### Compress
```bash
justpdf compress input.pdf --preset high -o smaller.pdf  # low, medium (default), high, extreme
justpdf compress input.pdf --analyze                      # pages, images, image bytes, encryption; writes nothing
justpdf compress input.pdf -o smaller.pdf --verbose       # also print what changed (stderr)
justpdf compress secret.pdf -o smaller.pdf --password pw  # output is written WITHOUT encryption
```

Override individual preset settings; a flag wins over the preset, unset knobs keep the preset value:

```bash
justpdf compress input.pdf --preset high --no-strip-metadata --jpeg-quality 80 -o out.pdf
```

- On/off pairs: `--structural`, `--compress-streams`, `--font-subsetting`, `--strip-metadata`, `--strip-extras`, `--grayscale` (each with a `--no-` form)
- Images: `--jpeg-quality <1-100>`, `--max-dpi <N>`, `--skip-below <bytes>`, `--no-image-recompress`, `--no-downscale`

Unused-resource removal follows the preset and has no flag.

### Encrypt / decrypt
```bash
justpdf encrypt input.pdf --owner-password owner --user-password user -o locked.pdf
justpdf encrypt input.pdf --owner-password owner --no-print --no-copy -o locked.pdf
justpdf decrypt locked.pdf --password user -o unlocked.pdf
```

`encrypt` uses AES-128.

### Clean
```bash
justpdf clean input.pdf -o cleaned.pdf
```

### Signed input

`compress`, `clean`, `split`, `encrypt`, `decrypt` and `merge` write a whole new file, in which the signatures of the input are not valid. An input whose `/SigFlags` has AppendOnly set is refused (exit code 1) unless `--allow-invalidating-signatures` is given:

```bash
justpdf compress signed.pdf -o smaller.pdf --allow-invalidating-signatures
```

### Input with unreadable objects

`compress`, `clean`, `split`, `encrypt` and `decrypt` leave out an object of the input that cannot be read, for example one in a corrupt stream. The output is written, a reference to the object reads as null in it, and stderr has one line per object:

```
warning: object 10 0 could not be read and was left out: stream decode error (FlateDecode): object stream 9: deflate decode error: corrupt deflate stream
```

`clean`, `compress` and `split` also remove objects that nothing refers to any more. A readable object that only an unreadable one refers to goes with it, and no line names it: when the page tree cannot be read, for example, `clean` and `compress` write a file without the pages. `split` stops with an error there, writes nothing and exits with code 1. It does the same when a page you name cannot be read, and when part of the page tree cannot be read and the number of pages found is not the one the file gives, since the pages could then have other numbers than you expect. A file that lacks a single page still gives its other pages.

The exit code is then 3 ([Exit codes](#exit-codes)).

### Convert
```bash
justpdf convert document.epub -o output.pdf
justpdf convert report.docx -o preview.png
justpdf convert input.pdf -o page1.svg      # PDF → svg / png (first page) / txt
```

Supported inputs: PDF, plain text, SVG, EPUB, CBZ, XPS, DOCX/XLSX/PPTX, MOBI/PRC, FB2. The output format comes from the output extension, or `-F`.

### Sign
`justpdf sign` is not implemented yet: it writes nothing and exits with code 1.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | Success |
| 1 | Error |
| 2 | Invalid arguments |
| 3 | The output was written without the objects that could not be read; each is named on stderr |
