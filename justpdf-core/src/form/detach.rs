use std::collections::{HashMap, HashSet};

use crate::form::parse::is_widget;
use crate::object::{IndirectRef, PdfDict, PdfObject};
use crate::writer::page_tree::Objects;

const FIELD_ENTRIES: [&[u8]; 20] = [
    b"AA", b"DA", b"DS", b"DV", b"FT", b"Ff", b"I", b"Kids", b"Lock", b"MaxLen", b"Opt", b"Parent",
    b"Q", b"RV", b"SV", b"T", b"TI", b"TM", b"TU", b"V",
];
const VALUE_ENTRIES: [&[u8]; 5] = [b"V", b"DV", b"RV", b"Opt", b"I"];

#[derive(Default)]
pub(crate) struct PageAnnotations {
    pub(crate) numbers: HashSet<u32>,
    parents_of_direct: HashMap<u32, bool>,
}

impl PageAnnotations {
    pub(crate) fn add(&mut self, objects: Objects<'_>, entry: &PdfObject) {
        match entry {
            PdfObject::Reference(r) if objects.named(r).is_some() => {
                self.numbers.insert(r.obj_num);
            }
            PdfObject::Dict(widget) => {
                if let Some(parent) = field_above(objects, widget) {
                    let takes_value = self.parents_of_direct.entry(parent).or_default();
                    *takes_value |= !has_value(objects, widget);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn add_placed(&mut self, objects: Objects<'_>, entries: &[PdfObject]) {
        for entry in entries {
            let annotation = objects.resolved(entry).and_then(PdfObject::as_dict);
            if annotation.is_some_and(|dict| dict.contains_key(b"Rect")) {
                self.add(objects, entry);
            }
        }
    }

    fn with_parents_of_direct(&self) -> impl Iterator<Item = u32> + '_ {
        let numbers = self.numbers.iter();
        numbers.chain(self.parents_of_direct.keys()).copied()
    }
}

pub(crate) struct Detached {
    pub(crate) affected: HashSet<u32>,
    pub(crate) removed: HashSet<u32>,
    pub(crate) rewritten: HashMap<u32, PdfObject>,
}

impl Detached {
    pub(crate) fn of(
        objects: Objects<'_>,
        catalog: &IndirectRef,
        annotations: &PageAnnotations,
        shown: &PageAnnotations,
    ) -> Self {
        let may_show_a_field = |num: &u32| {
            let dict = objects.numbered(*num).and_then(PdfObject::as_dict);
            dict.is_some_and(|dict| may_be_a_widget(objects, dict))
        };
        if annotations.parents_of_direct.is_empty()
            && !annotations.numbers.iter().any(may_show_a_field)
        {
            return Self {
                affected: HashSet::new(),
                removed: annotations.numbers.clone(),
                rewritten: HashMap::new(),
            };
        }
        let mut tree = FieldTree::read(objects, shown);
        let affected = tree.affected_by(annotations);
        let live = tree.live(&affected);
        let is_gone = |num: &u32| affected.contains(num) && !live.contains(num);
        let inherited_from = tree.inherited_from(is_gone);

        let gone = affected.iter().copied().filter(is_gone);
        let gone = gone.filter(|num| objects.numbered(*num).is_some_and(|o| !o.is_array()));
        let removed = gone
            .chain(tree.left_without_value(&affected, &inherited_from))
            .collect();
        let kept: Vec<u32> = affected.intersection(&live).copied().collect();
        let mut detached = Self {
            affected,
            removed,
            rewritten: HashMap::new(),
        };
        for num in kept {
            match objects.numbered(num) {
                Some(PdfObject::Array(items)) => detached.rewrite_list(num, items),
                Some(PdfObject::Dict(field)) => {
                    let mut field = field.clone();
                    if annotations.numbers.contains(&num) {
                        erase_entries(&mut field, |key| !FIELD_ENTRIES.contains(&key));
                    }
                    if !inherited_from.contains(&num) {
                        erase_entries(&mut field, |key| VALUE_ENTRIES.contains(&key));
                    }
                    detached.remove_kids(objects, &mut field);
                    detached.rewritten.insert(num, PdfObject::Dict(field));
                }
                _ => {}
            }
        }
        detached.remove_from_form(objects, catalog);
        detached
    }

    fn remove_kids(&self, objects: Objects<'_>, field: &mut PdfDict) {
        let kids = field.get(b"Kids").and_then(|kids| objects.resolved(kids));
        let Some(PdfObject::Array(kids)) = kids else {
            return;
        };
        if self.remaining(kids).is_empty() {
            field.remove(b"Kids");
        } else {
            self.remove_from_list(field, b"Kids");
        }
    }

    pub(crate) fn remaining(&self, items: &[PdfObject]) -> Vec<PdfObject> {
        let is_removed = |item: &&PdfObject| {
            let named = item.as_reference();
            named.is_some_and(|r| self.removed.contains(&r.obj_num))
        };
        items.iter().filter(|i| !is_removed(i)).cloned().collect()
    }

    fn rewrite_list(&mut self, num: u32, items: &[PdfObject]) {
        let remaining = self.remaining(items);
        self.rewritten.insert(num, PdfObject::Array(remaining));
    }

    fn remove_from_list(&self, dict: &mut PdfDict, key: &[u8]) {
        if let Some(items) = dict.get_array(key) {
            let remaining = self.remaining(items);
            dict.insert(key.to_vec(), PdfObject::Array(remaining));
        }
    }

    fn remove_from_form(&mut self, objects: Objects<'_>, catalog_ref: &IndirectRef) {
        let catalog = objects.named(catalog_ref).and_then(PdfObject::as_dict);
        let Some((catalog, entry)) = catalog.and_then(|c| Some((c, c.get(b"AcroForm")?))) else {
            return;
        };
        let Some(PdfObject::Dict(form)) = objects.resolved(entry) else {
            return;
        };
        let mut form = form.clone();
        for key in [&b"Fields"[..], b"CO"] {
            if let Some(r) = form.get_ref(key)
                && let Some(PdfObject::Array(items)) = objects.named(r)
            {
                self.rewrite_list(r.obj_num, items);
            }
            self.remove_from_list(&mut form, key);
        }
        let form = PdfObject::Dict(form);
        match entry {
            PdfObject::Reference(r) => self.rewritten.insert(r.obj_num, form),
            _ => {
                let mut catalog = catalog.clone();
                catalog.insert(b"AcroForm".to_vec(), form);
                let catalog = PdfObject::Dict(catalog);
                self.rewritten.insert(catalog_ref.obj_num, catalog)
            }
        };
    }
}

fn erase_entries(dict: &mut PdfDict, is_erased: impl Fn(&[u8]) -> bool) {
    let keys: Vec<Vec<u8>> = dict.keys().filter(|key| is_erased(key)).cloned().collect();
    for key in keys {
        dict.remove(&key);
    }
}

struct FieldTree<'w> {
    objects: Objects<'w>,
    shown: &'w PageAnnotations,
    holders: HashMap<u32, Vec<u32>>,
}

impl<'w> FieldTree<'w> {
    fn read(objects: Objects<'w>, shown: &'w PageAnnotations) -> Self {
        let mut tree = Self {
            objects,
            shown,
            holders: HashMap::new(),
        };
        let mut lists = HashMap::new();
        for (num, object) in objects.all() {
            if objects.is_page_or_catalog(object) {
                continue;
            }
            match object.as_dict().and_then(|field| field.get(b"Kids")) {
                Some(PdfObject::Array(kids)) => {
                    tree.hold(num, kids);
                }
                Some(PdfObject::Reference(r)) => {
                    let Some(PdfObject::Array(kids)) = objects.named(r) else {
                        continue;
                    };
                    let list = r.obj_num;
                    if *lists.entry(list).or_insert_with(|| tree.hold(list, kids)) {
                        tree.holders.entry(list).or_default().push(num);
                    }
                }
                _ => {}
            }
        }
        for &num in &shown.numbers {
            tree.hold_by_parent(num);
        }
        tree
    }

    fn dict(&self, num: u32) -> Option<&'w PdfDict> {
        self.objects.numbered(num).and_then(PdfObject::as_dict)
    }

    fn hold(&mut self, holder: u32, kids: &[PdfObject]) -> bool {
        let mut has_kids = false;
        for kid in kids.iter().filter_map(PdfObject::as_reference) {
            if self.objects.named(kid).is_some_and(PdfObject::is_dict) {
                self.holders.entry(kid.obj_num).or_default().push(holder);
                has_kids = true;
            }
        }
        has_kids
    }

    fn hold_by_parent(&mut self, num: u32) {
        let field = self.dict(num);
        if let Some(parent) = field.and_then(|field| field_above(self.objects, field)) {
            self.holders.entry(num).or_default().push(parent);
        }
    }

    fn holders_of(&self, num: u32) -> impl Iterator<Item = u32> + '_ {
        self.holders.get(&num).into_iter().flatten().copied()
    }

    fn affected_by(&mut self, annotations: &PageAnnotations) -> HashSet<u32> {
        let mut affected: HashSet<u32> = annotations.with_parents_of_direct().collect();
        let mut pending: Vec<u32> = affected.iter().copied().collect();
        while let Some(num) = pending.pop() {
            self.hold_by_parent(num);
            pending.extend(
                self.holders_of(num)
                    .filter(|holder| affected.insert(*holder)),
            );
        }
        affected
    }

    fn live(&self, affected: &HashSet<u32>) -> HashSet<u32> {
        let kids = self.holders.keys().copied();
        let left = kids.filter(|num| {
            !affected.contains(num) && self.dict(*num).is_some() && !self.is_unshown_widget(*num)
        });
        let mut pending: Vec<u32> = left.chain(self.shown.with_parents_of_direct()).collect();
        let mut live = HashSet::new();
        while let Some(num) = pending.pop() {
            if live.insert(num) {
                pending.extend(self.holders_of(num));
            }
        }
        live
    }

    fn is_unshown_widget(&self, num: u32) -> bool {
        !self.shown.numbers.contains(&num) && self.dict(num).is_some_and(is_widget)
    }

    fn inherited_from(&self, is_gone: impl Fn(&u32) -> bool) -> HashSet<u32> {
        let left = || self.holders.keys().filter(|num| !is_gone(num));
        let have_kids: HashSet<&u32> = left().flat_map(|num| &self.holders[num]).collect();
        let without_widget = left().copied().filter(|num| {
            let dict = self.dict(*num);
            !have_kids.contains(num)
                && dict.is_some_and(|dict| {
                    !is_widget(dict) && subtype(self.objects, dict) != Some(b"Widget")
                })
        });
        let direct = self.shown.parents_of_direct.iter();
        let direct = direct.filter_map(|(parent, takes_value)| takes_value.then_some(*parent));
        let shown = self.shown.numbers.iter().copied().chain(direct);
        let mut pending: Vec<u32> = without_widget.chain(shown).collect();
        let mut reached = HashSet::new();
        while let Some(num) = pending.pop() {
            let holds_value = |dict| has_value(self.objects, dict);
            if reached.insert(num) && !self.dict(num).is_some_and(holds_value) {
                pending.extend(self.holders_of(num));
            }
        }
        reached
    }

    fn left_without_value(
        &self,
        affected: &HashSet<u32>,
        inherited_from: &HashSet<u32>,
    ) -> impl Iterator<Item = u32> {
        self.holders.keys().copied().filter(|num| {
            self.is_unshown_widget(*num)
                && self.holders_of(*num).any(|h| affected.contains(&h))
                && !self.holders_of(*num).any(|h| inherited_from.contains(&h))
        })
    }
}

fn has_value(objects: Objects<'_>, field: &PdfDict) -> bool {
    let value = field.get(b"V").and_then(|value| objects.resolved(value));
    value.is_some_and(|value| !value.is_null())
}

fn field_above(objects: Objects<'_>, widget: &PdfDict) -> Option<u32> {
    let parent = widget.get_ref(b"Parent")?;
    let field = objects.named(parent)?;
    let is_field = field.is_dict() && !objects.is_page_or_catalog(field);
    is_field.then_some(parent.obj_num)
}

fn may_be_a_widget(objects: Objects<'_>, dict: &PdfDict) -> bool {
    subtype(objects, dict).is_none_or(|name| name == b"Widget")
}

fn subtype<'v>(objects: Objects<'v>, dict: &'v PdfDict) -> Option<&'v [u8]> {
    objects.resolved(dict.get(b"Subtype")?)?.as_name()
}
