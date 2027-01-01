<img alt="justpdf" src="https://raw.githubusercontent.com/kihyun1998/justpdf/master/logo/readme/justpdf-readme-light.png" width="320">

# justpdf-cli

Command-line tool for working with PDF files. Part of the [justpdf](https://github.com/kihyun1998/justpdf) project.

## Install

```bash
cargo install justpdf-cli
```

## Commands

| Command   | Description                      |
|-----------|----------------------------------|
| `info`    | Show PDF metadata and page count |
| `text`    | Extract text from a PDF          |
| `render`  | Render pages to PNG/JPEG/SVG     |
| `merge`   | Merge multiple PDFs              |
| `split`   | Extract a page range             |
| `encrypt` | Encrypt a PDF                    |
| `decrypt` | Decrypt a PDF                    |
| `clean`   | Rebuild the file                 |
| `compress`| Compress with a preset + overrides |
| `convert` | Convert between formats          |
| `sign`    | Not implemented yet (always fails) |

## Examples

```bash
justpdf info document.pdf
justpdf text document.pdf
justpdf render document.pdf --dpi 150 -o page.png
justpdf merge a.pdf b.pdf -o merged.pdf
justpdf compress document.pdf --preset high -o smaller.pdf
justpdf compress document.pdf --analyze
justpdf compress document.pdf --preset high --no-strip-metadata --jpeg-quality 80 -o out.pdf
justpdf split document.pdf --pages 1-5 -o part.pdf
justpdf encrypt doc.pdf --owner-password secret -o secured.pdf
```

Page numbers are 1-based. `compress`, `clean`, `split`, `encrypt`, `decrypt` and `merge` refuse a signed input whose `/SigFlags` has AppendOnly set, since rewriting it invalidates its signatures; `--allow-invalidating-signatures` writes it anyway. When an object of the input cannot be read, the same commands except `merge` write the output without it, print a warning that names it to stderr and exit with code 3. The other exit codes are 0 for success, 1 for an error and 2 for invalid arguments. `compress` keeps what a document that declares PDF/A, PDF/UA or associated files (Factur-X/ZUGFeRD invoices) needs, and prints `Preserved for conformance: …` when that held something back. Prebuilt binaries are attached to each GitHub release.

## Repository

[https://github.com/kihyun1998/justpdf](https://github.com/kihyun1998/justpdf)

## License

MIT OR Apache-2.0
