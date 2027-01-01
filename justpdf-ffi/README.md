<img alt="justpdf" src="https://raw.githubusercontent.com/kihyun1998/justpdf/master/logo/readme/justpdf-readme-light.png" width="320">

# justpdf-ffi

C FFI bindings for the [justpdf](https://github.com/kihyun1998/justpdf) project.

Exposes justpdf functionality through a C-compatible API using opaque handles and error codes.

## Usage

Link against the built `justpdf_ffi` shared library and include the header.

### Example

```c
#include "justpdf.h"

JustPdfDocument *doc;
justpdf_open("document.pdf", &doc);

char *text;
justpdf_extract_all_text(doc, &text);
printf("%s\n", text);

justpdf_free_string(text);
justpdf_close(doc);
```

## API Pattern

- Functions return integer error codes (0 = success)
- Document and resource handles are opaque pointers
- Strings returned by the library must be freed with `justpdf_free_string`
- Documents must be closed with `justpdf_close`

## Page size and rotation

`justpdf_page_size` gives the visible box (CropBox, else MediaBox) in points before the page's rotation, and `justpdf_page_rotation` the rotation the page is rendered with, in degrees clockwise: 0, 90, 180 or 270. Where it is 90 or 270, the rendered image is `height` wide and `width` tall: a 600 × 200 page with a rotation of 90 renders 200 × 600 at 72 dpi.

```c
double width, height;
int rotation;
justpdf_page_size(doc, 0, &width, &height);
justpdf_page_rotation(doc, 0, &rotation);
```

## Building

```bash
cargo build -p justpdf-ffi --release
```

The shared library will be in `target/release/`.

## Repository

[https://github.com/kihyun1998/justpdf](https://github.com/kihyun1998/justpdf)

## License

MIT OR Apache-2.0
