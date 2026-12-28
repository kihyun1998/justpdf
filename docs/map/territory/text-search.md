# Text search

## What it is
Finds a string in a page's extracted text — exactly, case-insensitively, or by a small regular-expression subset — and returns each match with its matched text, its character range in `PageText::chars`, a box for each line it covers and one box over them (`TextQuad`). The facade's `Document::search`, `Page::search` and `Page::search_case_insensitive` call `search_page`; the module's multi-page `search_exact`, `search_case_insensitive` and `search_regex` have no caller outside its tests.

## Governing decisions
**None.**

## Design model
From reading the source (`text/search.rs`, `text/search_text.rs`) and the tests. The items marked *decided* are the maintainer's, #435, 2026-12-28.
- **What is searched** (`SearchText`): the characters of `PageText::chars` in content order, with a space wherever [Text extraction](text-extraction.md) starts a new word (`boundaries`) and at a line end, unless the page draws one there (*decided*, for all three modes). It reads `chars` alone: a `PageText` with empty `lines` is searched too. A query without the space does not match where one was added: `theTransformer` does not find `the Transformer`, nor `there` the text `the resulting`, and letter-spaced `H E A D I N G` is not found by `HEADING` (*decided*). Declined with it: letting a query pass over any added space, which added 2,610 hits to 85,508 for the own words of 8 arXiv papers, most of the samples read being false.
- **Line ends** (`SearchText::fill`, `end_line`). A line ends at a `Boundary::Line`, where the baseline or the writing mode changes ([Text extraction](text-extraction.md), Words), so a character raised far enough for that is a line of its own. The first row that applies decides; "either" means a query matches with and without it:

  | The line ends in | Between it and the next line |
  |---|---|
  | a word split by a hyphen or soft hyphen, by the rule of [Reading order](reading-order.md) (`joined_end`) | the hyphen, either: `representations` and `represen-tations`. Where that rule keeps the hyphen (`fine-tune`), the hyphen |
  | another hyphen | nothing: `10-`, `20` is `10-20`. After a hyphen that stands alone, a space, either |
  | a Chinese or Japanese character or punctuation mark (`is_chinese_or_japanese`, below) | nothing |
  | a Hangul character | a space, either, since Korean breaks lines inside words too |
  | anything else | a space |

  The rows for split words, Chinese or Japanese and Hangul are *decided*; the rest are technical calls. Drawn spaces between a split word's hyphen and the next line are passed over with it. Unlike `TextBlock::text`, search joins a word whose halves are in two blocks or columns, where they are drawn one after the other.
- **Chinese and Japanese characters** (`is_chinese_or_japanese`): ideographs, kana and the punctuation of those scripts, so that `は、それ` is found over `これは、`, `それだ` (*decided*, punctuation included). Which characters count is a technical call, made on the blocks and names of Unicode 18.0.0:
  - **CJK Symbols and Punctuation** (U+3001 to U+303F) as a whole, though Korean uses some of its marks too (Known holes), but not the Hangul tone marks U+302E and U+302F. U+3000 is a drawn space.
  - Of **Halfwidth and Fullwidth Forms**, the fullwidth forms of ASCII punctuation and symbols (`，` `）` `！` `～`), the brackets U+FF5F and U+FF60 and the halfwidth marks U+FF61 to U+FF65 (`｡` `｣`). Fullwidth letters and digits are no punctuation and keep the space, as do the signs U+FFE0 to U+FFE6 (`￥`).
  - Punctuation that other scripts use too keeps the space, after an ideograph as well: ASCII, curly quotes, `…`, `—`.
- **Letters that a match may leave out** (`Letter::skip_to`): the "either" cases are marked in the text, not searched as two texts, so a query over several line ends can take the space at one and leave it at another. A run of them is left out as a whole from any point in it, which keeps a hyphen before thousands of drawn spaces linear.
- **What a match covers** (`SearchText::result`): whole `TextChar`s, the same way in all three modes (*decided*). `off` in `o|ffi|ce` gives `offi`, chars 0 to 2. An added space belongs to no `TextChar`: a match that starts or ends at one covers the drawn characters only, and one that covers no drawn character is not reported. `matched_text` is the text of the covered characters with the added spaces, without what the match left out. The same `(char_start, char_end)` is reported once, and `SearchOptions::max_results` (per page, 0 = unlimited) counts after that.
- **Exact and case-insensitive** (`search_page_exact`, `match_exact`): each match is looked for from one character after the start of the one before, so overlapping matches are found. Case-insensitive search lowercases the text and the pattern character by character (`char::to_lowercase`), so both sides use the same mapping: a whole-string lowercase would turn a final capital sigma into `ς` on one side only. Pinned by `a_non_ascii_pattern_is_found_at_every_occurrence` and `case_insensitive_matches_map_to_the_original_characters` (#416).
- **Regex** (`SimpleRegex`, instead of a regex crate): literals, `.`, `\d \w \s \D \W \S`, `[…]` and `[^…]`, `* + ? {n} {n,} {n,m}`, top-level `|`, and a leading `(?i)`. Everything else is a literal: `(ab)` matches the text `(ab)` and `^ab` matches nothing at a line start (measured 2026-10-30). Only a trailing `\` or a malformed `{…}` fails to compile: `search_regex` returns `Err` for those, `search_page` returns no matches. Matching backtracks per start position. A letter that may be left out is taken where the pattern matches it, and left out where the rest does not match with it, inside a repetition too: `가.{2}라` finds `가나`, `다라` over a line end. *Measured* 2026-12-28: for 60,000 random patterns on pages of 2 to 4 Hangul lines, a match was found exactly where one of the spellings with and without the spaces has one.
- **Boxes**: `TextChar::quad` ([Text extraction](text-extraction.md)) is the box of a character where it is drawn, and `SearchResult::quads` has the box over the matched characters of each line or vertical column, in the order of the text; `quad` is the box over all of them (*decided*). A gap inside a line does not split its box. *Measured* 2026-12-28 (`tests/text_search.rs`): `一` at 10 pt with `/W` 500 is x 297.5–302.5 and with w1y −500 and `/W` 1000 x 295–305, where they were 297.5–307.5 and 295–300; `World` in Courier at 12 pt under `0 12 -12 0 300 400 Tm` is x 288–300, left of the baseline, where it was right of it.
- **Turned and mirrored text** (`rejoin_turned_text`): extraction starts a new word at almost every letter there (#492), and taking its boundaries as they are would lose words search has always found. Where two characters are both turned (`is_turned`: the box reaches over 0.1 em, `TURNED_EM`, left of or below the origin) and the second stands one advance from the first, whatever the direction, there is no boundary. Of the boundaries left, one along the direction of the text is a word gap, any other a line end. The direction is that of the last two letters found one advance apart; before there are any, as in `1 2 3`, it is read from the box of the letter before the gap (`directions_by_box`). The box fits two directions, one for turned and one for mirrored text, and the gap is a word gap if it goes forward along either: in the other one that would be a line above. Extraction is not changed. A technical call, made while writing #435.
- **Measured** (2026-12-28, 8 arXiv papers, queries taken from the extracted lines, exact search, before and after #435): three words in a row on a line, 29,564 queries, 105 and 28,527 found; the last word of a line and the first of the next, no hyphen between, 6,776 queries, 4 and 6,060; words split by a hyphen at a line end, 802, joined spelling 314 and 733, with the hyphen 772 and 772. The samples of phrases not found are figure labels, formulas, table cells and lines of two columns that the file draws in another order than extraction reads them.
- **Bounds on input**: the pattern comes from the caller and the text from the page; neither is bounded. Exact search is linear in the page for a short pattern. *Measured* 2026-12-28, release, best of 7, before and after #435: a page of 104,000 characters, no match, 1.3–1.9 and 7.6–10.0 ms (its extraction takes 47–59 ms); 2,600 characters 0.03 and 0.16 ms; case-insensitive on the large page 10–13 and 9–11 ms. Regex search no longer copies the page at each match: `\w+` over 2,600 characters, 2,100 matches, 16–18 and 0.6–0.8 ms. `.*` over the same page is quadratic, 43–54 and 50–59 ms. A regex remembers the places after such a letter that it has tried (`Attempt::seen`): without that, 24 dots and a letter over 200 lines that each end in such a letter took 5 s and grew six to nine times with every 4 dots; with it 41–82 ms, on a machine busy with other work.

## Code
- `justpdf-core/src/text/search.rs` — `SearchResult`, `SearchOptions`, `search_page`, `search_page_exact`, `match_exact`, `search_page_regex`, `results`, `SimpleRegex`, `SimpleRegex::compile`, `SimpleRegex::find_at`, `SimpleRegex::try_match_parts`, `Attempt`, `Attempt::arrive`, `Step`, `Quantifier::bounds`, `split_alternatives`, `compile_sequence`, `parse_char_class`, `parse_quantifier_braces`, `search_exact`, `search_case_insensitive`, `search_regex`
- `justpdf-core/src/text/search_text.rs` — `SearchText`, `Letter`, `Match`, `SearchText::fill`, `SearchText::end_line`, `SearchText::result`, `SearchText::line_quads`, `rejoin_turned_text`, `directions_by_box`, `is_turned`, `TURNED_EM`, `is_chinese_or_japanese`, `is_hangul`
- `justpdf-core/tests/text_search.rs` — added spaces, line ends, whole glyphs and boxes, from a built PDF through extraction to `search_page`
- `justpdf/src/lib.rs` — `Document::search`, `Page::search`, `Page::search_case_insensitive`

## Reference behaviour
Read in the source at master on 2026-12-28 (inferred, #435); no output was compared.
- MuPDF `source/fitz/stext-search.c` turns a line end into a space, squeezes runs of spaces, joins a word at a line-end hyphen unless told not to, returns boxes for each match and leaves added characters at its ends out of them.
- pdf.js `web/pdf_find_controller.js` replaces a line end by a space, except after an ideograph or a character of U+3040 to U+30FF, and after a hyphen that follows a character other than a space; it joins `x-`, `y` without the hyphen. After Chinese or Japanese punctuation it has the space, where this search has none (*decided*, #435).

## Cross-cutting invariants
**None.**

## Blast radius
- [Text extraction](text-extraction.md) — `TextChar` order, Unicode and `quad` are the search text and the boxes, and `boundaries` decides where a space is added; a change in any of them changes what is found and where.
- [Reading order](reading-order.md) — `joined_end` and `Spellings` decide which line-end hyphens a match may leave out.
- [Facade](facade.md) — the only product caller; `search` results are public types (`SearchResult`, `TextQuad`).
- [Published docs](published-docs.md) — `docs/src/text-extraction.md` shows `doc.search` and `search_case_insensitive`.

## Known holes / open
- The regex path's `(?i)` folds each character to the first character of its lowercase (`c.to_lowercase().next()` in `SimpleRegex`), while plain case-insensitive search uses the whole lowercase: `İ` matches `i` there and not here (inferred, 2026-10-30).
- Unsupported regex syntax (groups, anchors) is matched literally instead of being rejected (measured, above).
- In vertical writing that is turned as well, a gap is taken for a column end until two characters have stood one advance apart, since `directions_by_box` reads each box as that of a horizontal letter (inferred, 2026-12-28).
- Korean uses some of the Chinese and Japanese marks too, such as `《》` and `「」`. After one at a line end a query matches only without a space, also where Korean has one: over `《책》`, `문서`, `《책》문서` is found and `《책》 문서` is not (*measured* 2026-12-28).
- Drawn spaces are searched as drawn: a no-break space does not match a space in the query, and two spaces in a row do not match one, though extraction shows one (inferred, 2026-12-28; the same before #435).
- Text drawn in another order than it is read is searched in the order drawn, so a phrase of the extracted text can be missed (measured, above).
- Open question for the maintainer: keep the hand-written `SimpleRegex`, or take a regex crate dependency?
