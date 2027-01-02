# AcroForm field model

## What it is
Walks the `/AcroForm /Fields` tree (`parse_acroform`, `walk_field_tree`) and builds one `FormField` per terminal field (text, checkbox, radio button, push button, combo box, list box, signature), with its widgets and the attributes it inherits (`/FT`, `/Ff`, `/DA`, `/Q`, `/MaxLen`).

## Governing decisions
**None.** [ADR 0005](../../adr/0005-sanitizing-removes-unpainted-text-by-category.md) leaves form field values, field names and `/Opt` out of sanitizing (they are painted through appearances, so they are redaction's) and puts a field's `/TU` and `/TM` in its annotation-text category; it decides [Sanitize](sanitize.md), not this model. [ADR 0004](../../adr/0004-redaction-never-under-erases.md) decides that redaction detaches widgets it removes and removes a field left without widgets (*Taking widgets out*, below).

## Design model
From reading the source, and from the maintainer decisions cited.
- **Entry**: `/AcroForm` direct or indirect. `/Fields` is read only as a direct array, and only its reference entries are walked (inferred: an indirect `/Fields` array gives an AcroForm with no fields). A field without a known `/FT` (own or inherited) is skipped.
- **Cycles and budget**: a field that lists its own ancestor as a kid is `CircularReference`; going over the visit budget through shared fields is `LimitExceeded` — [Tree traversal cycles](../invariant/tree-traversal-cycles.md). Each widget kid is charged to the budget as a field was (`budget.enter` on the widget). A field nested past the shared limit there is `LimitExceeded` too; the top field is the first level, and a widget is none (`is_widget`).
- **One `FormField` per terminal field** (#204): a kid with neither `/T` nor `/Kids` is a widget of its parent, collected in `FormField::widgets`; the parent is the field, holding `/V`, and its `rect` is its own or its first widget's. A field and widget in one dictionary (no `/Kids`) has itself as its only widget. Kids that are fields are walked in turn; a field with both kinds of kid is a field of its own as well.
  - Maintainer decision (2026-10-22, #204): fix the model rather than have fill follow `/Parent`, so the field tree is walked in one place.
  - Until #204 each widget kid became a separate field with the parent's name and no `/V`, so a radio group read as two fields valued `None` and `set_field_value` wrote `/V` on the first widget (measured, `tests/form_fill.rs` against master, #204).
- **Text**: `/T` is decoded lossily (`from_utf8_lossy`) and `full_name` is the parent's name and `.` and the partial name — [Text string encoding](../invariant/text-string-encoding.md). `value_as_string` decodes `/V` the same way.
- **Choice options and selection** (#346):
  - `FormField::options` holds a `ChoiceOption` per `/Opt` entry. A pair `[export display]` gives both values; a string gives the same text for both.
  - `FormField::indices` is `/I` (non-negative integers).
  - `selected_values()` gives the export values of the options at `indices` when it is not empty, else `/V`: a string or name as one value, an array as its strings.
  - This follows pdf.js `ChoiceWidgetAnnotation` (raw source, read 2026-10-23, #346), where `/I` comes first ("Acrobat itself is using it whatever the V entry is").
  - Until #346, `options` held display texts only, so an export value that differed from its display text matched nothing, and an array `/V` read as nothing (measured, #346 triage).
  - `/Opt` is read from the field only. pdf.js also inherits it from a parent field (its issue 8094); that is not done here (#359).
- **`FormField::max_len`** is the field's `/MaxLen` when it is a non-negative number, a real rounded (another value counts as 0), else its nearest ancestor's, else 0 (#332).
- **`FormField::quadding`** is the field's `/Q` when it is 0, 1 or 2, else its nearest ancestor's, else the AcroForm's, else 0 (#325).
- **`FormField::default_appearance`** is the field's `/DA` string, else its nearest ancestor's, else the AcroForm's. A widget's own `/DA` is not read here; [Form fill](form-fill.md) reads it per widget (#347).
- `page_obj_num` is always `None` (`walk_field_tree`).
- **Taking widgets out** (`Detached::of`, #212), which [Redaction](redaction.md) calls with the annotations it removes:
  - **The tree is read both ways**: a field is above a node that its `/Kids` lists, and above a removed or shown widget that names it as `/Parent`, also where it is not under `/Fields`. A page, a page tree node and the catalog are no field, so a page wrongly named as `/Parent` stays (*measured*, `a_field_only_its_widget_names_goes_and_a_page_named_as_parent_stays`). Any other dictionary there is one, whatever its `/Type`, as `parse_acroform` reads it (*measured*, `a_field_with_a_type_of_its_own_goes_as_any_other`). A widget written directly in `/Annots` counts through its `/Parent` (*measured*, `a_widget_written_in_the_page_counts_as_any_other`).
  - **A field above a removed widget goes** unless a kid outside the removed ones is left, a shown widget names it as `/Parent`, or it is a shown widget itself. A kid field without widgets counts as left, since it held data before; a kid that is no dictionary does not (*measured*, `ancestors_left_empty_go_and_one_with_another_field_stays`, `a_field_stays_where_it_is_shown_itself_or_by_a_widget_it_does_not_list`, `a_kid_that_is_no_object_does_not_keep_a_field`). A kid that is only a widget (`is_widget`) and that no page lists is not left: it shows nothing, as after its page was deleted (*measured*, `a_widget_on_no_page_does_not_keep_a_field`).
  - It is decided from what stays upward, not by recursion, so fields that list each other do not keep each other (*measured*, `fields_that_name_each_other_do_not_keep_each_other`), and each entry of a `/Kids` array is read once however many fields share the array (inferred).
  - **A field that stays keeps `/V`, `/DV`, `/RV`, `/Opt` and `/I` only where a widget left takes its value from it**: where every kid left has a `/V` of its own, only the removed widget showed them (technical choice under ADR 0004; *measured*, `a_value_no_widget_left_shows_goes`). A kid field without a widget counts as taking it; a widget on no page does not, and one without a `/T` goes along, since its appearance holds the value (*measured*, `a_widget_on_no_page_goes_with_the_value_it_would_show`).
  - **A field left without kids loses its `/Kids`**: `walk_field_tree` reads a field with an empty one as having no widget and leaves it out (*measured*, `a_field_stays_where_it_is_shown_itself_or_by_a_widget_it_does_not_list`).
  - A removed field and widget in one dictionary that still has other kids stays as a field, with the entries of a field only (`FIELD_ENTRIES`; *measured*, `a_field_in_the_area_that_has_another_widget_stays_as_a_field`).
  - `/Fields` and `/CO` lose what went, each written directly or as a reference. An `/Opt` entry per widget stays, since appearance states name it by position (inferred). `/SigFlags` stays as it was (inferred).
- **Bounds on input**: the number of fields and widgets is bounded by the visit budget; the depth by the shared limit, and `full_name` is copied per field with the whole path, outside the budget (below).

## Code
- `justpdf-core/src/form/types.rs` — `FieldType`, `FieldFlags`, `ChoiceOption`, `FormField`, `FormField::value_as_string`, `FormField::selected_values`, `FormField::is_checked`, `AcroForm`
- `justpdf-core/src/form/parse.rs` — `has_form_fields` (whether `/Fields` lists any, through a reference too, #538), `acroform_dict` (catalog → `/AcroForm`, direct or indirect; shared with `detect_signatures` and `sign::signatures_append_only`, #463), `parse_acroform`, `InheritedField`, `quadding`, `walk_field_tree`
- `justpdf-core/src/form/detach.rs` — `PageAnnotations`, `Detached`, `FieldTree`, `field_above`, `FIELD_ENTRIES`, `VALUE_ENTRIES`; tests in `justpdf-core/tests/redaction_annotations.rs`
- `justpdf-core/src/form/xfa.rs` — `XfaRemoval`: whether the form exists only as XFA, and what `/XFA` holds; the rule is [Redaction](redaction.md)'s (*The XFA form*)

## Reference behaviour
- pdf.js `ChoiceWidgetAnnotation` for choice selection (#346, raw source read 2026-10-23).
- Clause to compare against: ISO 32000-2 §12.7.

## Cross-cutting invariants
- [Text string encoding](../invariant/text-string-encoding.md)
- [Tree traversal cycles](../invariant/tree-traversal-cycles.md)
- [Integers written as reals](../invariant/integers-written-as-reals.md) — `/MaxLen`.

## Blast radius
- [Form fill](form-fill.md) — writes `/V` on `field_ref` and `/AS` and `/AP` on each of `widgets`; a change to what counts as a field or a widget changes where fill writes.
- [Form appearance](form-appearance.md) — draws from `FormField` (value, options, indices, flags, `default_appearance`, `quadding`, `max_len`, first widget); an inheritance rule changed here changes every generated appearance.
- [Form flatten](form-flatten.md) — gates on `parse_acroform` returning a form, then walks the pages' `/Annots` itself; a document whose AcroForm this parser rejects is not flattened.
- [Signature detection](signature-detection.md) — walks the same field tree with its own code (`sign/detect.rs — collect_sig_fields`), which neither has #204's widget-kid rule nor inherits `/FT`: a field with `/Kids` is always descended into and only a dictionary with its own `/FT /Sig` counts (inferred). A tree rule changed here is not seen there.
- [Redaction](redaction.md) — takes widgets and fields out with `form/detach.rs`, whose own rule for what is a field or a widget has to follow this model, and tells an XFA-only form by the `/FT` values `walk_field_tree` knows (`form/xfa.rs`).
- [Facade](facade.md) — `Document::form_fields` returns `AcroForm` and `FormField`, so a field change is a public API change.

## Known holes / open
- `walk_field_tree` gives every field its own copy of the whole path (`full_name`, built by `format!`) and of an inherited `/DA` (`default_appearance`), outside the visit budget. A long `/T` or `/DA` on one field is copied into each field below it, so the text copied is quadratic in file size: 4,000 fields under one with a 160 KB `/T`, a 458 KB file, hold 640 MB of names (327 ms), and the same with `/DA` (339 ms) (*measured* 2026-12-28, release). #351 left `full_name` out on the ground that a name costs at most the depth times its length, which holds for one field, not for their sum. Tracked: #529
- `/Opt` is not inherited from a parent field. Tracked: #361
- An indirect `/Fields` array reads as no fields (inferred, not run).
- Text strings are read as lossy UTF-8, so a UTF-16BE `/T` or `/V` becomes U+FFFD. Tracked: #33
