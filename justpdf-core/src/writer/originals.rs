use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::content::ContentOp;
use crate::error::{JustPdfError, Result};
use crate::object::{IndirectRef, PdfObject};

use super::PdfWriter;
use super::modify::{DocumentModifier, collect_references, reached_from};
use super::page_tree::Objects;
use super::page_uses::{Found, ListedPage, PageUses, Place, Reader, Scopes, Unread, Uses, dict_of};

pub(crate) struct Painted<'a> {
    pub(crate) content: &'a [ContentOp],
    pub(crate) annotations: &'a [PdfObject],
}

pub(crate) struct PageChange<'a> {
    pub(crate) page: &'a IndirectRef,
    pub(crate) pages: &'a [ListedPage],
    pub(crate) resources: Option<&'a PdfObject>,
    pub(crate) resources_place: Option<Place>,
    pub(crate) before: Painted<'a>,
    pub(crate) after: Option<Painted<'a>>,
    pub(crate) new_entries: &'a PdfObject,
}

const NAMED_ORIGINALS: [&[u8]; 4] = [b"XObject", b"Shading", b"Pattern", b"Properties"];

pub(crate) struct ErasedOriginals {
    pub(crate) selections: HashSet<usize>,
    pub(crate) entries: Vec<(&'static [u8], Vec<u8>)>,
    pub(crate) unused_copies: Vec<(&'static [u8], Vec<u8>)>,
    pub(crate) soft_masks: Vec<Vec<u8>>,
    pub(crate) removal: OriginalRemoval,
}

#[derive(Default)]
pub(crate) struct OriginalRemoval {
    pub(crate) erased: Vec<PdfObject>,
    pub(crate) kept: HashSet<Place>,
    gone: HashSet<Place>,
    mask_dicts: HashSet<u32>,
    category_dicts: HashSet<u32>,
    named_in: HashSet<u32>,
}

impl ErasedOriginals {
    pub(crate) fn of(
        modifier: &DocumentModifier,
        objects: Objects<'_>,
        page_uses: &mut PageUses,
        change: &PageChange<'_>,
    ) -> Result<Self> {
        let mut reader = Reader::new(modifier, objects);
        let own = change.page.obj_num;
        let place = change.resources_place.clone();
        let place = place.unwrap_or_else(|| Place::object(own).entry(b"Resources"));
        let resources = change
            .resources
            .map(|value| reader.follow(Some(place), value));
        let scopes = reader.page_scopes(resources.clone(), None);
        let new_scopes = reader.page_scopes(resources.clone(), Some(change.new_entries));
        let before = reader.uses(change.before.content, change.before.annotations, scopes);
        let after = match &change.after {
            Some(after) => reader.uses(after.content, after.annotations, new_scopes),
            None => Uses::default(),
        };
        let erased: HashSet<Place> = before
            .originals
            .difference(&after.originals)
            .cloned()
            .collect();

        let others = change.pages.iter().enumerate();
        let others = others.filter(|(_, page)| page.page_ref.obj_num != own);
        let graph = ResourceGraph::leading_to(&reader, change.pages, &erased);
        if let Some(stream) = after.unread.iter().find(|stream| graph.may_use(stream)) {
            let index = change.pages.iter().position(|p| p.page_ref == *change.page);
            return Err(unreadable_stream(index, change.page, stream));
        }
        let mut removal = graph.removal(&reader, page_uses, others, &erased)?;
        removal
            .gone
            .retain(|place| place.is_object() || place.object != own);

        let mut originals = Self {
            selections: selections_of(&reader, &change.after, new_scopes, &erased),
            entries: Vec::new(),
            unused_copies: Vec::new(),
            soft_masks: Vec::new(),
            removal,
        };
        if let Some(resources) = resources {
            originals.sort_entries(&reader, &resources, change, &erased, &after);
        }
        Ok(originals)
    }

    fn sort_entries(
        &mut self,
        reader: &Reader<'_>,
        resources: &Found<'_>,
        change: &PageChange<'_>,
        erased: &HashSet<Place>,
        after: &Uses,
    ) {
        let new_entries = change.new_entries.as_dict();
        for category in NAMED_ORIGINALS {
            let is_new = |name: &[u8]| {
                let new = new_entries.and_then(|entries| entries.get_dict(category));
                new.is_some_and(|new| new.contains_key(name))
            };
            for (name, entry) in reader.entries(resources, category) {
                let Some(place) = entry.place.filter(|_| !is_new(name)) else {
                    continue;
                };
                let is_unused = !after.originals.contains(&place);
                if erased.contains(&place) {
                    self.entries.push((category, name.to_vec()));
                } else if is_unused && !place.is_object() && place.object != change.page.obj_num {
                    self.unused_copies.push((category, name.to_vec()));
                }
            }
        }
        for (name, state) in reader.entries(resources, b"ExtGState") {
            let group = reader.mask_group(&state).and_then(|group| group.place);
            if group.is_some_and(|group| erased.contains(&group)) {
                self.soft_masks.push(name.to_vec());
            }
        }
    }
}

fn selections_of(
    reader: &Reader<'_>,
    after: &Option<Painted<'_>>,
    scopes: Scopes,
    erased: &HashSet<Place>,
) -> HashSet<usize> {
    let ops = after.iter().flat_map(|after| after.content.iter());
    let selects_an_erased_one = |op: &ContentOp| {
        matches!(op.operator.as_slice(), b"scn" | b"SCN")
            && reader
                .pattern_selected_by(op, scopes)
                .and_then(|pattern| pattern.place)
                .is_some_and(|place| erased.contains(&place))
    };
    ops.enumerate()
        .filter(|(_, op)| selects_an_erased_one(op))
        .map(|(index, _)| index)
        .collect()
}

impl OriginalRemoval {
    pub(crate) fn of_unused(
        modifier: &DocumentModifier,
        objects: Objects<'_>,
        page_uses: &mut PageUses,
        pages: &[ListedPage],
        candidates: &HashSet<Place>,
    ) -> Result<Self> {
        let reader = Reader::new(modifier, objects);
        let graph = ResourceGraph::leading_to(&reader, pages, candidates);
        let pages = pages.iter().enumerate();
        graph.removal(&reader, page_uses, pages, candidates)
    }

    pub(crate) fn apply(&self, writer: &mut PdfWriter) {
        let is_gone = |num: u32| self.gone.contains(&Place::object(num));
        writer
            .objects
            .retain(|(num, object)| !(object.is_stream() && is_gone(*num)));
        let mut direct: HashMap<u32, Vec<&[Vec<u8>]>> = HashMap::new();
        for place in self.gone.iter().filter(|place| !place.is_object()) {
            direct.entry(place.object).or_default().push(&place.path);
        }
        for (num, object) in &mut writer.objects {
            if self.named_in.contains(num) {
                self.remove_names(object, self.category_dicts.contains(num));
            }
            for path in direct.get(num).into_iter().flatten() {
                remove_at(object, path);
            }
        }
    }

    fn remove_names(&self, value: &mut PdfObject, is_category: bool) {
        match value {
            PdfObject::Dict(dict) | PdfObject::Stream { dict, .. } => dict.retain(|key, value| {
                let is_named = match key {
                    b"SMask" => self.is_mask_of_one(value),
                    b"Shading" => self.is_one(value),
                    _ => is_category && self.is_one(value),
                };
                if !is_named {
                    self.remove_names(value, NAMED_ORIGINALS.contains(&key));
                }
                !is_named
            }),
            PdfObject::Array(items) => {
                let items = items.iter_mut();
                items.for_each(|item| self.remove_names(item, false));
            }
            _ => {}
        }
    }

    fn is_one(&self, value: &PdfObject) -> bool {
        let number = value.as_reference().map(|r| r.obj_num);
        number.is_some_and(|num| self.gone.contains(&Place::object(num)))
    }

    fn is_mask_of_one(&self, value: &PdfObject) -> bool {
        match value {
            PdfObject::Reference(r) => self.is_one(value) || self.mask_dicts.contains(&r.obj_num),
            PdfObject::Dict(mask) => mask.get(b"G").is_some_and(|group| self.is_one(group)),
            _ => false,
        }
    }
}

fn remove_at(object: &mut PdfObject, path: &[Vec<u8>]) {
    let Some((last, above)) = path.split_last() else {
        return;
    };
    let holder = above.iter().try_fold(object, |value, key| match value {
        PdfObject::Dict(dict) | PdfObject::Stream { dict, .. } => dict.get_mut(key),
        _ => None,
    });
    if let Some(PdfObject::Dict(dict) | PdfObject::Stream { dict, .. }) = holder {
        dict.remove(last);
    }
}

fn each_category_dict(value: &PdfObject, found: &mut HashSet<u32>) {
    match value {
        PdfObject::Dict(dict) | PdfObject::Stream { dict, .. } => {
            for (key, value) in dict.iter() {
                match value {
                    PdfObject::Reference(r) if NAMED_ORIGINALS.contains(&key.as_slice()) => {
                        found.insert(r.obj_num);
                    }
                    value => each_category_dict(value, found),
                }
            }
        }
        PdfObject::Array(items) => items
            .iter()
            .for_each(|item| each_category_dict(item, found)),
        _ => {}
    }
}

struct ResourceGraph {
    leading: HashSet<u32>,
    leading_resources: HashSet<Place>,
    leading_appearances: HashSet<u32>,
}

impl ResourceGraph {
    fn leading_to(reader: &Reader<'_>, pages: &[ListedPage], originals: &HashSet<Place>) -> Self {
        let mut graph = Self {
            leading: HashSet::new(),
            leading_resources: HashSet::new(),
            leading_appearances: HashSet::new(),
        };
        if originals.is_empty() {
            return graph;
        }
        let mut resources: HashMap<Place, Vec<u32>> = HashMap::new();
        let mut appearances: HashMap<u32, Vec<u32>> = HashMap::new();
        let form = reader.at(&Place::object(reader.modifier().catalog_ref().obj_num));
        let form = form.and_then(|catalog| reader.entry(&catalog, b"AcroForm"));
        let form_resources = form.and_then(|form| reader.entry(&form, b"DR"));
        if let Some((place, found)) = form_resources.and_then(|dr| Some((dr.place.clone()?, dr))) {
            resources.insert(place, named_by(&found));
        }
        for page in pages {
            if let Some(place) = &page.resources
                && !resources.contains_key(place)
                && let Some(found) = reader.at(place)
            {
                resources.insert(place.clone(), named_by(&found));
            }
            let names = reader.appearance_numbers(&page.page_ref);
            appearances.insert(page.page_ref.obj_num, names);
        }

        let objects = reader.objects();
        let mut named_by_objects: HashMap<u32, Vec<u32>> = HashMap::new();
        let roots = resources.values().chain(appearances.values());
        reached_from(roots.flatten().copied().collect(), |num, pending| {
            let Some(object) = objects.numbered(num) else {
                return true;
            };
            if objects.is_page_or_catalog(object) {
                return true;
            }
            let mut named = Vec::new();
            collect_references(object, &mut named);
            for &name in &named {
                named_by_objects.entry(name).or_default().push(num);
            }
            pending.append(&mut named);
            true
        });
        let targets = originals.iter().map(|place| place.object).collect();
        graph.leading = reached_from(targets, |num, pending| {
            pending.extend(named_by_objects.get(&num).into_iter().flatten());
            true
        });

        let leads = |names: &[u32]| names.iter().any(|num| graph.leading.contains(num));
        let leading_resources = resources
            .into_iter()
            .filter(|(place, names)| leads(&[place.object]) || leads(names));
        graph.leading_resources = leading_resources.map(|(place, _)| place).collect();
        let leading_appearances = appearances.into_iter().filter(|(_, names)| leads(names));
        graph.leading_appearances = leading_appearances.map(|(page, _)| page).collect();
        graph
    }

    fn leads_from(&self, page: &ListedPage) -> bool {
        let resources = page.resources.as_ref();
        resources.is_some_and(|place| self.leading_resources.contains(place))
            || self.leading_appearances.contains(&page.page_ref.obj_num)
    }

    fn may_use(&self, stream: &Unread) -> bool {
        !self.leading.is_empty()
            && (stream.uses_what_the_caller_set || self.leading.contains(&stream.object))
    }

    fn removal<'p>(
        self,
        reader: &Reader<'_>,
        page_uses: &mut PageUses,
        pages: impl Iterator<Item = (usize, &'p ListedPage)>,
        originals: &HashSet<Place>,
    ) -> Result<OriginalRemoval> {
        let mut kept = HashSet::new();
        for (index, page) in pages.filter(|(_, page)| self.leads_from(page)) {
            let uses: Rc<Uses> = page_uses
                .of(reader, page)
                .map_err(|error| unreadable(Some(index), &page.page_ref, &error.to_string()))?;
            if let Some(stream) = uses.unread.iter().find(|stream| self.may_use(stream)) {
                return Err(unreadable_stream(Some(index), &page.page_ref, stream));
            }
            kept.extend(originals.intersection(&uses.originals).cloned());
        }
        let gone: HashSet<Place> = originals.difference(&kept).cloned().collect();
        let is_mask_of_one = |num: &u32| {
            let group = reader.objects().numbered(*num).and_then(dict_of);
            let group = group.and_then(|mask| mask.get_ref(b"G"));
            group.is_some_and(|group| gone.contains(&Place::object(group.obj_num)))
        };
        let mask_dicts: HashSet<u32> = self
            .leading
            .iter()
            .copied()
            .filter(is_mask_of_one)
            .collect();
        let numbers = originals.iter().filter(|place| place.is_object());
        let numbers = numbers
            .map(|place| place.object)
            .chain(mask_dicts.iter().copied());
        let references =
            numbers.map(|num| PdfObject::Reference(reader.modifier().reference_to(num)));
        let direct = originals.iter().filter(|place| !place.is_object());
        let direct = direct.filter_map(|place| Some(reader.at(place)?.value.clone()));
        let erased = references.chain(direct).collect();
        let holders = self.leading_resources.iter().map(|place| place.object);
        let named_in: HashSet<u32> = self.leading.iter().copied().chain(holders).collect();
        let mut category_dicts = HashSet::new();
        for object in named_in
            .iter()
            .filter_map(|&num| reader.objects().numbered(num))
        {
            each_category_dict(object, &mut category_dicts);
        }
        Ok(OriginalRemoval {
            mask_dicts,
            category_dicts,
            named_in,
            erased,
            kept,
            gone,
        })
    }
}

fn named_by(found: &Found<'_>) -> Vec<u32> {
    if let Some(number) = found.object_number() {
        return vec![number];
    }
    let mut names = Vec::new();
    collect_references(found.value, &mut names);
    names
}

fn unreadable_stream(index: Option<usize>, page: &IndirectRef, stream: &Unread) -> JustPdfError {
    let detail = format!("the stream of object {} {}", stream.object, stream.problem);
    unreadable(index, page, &detail)
}

fn unreadable(index: Option<usize>, page: &IndirectRef, problem: &str) -> JustPdfError {
    let index = index.map_or(String::new(), |index| format!("page {index}, "));
    JustPdfError::AnnotationError {
        detail: format!(
            "whether {index}object {page}, uses what the redaction erases cannot be told: {problem}"
        ),
    }
}
