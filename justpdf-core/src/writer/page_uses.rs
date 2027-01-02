use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::content::inline_image::is_stencil;
use crate::content::interpret::{MAX_REPEATED_FORM_COST, RepeatBudget, Show, repeat_cost};
use crate::content::path::{PathEnd, is_construction};
use crate::content::{ContentOp, Operand, parse_content_stream};
use crate::error::Result;
use crate::font::resolve_font_entries;
use crate::font::type3::parse_type3_font;
use crate::object::{IndirectRef, PdfDict, PdfObject};
use crate::page::TreeStep;
use crate::page::contents::read_page_content;

use super::compress::{decode_following_references, load_object};
use super::modify::{DocumentModifier, collect_references};
use super::page_tree::{MovedResources, Objects};

const MAX_REFERENCE_CHAIN: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Place {
    pub(crate) object: u32,
    pub(crate) path: Vec<Vec<u8>>,
}

impl Place {
    pub(crate) fn object(object: u32) -> Self {
        Self {
            object,
            path: Vec::new(),
        }
    }

    pub(crate) fn is_object(&self) -> bool {
        self.path.is_empty()
    }

    pub(crate) fn value_in<'a>(&self, object: &'a PdfObject) -> Option<&'a PdfObject> {
        let mut keys = self.path.iter();
        keys.try_fold(object, |value, key| dict_of(value)?.get(key))
    }

    pub(super) fn remove_from(&self, object: &mut PdfObject) {
        let Some((last, above)) = self.path.split_last() else {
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

    pub(crate) fn entry(&self, key: &[u8]) -> Self {
        let mut path = self.path.clone();
        path.push(key.to_vec());
        Self {
            object: self.object,
            path,
        }
    }

    pub(crate) fn after_the_move_of(self, resources: &MovedResources) -> Self {
        let inside = self.path.strip_prefix(&[b"Resources".to_vec()]);
        match (resources.get(&self.object), inside) {
            (Some(&object), Some(path)) => Self {
                object,
                path: path.to_vec(),
            },
            _ => self,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Found<'w> {
    pub(crate) place: Option<Place>,
    pub(crate) value: &'w PdfObject,
}

impl<'w> Found<'w> {
    pub(crate) fn dict(&self) -> Option<&'w PdfDict> {
        dict_of(self.value)
    }

    pub(crate) fn object_number(&self) -> Option<u32> {
        let place = self.place.as_ref()?;
        place.is_object().then_some(place.object)
    }
}

pub(crate) fn dict_of(value: &PdfObject) -> Option<&PdfDict> {
    match value {
        PdfObject::Dict(dict) | PdfObject::Stream { dict, .. } => Some(dict),
        _ => None,
    }
}

pub(crate) struct ListedPage {
    pub(crate) page_ref: IndirectRef,
    pub(crate) resources: Option<Place>,
}

pub(crate) fn listed_pages(objects: Objects<'_>, root: &IndirectRef) -> Result<Vec<ListedPage>> {
    let mut pages = Vec::new();
    let mut above: Vec<Option<Place>> = Vec::new();
    objects.walk_pages(root, |node_ref, _, step| {
        let own_or_inherited = |dict: &PdfDict| {
            if dict.contains_key(b"Resources") {
                Some(Place::object(node_ref.obj_num).entry(b"Resources"))
            } else {
                above.last().cloned().flatten()
            }
        };
        match step {
            TreeStep::Enter(dict) => {
                let resources = own_or_inherited(dict);
                above.push(resources);
            }
            TreeStep::Leave => drop(above.pop()),
            TreeStep::Page(dict) => pages.push(ListedPage {
                page_ref: node_ref.clone(),
                resources: own_or_inherited(dict),
            }),
            TreeStep::NotADict => {}
        }
        Ok(())
    })?;
    Ok(pages)
}

#[derive(Debug, Clone)]
pub(crate) struct Unread {
    pub(crate) object: u32,
    pub(crate) uses_what_the_caller_set: bool,
    pub(crate) problem: &'static str,
}

#[derive(Debug, Default)]
pub(crate) struct Uses {
    pub(crate) originals: HashSet<Place>,
    pub(crate) unread: Vec<Unread>,
}

struct LearnedPage {
    resources: Option<Place>,
    uses: Rc<Uses>,
    read: HashSet<u32>,
}

#[derive(Default)]
pub(crate) struct PageUses {
    pages: HashMap<u32, LearnedPage>,
    #[cfg(test)]
    pub(crate) pages_read: usize,
}

impl PageUses {
    pub(crate) fn forget(&mut self, object: u32) {
        self.pages.retain(|_, page| !page.read.contains(&object));
    }

    pub(crate) fn forget_all(&mut self) {
        self.pages.clear();
    }

    pub(crate) fn of(&mut self, reader: &Reader<'_>, page: &ListedPage) -> Result<Rc<Uses>> {
        let number = page.page_ref.obj_num;
        if let Some(learned) = self.pages.get(&number)
            && learned.resources == page.resources
        {
            return Ok(Rc::clone(&learned.uses));
        }
        #[cfg(test)]
        {
            self.pages_read += 1;
        }
        let mut reader = Reader::new(reader.modifier, reader.objects);
        let uses = Rc::new(reader.page_uses(page)?);
        let learned = LearnedPage {
            resources: page.resources.clone(),
            uses: Rc::clone(&uses),
            read: reader.read.into_inner(),
        };
        self.pages.insert(number, learned);
        Ok(uses)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Scopes(Option<usize>);

#[derive(Default)]
struct ScopeChains {
    links: Vec<(Scopes, usize)>,
    numbers: HashMap<(Scopes, usize), usize>,
}

impl ScopeChains {
    fn innermost_first(&self, scopes: Scopes) -> impl Iterator<Item = usize> {
        let mut rest = scopes;
        std::iter::from_fn(move || {
            let (outer, scope) = self.links[rest.0?];
            rest = outer;
            Some(scope)
        })
    }

    fn inside(&mut self, scopes: Scopes, scope: usize) -> Scopes {
        if !self.innermost_first(scopes).any(|outer| outer == scope) {
            return self.link(scopes, scope);
        }
        let others = self.innermost_first(scopes).filter(|&outer| outer != scope);
        let others: Vec<usize> = others.collect();
        let outermost_first = others.into_iter().rev().chain([scope]);
        outermost_first.fold(Scopes(None), |scopes, scope| self.link(scopes, scope))
    }

    fn link(&mut self, outer: Scopes, scope: usize) -> Scopes {
        let next = self.links.len();
        let number = *self.numbers.entry((outer, scope)).or_insert(next);
        if number == next {
            self.links.push((outer, scope));
        }
        Scopes(Some(number))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SoftMask {
    group: usize,
    scopes: Scopes,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
struct Selection {
    fill: Option<usize>,
    stroke: Option<usize>,
    mask: Option<SoftMask>,
    masks_of_groups: Vec<SoftMask>,
    font: Option<usize>,
    render_mode: i64,
}

impl Selection {
    fn paints(&self) -> bool {
        self.fill.is_some() || self.stroke.is_some() || self.masks().next().is_some()
    }

    fn masks(&self) -> impl Iterator<Item = &SoftMask> {
        self.mask.iter().chain(&self.masks_of_groups)
    }

    fn inside_a_group(mut self) -> Self {
        if let Some(mask) = self.mask.take()
            && !self.masks_of_groups.contains(&mask)
        {
            self.masks_of_groups.push(mask);
        }
        self
    }

    fn without_masks(&self) -> Self {
        Self {
            mask: None,
            masks_of_groups: Vec::new(),
            ..self.clone()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct NestedStream {
    stream: usize,
    scopes: Scopes,
    selection: Selection,
}

struct Type3 {
    glyphs: Vec<Option<usize>>,
    resources: Option<usize>,
}

struct Walk {
    uses: Uses,
    pending: Vec<NestedStream>,
    seen: HashSet<NestedStream>,
}

impl Walk {
    fn run_later(&mut self, stream: usize, scopes: Scopes, selection: Selection) {
        let nested = NestedStream {
            stream,
            scopes,
            selection,
        };
        if self.seen.insert(nested.clone()) {
            self.pending.push(nested);
        }
    }
}

pub(crate) struct Reader<'w> {
    modifier: &'w DocumentModifier,
    objects: Objects<'w>,
    read: RefCell<HashSet<u32>>,
    found: Vec<Found<'w>>,
    numbers: HashMap<Place, usize>,
    chains: ScopeChains,
    parsed: HashMap<usize, Option<Rc<[ContentOp]>>>,
    fonts: HashMap<usize, Option<Rc<Type3>>>,
}

impl<'w> Reader<'w> {
    pub(crate) fn new(modifier: &'w DocumentModifier, objects: Objects<'w>) -> Self {
        Self {
            modifier,
            objects,
            read: RefCell::default(),
            found: Vec::new(),
            numbers: HashMap::new(),
            chains: ScopeChains::default(),
            parsed: HashMap::new(),
            fonts: HashMap::new(),
        }
    }

    pub(crate) fn at(&self, place: &Place) -> Option<Found<'w>> {
        let object = self.follow(None, self.objects.numbered(place.object)?);
        self.read.borrow_mut().insert(place.object);
        let object = Found {
            place: Some(Place::object(place.object)),
            ..object
        };
        let mut keys = place.path.iter();
        keys.try_fold(object, |found, key| self.entry(&found, key))
    }

    pub(crate) fn follow(&self, place: Option<Place>, value: &'w PdfObject) -> Found<'w> {
        let mut found = Found { place, value };
        for _ in 0..MAX_REFERENCE_CHAIN {
            let PdfObject::Reference(r) = found.value else {
                return found;
            };
            self.read.borrow_mut().insert(r.obj_num);
            let named = self.objects.named(r);
            found = Found {
                place: named.map(|_| Place::object(r.obj_num)),
                value: named.unwrap_or(&PdfObject::Null),
            };
        }
        Found {
            value: &PdfObject::Null,
            ..found
        }
    }

    pub(crate) fn entry(&self, holder: &Found<'w>, key: &[u8]) -> Option<Found<'w>> {
        let value = holder.dict()?.get(key)?;
        let place = holder.place.as_ref().map(|place| place.entry(key));
        Some(self.follow(place, value))
    }

    pub(crate) fn objects(&self) -> Objects<'w> {
        self.objects
    }

    pub(crate) fn modifier(&self) -> &'w DocumentModifier {
        self.modifier
    }

    pub(crate) fn entries(
        &self,
        resources: &Found<'w>,
        category: &[u8],
    ) -> Vec<(&'w [u8], Found<'w>)> {
        let Some(entries) = self.entry(resources, category) else {
            return Vec::new();
        };
        let names = entries.dict().into_iter().flat_map(PdfDict::keys);
        names
            .filter_map(|name| Some((name.as_slice(), self.entry(&entries, name)?)))
            .collect()
    }

    pub(crate) fn appearance_numbers(&self, page: &IndirectRef) -> Vec<u32> {
        let mut numbers = Vec::new();
        for annotation in self.annotations(page) {
            let annotation = self.follow(None, annotation);
            let appearances = annotation.dict().and_then(|dict| dict.get(b"AP"));
            if let Some(appearances) = appearances {
                collect_references(appearances, &mut numbers);
            }
        }
        numbers
    }

    fn annotations(&self, page: &IndirectRef) -> &'w [PdfObject] {
        let page = self.objects.named(page).and_then(dict_of);
        let annotations = page.and_then(|page| page.get(b"Annots"));
        let annotations = annotations.map(|entry| self.follow(None, entry));
        let annotations = annotations.and_then(|found| found.value.as_array());
        annotations.unwrap_or_default()
    }

    pub(crate) fn mask_group(&self, state: &Found<'w>) -> Option<Found<'w>> {
        let group = self.entry(&self.entry(state, b"SMask")?, b"G")?;
        group.value.is_stream().then_some(group)
    }

    pub(crate) fn page_scopes(
        &mut self,
        resources: Option<Found<'w>>,
        new_entries: Option<&'w PdfObject>,
    ) -> Scopes {
        let new_entries = new_entries.map(|value| Found { place: None, value });
        let scopes = resources.into_iter().chain(new_entries);
        scopes.fold(Scopes(None), |scopes, scope| self.inside(scopes, scope))
    }

    pub(crate) fn lookup(&self, scopes: Scopes, category: &[u8], name: &[u8]) -> Option<Found<'w>> {
        let mut scopes = self.chains.innermost_first(scopes);
        scopes.find_map(|scope| {
            let entries = self.entry(&self.found[scope], category)?;
            self.entry(&entries, name)
        })
    }

    fn page_uses(&mut self, page: &ListedPage) -> Result<Uses> {
        let Some(dict) = self.objects.named(&page.page_ref).and_then(dict_of) else {
            return Ok(Uses::default());
        };
        self.read.borrow_mut().insert(page.page_ref.obj_num);
        let content = self.page_content(dict)?;
        let resources = page.resources.as_ref().and_then(|place| self.at(place));
        let scopes = self.page_scopes(resources, None);
        let annotations = self.annotations(&page.page_ref);
        Ok(self.uses(&content, annotations, scopes))
    }

    fn page_content(&self, page: &PdfDict) -> Result<Vec<ContentOp>> {
        let load = |r: &IndirectRef| {
            self.read.borrow_mut().insert(r.obj_num);
            match self.objects.named(r) {
                Some(object) => Ok(Cow::Borrowed(object)),
                None => load_object(r, self.modifier),
            }
        };
        let content = read_page_content(page.get(b"Contents"), load, |dict, data| {
            self.decode(dict, data)
        })?;
        parse_content_stream(&content.bytes)
    }

    fn decode(&self, dict: &PdfDict, data: &[u8]) -> Result<Vec<u8>> {
        let mut named = Vec::new();
        for key in [&b"Filter"[..], b"DecodeParms"] {
            dict.get(key)
                .into_iter()
                .for_each(|entry| collect_references(entry, &mut named));
        }
        self.read.borrow_mut().extend(named);
        decode_following_references(dict, data, self.modifier)
    }

    pub(crate) fn uses(
        &mut self,
        content: &[ContentOp],
        annotations: &'w [PdfObject],
        scopes: Scopes,
    ) -> Uses {
        let mut walk = Walk {
            uses: Uses::default(),
            pending: Vec::new(),
            seen: HashSet::new(),
        };
        self.run(content, scopes, Selection::default(), &mut walk);
        for annotation in annotations {
            self.run_appearances(annotation, scopes, &mut walk);
        }
        let mut repeats = RepeatBudget::new(MAX_REPEATED_FORM_COST);
        while let Some(nested) = walk.pending.pop() {
            let stream = self.found[nested.stream].clone();
            let object = stream.object_number().unwrap_or_default();
            let resources = self.entry(&stream, b"Resources");
            let ops = self.parsed(nested.stream);
            let is_decoded = ops.is_some();
            let ops = ops.filter(|ops| {
                let stream = self.modifier.reference_to(object);
                repeats.admits(&stream, repeat_cost(ops))
            });
            let Some(ops) = ops else {
                let problem = if is_decoded {
                    "is run too often to follow"
                } else {
                    "cannot be decoded"
                };
                let is_on_its_own = resources.is_some() && !nested.selection.paints();
                walk.uses.unread.push(Unread {
                    object,
                    uses_what_the_caller_set: is_decoded || !is_on_its_own,
                    problem,
                });
                continue;
            };
            let scopes = match resources {
                Some(resources) => self.inside(nested.scopes, resources),
                None => nested.scopes,
            };
            self.run(&ops, scopes, nested.selection, &mut walk);
        }
        walk.uses
    }

    fn inside(&mut self, scopes: Scopes, scope: Found<'w>) -> Scopes {
        let scope = self.number_of(scope);
        self.chains.inside(scopes, scope)
    }

    fn number_of(&mut self, found: Found<'w>) -> usize {
        let next = self.found.len();
        let number = match &found.place {
            Some(place) => *self.numbers.entry(place.clone()).or_insert(next),
            None => next,
        };
        if number == next {
            self.found.push(found);
        }
        number
    }

    fn parsed(&mut self, stream: usize) -> Option<Rc<[ContentOp]>> {
        if let Some(ops) = self.parsed.get(&stream) {
            return ops.clone();
        }
        let (dict, data) = self.found[stream].value.as_stream()?;
        let decoded = self.decode(dict, data);
        let ops = decoded.and_then(|bytes| parse_content_stream(&bytes));
        let ops = ops.ok().map(Rc::from);
        self.parsed.insert(stream, ops.clone());
        ops
    }

    fn run_appearances(&mut self, annotation: &'w PdfObject, scopes: Scopes, walk: &mut Walk) {
        let annotation = self.follow(None, annotation);
        let appearances = self.entry(&annotation, b"AP");
        let appearances = appearances.iter().flat_map(|found| self.values(found));
        let streams: Vec<Found<'w>> = appearances
            .flat_map(|appearance| match appearance.value {
                PdfObject::Dict(_) => self.values(&appearance),
                _ => vec![appearance],
            })
            .filter(|appearance| appearance.value.is_stream())
            .collect();
        for stream in streams {
            self.run_stream(stream, scopes, Selection::default(), walk);
        }
    }

    fn values(&self, holder: &Found<'w>) -> Vec<Found<'w>> {
        let entries = holder.dict().into_iter().flat_map(PdfDict::iter);
        entries.map(|(_, value)| self.follow(None, value)).collect()
    }

    fn run_stream(
        &mut self,
        stream: Found<'w>,
        scopes: Scopes,
        selection: Selection,
        walk: &mut Walk,
    ) {
        walk.uses.originals.extend(stream.place.clone());
        if stream.value.is_stream() {
            walk.run_later(self.number_of(stream), scopes, selection);
        }
    }

    fn run(
        &mut self,
        ops: &[ContentOp],
        scopes: Scopes,
        mut selection: Selection,
        walk: &mut Walk,
    ) {
        let mut saved = Vec::new();
        let mut has_path = false;
        let mut is_shape_only = false;
        for op in ops {
            let name = op.operands.first().and_then(Operand::as_name);
            match op.operator.as_slice() {
                b"q" => saved.push(selection.clone()),
                b"Q" => selection = saved.pop().unwrap_or(selection),
                b"d1" => is_shape_only = true,
                b"cs" | b"g" | b"rg" | b"k" if !is_shape_only => selection.fill = None,
                b"CS" | b"G" | b"RG" | b"K" if !is_shape_only => selection.stroke = None,
                b"sc" | b"scn" if !is_shape_only => {
                    selection.fill = self.selected_pattern(op, scopes);
                }
                b"SC" | b"SCN" if !is_shape_only => {
                    selection.stroke = self.selected_pattern(op, scopes);
                }
                b"gs" => {
                    let state = name.and_then(|name| self.lookup(scopes, b"ExtGState", name));
                    if let Some(state) = state {
                        self.apply_ext_gstate(&state, scopes, &mut selection);
                    }
                }
                b"Tf" => {
                    let font = name.and_then(|name| self.lookup(scopes, b"Font", name));
                    selection.font = font.map(|font| self.number_of(font));
                }
                b"Tr" => {
                    let mode = op.operands.first().and_then(Operand::as_i64);
                    selection.render_mode = mode.unwrap_or(selection.render_mode);
                }
                b"Tj" | b"TJ" | b"'" | b"\"" => self.show(op, scopes, &selection, walk),
                b"sh" => {
                    let shading = name.and_then(|name| self.lookup(scopes, b"Shading", name));
                    let shading = shading.and_then(|shading| shading.place);
                    walk.uses.originals.extend(shading);
                    self.paint(scopes, &selection, false, false, walk);
                }
                b"Do" => {
                    let xobject = name.and_then(|name| self.lookup(scopes, b"XObject", name));
                    if let Some(xobject) = xobject {
                        self.draw(xobject, scopes, &selection, walk);
                    }
                }
                b"BI" => {
                    let is_stencil = op.operands.iter().any(is_inline_stencil);
                    self.paint(scopes, &selection, is_stencil, false, walk);
                }
                b"BDC" | b"DP" => {
                    let list = op.operands.get(1).and_then(Operand::as_name);
                    let list = list.and_then(|name| self.lookup(scopes, b"Properties", name));
                    let list = list.and_then(|list| list.place);
                    walk.uses.originals.extend(list);
                }
                operator => {
                    if is_construction(operator) {
                        has_path = true;
                    } else if let Some(end) = PathEnd::of(operator)
                        && std::mem::take(&mut has_path)
                        && (end.is_filled || end.is_stroked)
                    {
                        self.paint(scopes, &selection, end.is_filled, end.is_stroked, walk);
                    }
                }
            }
        }
    }

    fn selected_pattern(&mut self, op: &ContentOp, scopes: Scopes) -> Option<usize> {
        let pattern = self.pattern_selected_by(op, scopes)?;
        Some(self.number_of(pattern))
    }

    pub(crate) fn pattern_selected_by(&self, op: &ContentOp, scopes: Scopes) -> Option<Found<'w>> {
        let name = op.operands.last().and_then(Operand::as_name)?;
        self.lookup(scopes, b"Pattern", name)
    }

    fn apply_ext_gstate(&mut self, state: &Found<'w>, scopes: Scopes, selection: &mut Selection) {
        let mask = self.entry(state, b"SMask");
        if mask.is_some_and(|mask| !mask.value.is_null()) {
            let group = self.mask_group(state).map(|group| self.number_of(group));
            selection.mask = group.map(|group| SoftMask { group, scopes });
        }
        let font = self.entry(state, b"Font");
        let font = font.and_then(|font| font.value.as_array()?.first());
        if let Some(font) = font {
            let font = self.follow(None, font);
            selection.font = Some(self.number_of(font));
        }
    }

    fn show(&mut self, op: &ContentOp, scopes: Scopes, selection: &Selection, walk: &mut Walk) {
        let items = Show::of(op).items.iter();
        let mut codes: Vec<u8> = items
            .filter_map(Operand::as_str)
            .flatten()
            .copied()
            .collect();
        if codes.is_empty() {
            return;
        }
        let Some(font) = selection.font.and_then(|font| self.type3(font)) else {
            let (is_filled, is_stroked) = match selection.render_mode {
                0 | 4 => (true, false),
                1 | 5 => (false, true),
                2 | 6 => (true, true),
                _ => return,
            };
            return self.paint(scopes, selection, is_filled, is_stroked, walk);
        };
        codes.sort_unstable();
        codes.dedup();
        let scopes = match font.resources {
            Some(resources) => self.chains.inside(scopes, resources),
            None => scopes,
        };
        for glyph in codes.iter().filter_map(|&code| font.glyphs[code as usize]) {
            walk.run_later(glyph, scopes, selection.clone());
        }
    }

    fn type3(&mut self, font: usize) -> Option<Rc<Type3>> {
        if let Some(font) = self.fonts.get(&font) {
            return font.clone();
        }
        let read = self.read_type3(&self.found[font].clone()).map(Rc::new);
        self.fonts.insert(font, read.clone());
        read
    }

    fn read_type3(&mut self, font: &Found<'w>) -> Option<Type3> {
        let subtype = self.entry(font, b"Subtype")?;
        if subtype.value.as_name() != Some(b"Type3") {
            return None;
        }
        let entries = resolve_font_entries(font.dict()?, |r| {
            self.read.borrow_mut().insert(r.obj_num);
            self.objects.named(r).cloned()
        });
        let type3 = parse_type3_font(&entries)?;
        let glyphs = (0..=u8::MAX).map(|code| {
            let procedure = type3.resolve_char_proc(code)?;
            let value = self.objects.named(procedure)?;
            let place = Some(Place::object(procedure.obj_num));
            self.read.borrow_mut().insert(procedure.obj_num);
            value.is_stream().then_some(Found { place, value })
        });
        let glyphs: Vec<Option<Found<'w>>> = glyphs.collect();
        let glyphs = glyphs.into_iter().map(|glyph| Some(self.number_of(glyph?)));
        let glyphs = glyphs.collect();
        let resources = self.entry(font, b"Resources");
        Some(Type3 {
            glyphs,
            resources: resources.map(|resources| self.number_of(resources)),
        })
    }

    fn draw(&mut self, xobject: Found<'w>, scopes: Scopes, selection: &Selection, walk: &mut Walk) {
        let has = |key: &[u8], value: &PdfObject| {
            let entry = self.entry(&xobject, key);
            entry.is_some_and(|entry| entry.value == value)
        };
        if has(b"Subtype", &PdfObject::Name(b"Form".to_vec())) {
            let group = self.entry(&xobject, b"Group");
            let group = group.and_then(|group| self.entry(&group, b"S"));
            let is_group = group.is_some_and(|s| s.value.as_name() == Some(b"Transparency"));
            let selection = selection.clone();
            let selection = if is_group {
                selection.inside_a_group()
            } else {
                selection
            };
            return self.run_stream(xobject, scopes, selection, walk);
        }
        let is_stencil = has(b"ImageMask", &PdfObject::Bool(true));
        let others = [&b"SMask"[..], b"Mask"].map(|key| self.entry(&xobject, key));
        let others = others.into_iter().flatten();
        let others = others.filter(|other| other.value.is_stream());
        walk.uses
            .originals
            .extend(others.filter_map(|other| other.place));
        let alternates = self.entry(&xobject, b"Alternates");
        let alternates = alternates.and_then(|found| found.value.as_array());
        for alternate in alternates.unwrap_or_default() {
            let image = self.entry(&self.follow(None, alternate), b"Image");
            walk.uses
                .originals
                .extend(image.and_then(|image| image.place));
        }
        walk.uses.originals.extend(xobject.place);
        self.paint(scopes, selection, is_stencil, false, walk);
    }

    fn paint(
        &mut self,
        scopes: Scopes,
        selection: &Selection,
        is_filled: bool,
        is_stroked: bool,
        walk: &mut Walk,
    ) {
        let unmasked = selection.without_masks();
        for mask in selection.masks() {
            let group = self.found[mask.group].clone();
            self.run_stream(group, mask.scopes, unmasked.clone(), walk);
        }
        let fill = selection.fill.filter(|_| is_filled);
        let stroke = selection.stroke.filter(|_| is_stroked);
        for pattern in fill.into_iter().chain(stroke) {
            let pattern = self.found[pattern].clone();
            if let Some(shading) = self.entry(&pattern, b"Shading") {
                walk.uses.originals.extend(pattern.place.clone());
                walk.uses.originals.extend(shading.place);
                let state = self.entry(&pattern, b"ExtGState");
                if let Some(group) = state.and_then(|state| self.mask_group(&state)) {
                    self.run_stream(group, scopes, unmasked.clone(), walk);
                }
            } else {
                self.run_stream(pattern, scopes, unmasked.clone(), walk);
            }
        }
    }
}

fn is_inline_stencil(operand: &Operand) -> bool {
    matches!(operand, Operand::InlineImage { dict, .. } if is_stencil(dict))
}
