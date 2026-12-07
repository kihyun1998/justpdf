The refactoring standard: one line per choice, its reason and the issue it came from. `check-it`'s refactoring reviewer reads it; `ask-it` adds a line only where the person keeps it.

- Helpers repeated across integration-test binaries live in `justpdf-core/tests/common/`, each file included with `#[path]` where every item in it is used: copies drift apart, as `zlib_of` had (#161).
- A mapping written twice in one module becomes one function, each caller keeping its own default: the colour-space component counts of `image_info` and `decode_limit` (#161).
- A fact the map states lives in one note, the one whose code owns it; the other notes link to it instead of restating it: restated copies drift, as `signing.md`'s list of write sites did (#463, #213).
