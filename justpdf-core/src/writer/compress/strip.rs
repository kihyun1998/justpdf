use std::collections::{HashMap, HashSet};

use super::{CompressOptions, CompressStats, find_object_dict, get_stream_decoded_data};
use crate::conformance::{DeclaredConformance, declared_conformance};
use crate::object::{PdfDict, PdfObject};
use crate::writer::PdfWriter;
use crate::writer::modify::DocumentModifier;

const STRUCTURE_FILES: &[u8] = b"StructElem/AF";

pub(super) fn strip_non_essential(
    modifier: &mut DocumentModifier,
    options: &CompressOptions,
    stats: &mut CompressStats,
) {
    let catalog_num = modifier.catalog_ref().obj_num;
    let Some(mut catalog) = find_object_dict(catalog_num, modifier) else {
        return;
    };
    let mut protection = Protection {
        declarations: declarations(&catalog, modifier),
        held: HashSet::new(),
    };
    let mut removed = 0;

    if options.strip_metadata {
        removed += protection.strip(
            &mut catalog,
            &[
                b"Metadata",
                b"StructTreeRoot",
                b"OutputIntents",
                b"PieceInfo",
                b"MarkInfo",
            ],
        );
    }

    if options.strip_extras {
        removed += protection.strip(&mut catalog, &[b"AA"]);
        let trees: &[&'static [u8]] = &[b"EmbeddedFiles", b"JavaScript"];
        match catalog.get(b"Names").cloned() {
            Some(PdfObject::Reference(names_ref)) => {
                if let Some(mut names) = find_object_dict(names_ref.obj_num, modifier) {
                    removed += protection.strip(&mut names, trees);
                    modifier.set_object(names_ref.obj_num, PdfObject::Dict(names));
                }
            }
            Some(PdfObject::Dict(mut names)) => {
                removed += protection.strip(&mut names, trees);
                catalog.insert(b"Names".to_vec(), PdfObject::Dict(names));
            }
            _ => {}
        }
    }

    modifier.set_object(catalog_num, PdfObject::Dict(catalog));

    let mut page_keys: Vec<&'static [u8]> = Vec::new();
    if options.strip_metadata {
        page_keys.extend([&b"Thumb"[..], b"PieceInfo", b"LastModified"]);
    }
    if options.strip_extras {
        page_keys.push(b"AA");
    }
    for (_, obj) in &mut modifier.writer().objects {
        if let PdfObject::Dict(dict) = obj
            && dict.get_name(b"Type") == Some(b"Page")
        {
            removed += remove_keys(dict, &page_keys);
        }
    }

    if options.strip_extras {
        removed += ReferenceStripper::new(modifier.writer(), &mut protection).strip();
    }

    stats.metadata_items_stripped += removed;
    stats.conformance_preserved = protection.report();
}

fn remove_keys(dict: &mut PdfDict, keys: &[&[u8]]) -> usize {
    keys.iter().filter(|key| dict.remove(key).is_some()).count()
}

struct Declaration {
    label: String,
    needs: Vec<&'static [u8]>,
}

fn declarations(catalog: &PdfDict, modifier: &DocumentModifier) -> Vec<Declaration> {
    const FILES: [&[u8]; 5] = [
        b"Metadata",
        b"OutputIntents",
        b"EmbeddedFiles",
        b"AF",
        STRUCTURE_FILES,
    ];
    const TAGS: [&[u8]; 2] = [b"StructTreeRoot", b"MarkInfo"];

    let DeclaredConformance { pdfa, pdfua } = catalog
        .get_ref(b"Metadata")
        .and_then(|r| get_stream_decoded_data(r.obj_num, modifier))
        .map(|xmp| declared_conformance(&xmp))
        .unwrap_or_default();

    let mut found = Vec::new();
    if let Some(pdfa) = pdfa {
        let mut needs = FILES.to_vec();
        if pdfa.level == "A" {
            needs.extend(TAGS);
        }
        found.push(Declaration {
            label: format!("PDF/A-{}{}", pdfa.part, pdfa.level),
            needs,
        });
    }
    if let Some(part) = pdfua {
        found.push(Declaration {
            label: format!("PDF/UA-{part}"),
            needs: [&[&b"Metadata"[..], STRUCTURE_FILES], &TAGS[..]].concat(),
        });
    }
    if has_associated_files(catalog, modifier) {
        found.push(Declaration {
            label: "associated files".into(),
            needs: FILES.to_vec(),
        });
    }
    found
}

fn has_associated_files(catalog: &PdfDict, modifier: &DocumentModifier) -> bool {
    let files = match catalog.get(b"AF") {
        Some(PdfObject::Reference(r)) => modifier.find_object_pub(r.obj_num),
        direct => direct,
    };
    match files {
        Some(PdfObject::Array(files)) => !files.is_empty(),
        Some(PdfObject::Dict(_)) => true,
        _ => false,
    }
}

struct Protection {
    declarations: Vec<Declaration>,
    held: HashSet<&'static [u8]>,
}

impl Protection {
    fn needs(&self, key: &[u8]) -> bool {
        self.declarations.iter().any(|d| d.needs.contains(&key))
    }

    fn hold(&mut self, key: &'static [u8]) -> bool {
        let needed = self.needs(key);
        if needed {
            self.held.insert(key);
        }
        needed
    }

    fn strip(&mut self, dict: &mut PdfDict, keys: &[&'static [u8]]) -> usize {
        let mut removed = 0;
        for key in keys {
            if dict.contains_key(key) && !self.hold(key) {
                dict.remove(key);
                removed += 1;
            }
        }
        removed
    }

    fn report(&self) -> Option<String> {
        let labels: Vec<&str> = self
            .declarations
            .iter()
            .filter(|d| d.needs.iter().any(|key| self.held.contains(key)))
            .map(|d| d.label.as_str())
            .collect();
        (!labels.is_empty()).then(|| labels.join(", "))
    }
}

const ACTION_KEYS: [&[u8]; 4] = [b"OpenAction", b"A", b"NA", b"PA"];

const READS_PER_BYTE: usize = 4;
const EXTRA_READS: usize = 1 << 20;

struct ReferenceStripper<'a> {
    writer: &'a mut PdfWriter,
    protection: &'a mut Protection,
    positions: HashMap<u32, usize>,
    sizes: Vec<usize>,
    unread: usize,
    structure_files: HashSet<usize>,
    groups: HashMap<usize, bool>,
    replacements: HashMap<usize, Option<PdfObject>>,
    copies: HashSet<usize>,
    in_copy: bool,
    removed: usize,
}

impl<'a> ReferenceStripper<'a> {
    fn new(writer: &'a mut PdfWriter, protection: &'a mut Protection) -> Self {
        let sizes: Vec<usize> = writer.objects.iter().map(|(_, obj)| size(obj)).collect();
        let mut stripper = Self {
            positions: positions(&writer.objects),
            unread: READS_PER_BYTE * sizes.iter().sum::<usize>() + EXTRA_READS,
            sizes,
            writer,
            protection,
            structure_files: HashSet::new(),
            groups: HashMap::new(),
            replacements: HashMap::new(),
            copies: HashSet::new(),
            in_copy: false,
            removed: 0,
        };
        if stripper.protection.needs(STRUCTURE_FILES) {
            stripper.structure_files = stripper.lists_of_structure_files();
        }
        stripper
    }

    fn lists_of_structure_files(&self) -> HashSet<usize> {
        let mut lists = HashSet::new();
        for (_, object) in &self.writer.objects {
            any_dict(object, &mut |dict| {
                if is_structure_element(dict) {
                    lists.extend(dict.get(b"AF").and_then(|files| self.position(files)));
                }
                false
            });
        }
        lists
    }

    fn strip(mut self) -> usize {
        let mut i = 0;
        while i < self.writer.objects.len() {
            let removed = self.removed;
            self.in_copy = self.copies.contains(&i);
            self.strip_object(i);
            if self.in_copy {
                self.removed = removed;
            }
            i += 1;
        }
        self.removed
    }

    fn strip_object(&mut self, i: usize) {
        let object = &self.writer.objects[i].1;
        if self.is_javascript(object) || !any_dict(object, &mut has_stripped_key) {
            return;
        }
        let was_stripped_as_group = self.groups.contains_key(&i);
        let mut stripped = match object {
            PdfObject::Stream { dict, .. } => PdfObject::Dict(dict.clone()),
            other => other.clone(),
        };
        self.strip_value(&mut stripped);
        if self.groups.contains_key(&i) != was_stripped_as_group {
            return self.strip_object(i);
        }
        match (&mut self.writer.objects[i].1, stripped) {
            (PdfObject::Stream { dict, .. }, PdfObject::Dict(stripped)) => *dict = stripped,
            (object, stripped) => *object = stripped,
        }
    }

    fn strip_value(&mut self, value: &mut PdfObject) {
        match value {
            PdfObject::Array(items) => items.iter_mut().for_each(|item| self.strip_value(item)),
            PdfObject::Dict(dict) => {
                let files: &'static [u8] = if is_structure_element(dict) {
                    STRUCTURE_FILES
                } else {
                    b"AF"
                };
                for key in ACTION_KEYS {
                    self.strip_entry(dict, key, |this, action| this.keep(action, files));
                }
                self.strip_entry(dict, b"AA", |this, actions| this.keep_group(actions, files));
                for key in [&b"Next"[..], b"AF"] {
                    self.strip_entry(dict, key, |this, value| match this.lookup(&value) {
                        PdfObject::Dict(_) => this.keep(value, files),
                        _ => this.keep_group(value, files),
                    });
                }
                dict.values_mut().for_each(|value| self.strip_value(value));
            }
            _ => {}
        }
    }

    fn strip_entry(
        &mut self,
        dict: &mut PdfDict,
        key: &[u8],
        keep: impl FnOnce(&mut Self, PdfObject) -> Option<PdfObject>,
    ) {
        if let Some(value) = dict.remove(key)
            && let Some(kept) = keep(self, value)
        {
            dict.insert(key.to_vec(), kept);
        }
    }

    fn keep_group(&mut self, group: PdfObject, files: &'static [u8]) -> Option<PdfObject> {
        let PdfObject::Reference(_) = group else {
            return self.keep_entries(group, files);
        };
        let Some(i) = self.position(&group) else {
            return Some(group);
        };
        if !self.groups.contains_key(&i) {
            let files = if self.structure_files.contains(&i) {
                STRUCTURE_FILES
            } else {
                files
            };
            let kept = self.keep_entries(self.writer.objects[i].1.clone(), files);
            self.groups.insert(i, kept.is_some());
            self.writer.objects[i].1 = kept.unwrap_or(PdfObject::Null);
        }
        self.groups[&i].then_some(group)
    }

    fn keep_entries(&mut self, group: PdfObject, files: &'static [u8]) -> Option<PdfObject> {
        match group {
            PdfObject::Array(items) => {
                let was_empty = items.is_empty();
                let kept: Vec<_> = items
                    .into_iter()
                    .filter_map(|value| self.keep(value, files))
                    .collect();
                (was_empty || !kept.is_empty()).then_some(PdfObject::Array(kept))
            }
            PdfObject::Dict(entries) => {
                let mut kept = PdfDict::new();
                for (key, value) in entries.iter() {
                    if let Some(value) = self.keep(value.clone(), files) {
                        kept.insert(key.clone(), value);
                    }
                }
                (entries.is_empty() || !kept.is_empty()).then_some(PdfObject::Dict(kept))
            }
            other => Some(other),
        }
    }

    fn keep(&mut self, value: PdfObject, files: &'static [u8]) -> Option<PdfObject> {
        if self.is_javascript(&value) {
            self.removed += 1;
            return self.replacement(value);
        }
        let embeds_a_file = self
            .lookup(&value)
            .as_dict()
            .is_some_and(|spec| spec.contains_key(b"EF"));
        if embeds_a_file && !self.protection.hold(files) {
            self.removed += 1;
            return None;
        }
        Some(value)
    }

    fn replacement(&mut self, script: PdfObject) -> Option<PdfObject> {
        let Some(i) = self.position(&script) else {
            let actions = self.actions_after(script);
            return self.join(actions);
        };
        if !self.replacements.contains_key(&i) {
            let actions = self.actions_after(script);
            let replacement = self.join(actions);
            self.replacements.insert(i, replacement);
        }
        self.replacements[&i].clone()
    }

    fn join(&mut self, actions: Vec<PdfObject>) -> Option<PdfObject> {
        let mut actions = actions.into_iter();
        let first = actions.next()?;
        let rest: Vec<PdfObject> = actions.collect();
        let is_shared = matches!(first, PdfObject::Reference(_));
        if is_shared && rest.is_empty() {
            return Some(first);
        }
        let Some(mut joined) = self.read_action(first.clone()) else {
            return Some(first);
        };
        if !rest.is_empty() {
            let mut next = self.next_actions(&joined);
            next.extend(rest.into_iter().map(|action| match action {
                PdfObject::Reference(_) => action,
                direct => self.add(direct, false),
            }));
            joined.insert(b"Next".to_vec(), PdfObject::Array(next));
        }
        Some(self.add(PdfObject::Dict(joined), is_shared))
    }

    fn add(&mut self, object: PdfObject, is_copy: bool) -> PdfObject {
        let i = self.writer.objects.len();
        self.sizes.push(size(&object));
        let reference = self.writer.add_object(object);
        self.positions.insert(reference.obj_num, i);
        if is_copy || self.in_copy {
            self.copies.insert(i);
        }
        PdfObject::Reference(reference)
    }

    fn actions_after(&mut self, script: PdfObject) -> Vec<PdfObject> {
        let mut found = Vec::new();
        let mut path = Vec::new();
        let mut ancestors = HashSet::new();
        let mut pending = vec![(script, 0)];
        while let Some((action, depth)) = pending.pop() {
            for left in path.drain(depth..) {
                ancestors.remove(&left);
            }
            if !self.is_javascript(&action) {
                found.push(action);
                continue;
            }
            if let Some(i) = self.position(&action) {
                if !ancestors.insert(i) {
                    continue;
                }
                path.push(i);
            }
            if let Some(script) = self.read_action(action) {
                let next = self.next_actions(&script).into_iter().rev();
                pending.extend(next.map(|action| (action, path.len())));
            }
        }
        found
    }

    fn next_actions(&mut self, action: &PdfDict) -> Vec<PdfObject> {
        let Some(next) = action.get(b"Next") else {
            return Vec::new();
        };
        match self.lookup(next) {
            PdfObject::Dict(_) => vec![next.clone()],
            PdfObject::Array(_) => match self.read(next.clone()) {
                Some(PdfObject::Array(actions)) => actions
                    .into_iter()
                    .filter(|action| self.lookup(action).is_dict())
                    .collect(),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    fn read_action(&mut self, action: PdfObject) -> Option<PdfDict> {
        match self.read(action)? {
            PdfObject::Dict(action) => Some(action),
            _ => None,
        }
    }

    fn read(&mut self, value: PdfObject) -> Option<PdfObject> {
        let Some(i) = self.position(&value) else {
            return Some(value);
        };
        self.unread = self.unread.checked_sub(self.sizes[i])?;
        Some(self.writer.objects[i].1.clone())
    }

    fn position(&self, value: &PdfObject) -> Option<usize> {
        self.positions.get(&value.as_reference()?.obj_num).copied()
    }

    fn lookup<'v>(&'v self, value: &'v PdfObject) -> &'v PdfObject {
        match value {
            PdfObject::Reference(_) => self
                .position(value)
                .map_or(&PdfObject::Null, |i| &self.writer.objects[i].1),
            direct => direct,
        }
    }

    fn is_javascript(&self, action: &PdfObject) -> bool {
        self.lookup(action)
            .as_dict()
            .and_then(|action| action.get(b"S"))
            .is_some_and(|kind| self.lookup(kind).as_name() == Some(b"JavaScript"))
    }
}

fn positions(objects: &[(u32, PdfObject)]) -> HashMap<u32, usize> {
    let mut positions = HashMap::with_capacity(objects.len());
    for (i, (num, _)) in objects.iter().enumerate() {
        positions.entry(*num).or_insert(i);
    }
    for (num, _) in objects {
        let mut passed = HashSet::new();
        let mut last = *num;
        while let PdfObject::Reference(next) = &objects[positions[&last]].1
            && positions.contains_key(&next.obj_num)
            && passed.insert(last)
        {
            last = next.obj_num;
        }
        let end = positions[&last];
        for num in passed {
            positions.insert(num, end);
        }
    }
    positions
}

fn any_dict(value: &PdfObject, test: &mut impl FnMut(&PdfDict) -> bool) -> bool {
    match value {
        PdfObject::Array(items) => items.iter().any(|item| any_dict(item, test)),
        PdfObject::Dict(dict) | PdfObject::Stream { dict, .. } => {
            test(dict) || dict.iter().any(|(_, value)| any_dict(value, test))
        }
        _ => false,
    }
}

fn has_stripped_key(dict: &PdfDict) -> bool {
    [&b"AA"[..], b"Next", b"AF"]
        .iter()
        .chain(&ACTION_KEYS)
        .any(|key| dict.contains_key(key))
}

fn is_structure_element(dict: &PdfDict) -> bool {
    dict.get_name(b"S").is_some()
}

fn size(value: &PdfObject) -> usize {
    const SHORTEST_REFERENCE: usize = "1 0 R".len();
    1 + match value {
        PdfObject::Name(bytes) | PdfObject::String(bytes) => bytes.len(),
        PdfObject::Reference(_) => SHORTEST_REFERENCE,
        PdfObject::Array(items) => items.iter().map(size).sum(),
        PdfObject::Dict(dict) | PdfObject::Stream { dict, .. } => dict
            .iter()
            .map(|(key, value)| key.len() + size(value))
            .sum(),
        _ => 0,
    }
}
