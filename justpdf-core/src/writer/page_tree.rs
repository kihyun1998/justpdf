use std::collections::{BTreeMap, HashMap, HashSet};

use crate::error::{JustPdfError, Result};
use crate::object::{IndirectRef, PdfDict, PdfObject};
use crate::page::{Rect, TreeStep, walk_page_tree};
use crate::writer::{PageBuilder, PdfWriter};

pub(crate) struct PageTree {
    nodes: Vec<Node>,
    pages: Vec<Page>,
    positions: HashMap<u32, usize>,
}

struct Node {
    node_ref: IndirectRef,
    listed: Option<(usize, usize)>,
    page_count: usize,
    inherited: Inherited,
}

#[derive(Clone, Default)]
struct Inherited {
    values: BTreeMap<&'static [u8], PdfObject>,
    resources: Option<u32>,
}

impl Inherited {
    fn with(&self, num: u32, dict: &PdfDict, objects: Objects<'_>) -> Self {
        let mut own = self.clone();
        for key in [&b"MediaBox"[..], b"CropBox"] {
            if let Some(corners) = dict.get(key).and_then(|value| objects.rect(value)) {
                own.values.insert(key, corners);
            }
        }
        let rotate = dict
            .get(b"Rotate")
            .and_then(|value| objects.resolved(value));
        if let Some(rotate) = rotate.and_then(PdfObject::as_i64) {
            own.values.insert(b"Rotate", PdfObject::Integer(rotate));
        }
        if dict.contains_key(b"Resources") {
            own.resources = Some(num);
        }
        own
    }
}

struct Page {
    page_ref: IndirectRef,
    listed: (usize, usize),
}

#[derive(Clone, Copy)]
struct Objects<'w> {
    writer: &'w PdfWriter,
    positions: &'w HashMap<u32, usize>,
}

impl<'w> Objects<'w> {
    fn named(self, r: &IndirectRef) -> Option<&'w PdfObject> {
        let &at = self.positions.get(&r.obj_num)?;
        (self.writer.generation(r.obj_num) == r.gen_num).then(|| &self.writer.objects[at].1)
    }

    fn resolved<'v>(self, value: &'v PdfObject) -> Option<&'v PdfObject>
    where
        'w: 'v,
    {
        match value {
            PdfObject::Reference(r) => self.named(r),
            direct => Some(direct),
        }
    }

    fn rect(self, value: &PdfObject) -> Option<PdfObject> {
        let corners = self.resolved(value)?.as_array()?.iter().take(4);
        let corners = corners.map(|corner| self.resolved(corner).cloned());
        let corners: Vec<PdfObject> = corners.collect::<Option<_>>()?;
        Rect::from_pdf_array(&corners).map(|_| PdfObject::Array(corners))
    }
}

fn invalid(detail: impl Into<String>) -> JustPdfError {
    JustPdfError::InvalidObject {
        offset: 0,
        detail: detail.into(),
    }
}

impl PageTree {
    pub(crate) fn read(writer: &PdfWriter, root: &IndirectRef) -> Result<Self> {
        let mut positions = HashMap::with_capacity(writer.objects.len());
        for (at, (num, _)) in writer.objects.iter().enumerate() {
            positions.entry(*num).or_insert(at);
        }
        let objects = Objects {
            writer,
            positions: &positions,
        };
        let mut tree = Self {
            nodes: Vec::new(),
            pages: Vec::new(),
            positions: HashMap::new(),
        };
        let mut open: Vec<usize> = Vec::new();
        walk_page_tree(
            root,
            |r| Ok(objects.named(r).cloned().unwrap_or(PdfObject::Null)),
            |node_ref, slot, step| {
                let listed = open.last().map(|&node| (node, slot));
                match step {
                    TreeStep::Enter(dict) => {
                        if dict.get_ref(b"Kids").is_some() {
                            return Err(invalid(format!(
                                "the /Kids of {node_ref} is a reference, which page edits do not follow"
                            )));
                        }
                        let above = open.last().map(|&node| &tree.nodes[node].inherited);
                        let above = above.cloned().unwrap_or_default();
                        let inherited = above.with(node_ref.obj_num, dict, objects);
                        open.push(tree.nodes.len());
                        tree.nodes.push(Node {
                            node_ref: node_ref.clone(),
                            listed,
                            page_count: 0,
                            inherited,
                        });
                    }
                    TreeStep::Leave => drop(open.pop()),
                    TreeStep::Page(_) | TreeStep::NotADict => {
                        let Some(listed) = listed else { return Ok(()) };
                        for &node in &open {
                            tree.nodes[node].page_count += 1;
                        }
                        tree.pages.push(Page {
                            page_ref: node_ref.clone(),
                            listed,
                        });
                    }
                }
                Ok(())
            },
        )?;
        if tree.nodes.is_empty() {
            return Err(invalid("the root of the page tree is not a /Pages node"));
        }
        tree.positions = positions;
        Ok(tree)
    }

    fn page(&self, index: usize) -> Result<&Page> {
        let count = self.pages.len();
        self.pages
            .get(index)
            .ok_or(JustPdfError::PageOutOfRange { index, count })
    }

    pub(crate) fn delete(mut self, writer: &mut PdfWriter, index: usize) -> Result<()> {
        let (node, slot) = self.page(index)?.listed;
        self.separate(writer, node);
        self.edit_kids(writer, node, -1, |kids| {
            kids.remove(slot);
        });
        Ok(())
    }

    pub(crate) fn insert(
        mut self,
        writer: &mut PdfWriter,
        index: usize,
        page: PageBuilder,
    ) -> Result<()> {
        let count = self.pages.len();
        let (node, slot) = match self.pages.last() {
            Some(last) if index == count => (last.listed.0, last.listed.1 + 1),
            None if index == count => (0, 0),
            _ => self.page(index)?.listed,
        };
        self.separate(writer, node);
        let Node {
            node_ref,
            inherited,
            ..
        } = &self.nodes[node];
        let page_ref = page.build(writer, node_ref);
        let turned = inherited.values.contains_key(&b"Rotate"[..]);
        let cropped = inherited.values.contains_key(&b"CropBox"[..]);
        self.track_last(writer);
        let mut dict = self.dict(writer, &page_ref);
        if turned {
            dict.insert(b"Rotate".to_vec(), PdfObject::Integer(0));
        }
        if cropped && let Some(media_box) = dict.get(b"MediaBox").cloned() {
            dict.insert(b"CropBox".to_vec(), media_box);
        }
        self.replace(writer, &page_ref, dict);
        self.edit_kids(writer, node, 1, |kids| {
            kids.insert(slot, PdfObject::Reference(page_ref));
        });
        Ok(())
    }

    pub(crate) fn reorder(self, writer: &mut PdfWriter, order: &[usize]) -> Result<()> {
        let mut named = vec![false; self.pages.len()];
        for &index in order {
            self.page(index)?;
            if std::mem::replace(&mut named[index], true) {
                let detail = format!("the page order has page index {index} twice");
                return Err(invalid(detail));
            }
        }
        if let Some(index) = named.iter().position(|named| !named) {
            let detail = format!("the page order does not have page index {index}");
            return Err(invalid(detail));
        }
        self.flatten(writer, order);
        Ok(())
    }

    pub(crate) fn select(self, writer: &mut PdfWriter, indices: &[usize]) -> Result<HashSet<u32>> {
        if indices.is_empty() {
            return Err(invalid("no page is selected"));
        }
        let mut kept = HashSet::new();
        for &index in indices {
            kept.insert(self.page(index)?.page_ref.obj_num);
        }
        let left_out = self
            .pages
            .iter()
            .filter(|page| self.page_dict(writer, page).is_some())
            .map(|page| page.page_ref.obj_num)
            .filter(|num| !kept.contains(num))
            .collect();
        self.flatten(writer, indices);
        Ok(left_out)
    }

    fn page_dict<'w>(&'w self, writer: &'w PdfWriter, page: &Page) -> Option<&'w PdfDict> {
        self.objects(writer).named(&page.page_ref)?.as_dict()
    }

    fn flatten(&self, writer: &mut PdfWriter, indices: &[usize]) {
        let root_ref = &self.nodes[0].node_ref;
        let mut shared_resources: HashMap<u32, PdfObject> = HashMap::new();
        let mut listed = HashSet::new();
        let mut rewritten = Vec::new();
        let mut kids = Vec::with_capacity(indices.len());
        let mut all_read = true;
        for &index in indices {
            let page = &self.pages[index];
            let Some(dict) = self.page_dict(writer, page) else {
                all_read = false;
                kids.push(PdfObject::Reference(page.page_ref.clone()));
                continue;
            };
            let mut dict = dict.clone();
            let page_num = page.page_ref.obj_num;
            let above = &self.nodes[page.listed.0].inherited;
            let attributes = above.with(page_num, &dict, self.objects(writer));
            for (key, value) in attributes.values {
                dict.insert(key.to_vec(), value);
            }
            if let Some(num) = attributes.resources
                && num != page_num
            {
                let resources = shared_resources
                    .entry(num)
                    .or_insert_with(|| self.share_resources(writer, num));
                dict.insert(b"Resources".to_vec(), resources.clone());
            }
            dict.insert(b"Parent".to_vec(), PdfObject::Reference(root_ref.clone()));
            let page_ref = if listed.insert(page_num) {
                rewritten.push((page.page_ref.clone(), dict));
                page.page_ref.clone()
            } else {
                writer.add_object(PdfObject::Dict(dict))
            };
            kids.push(PdfObject::Reference(page_ref));
        }
        for (page_ref, dict) in rewritten {
            self.replace(writer, &page_ref, dict);
        }

        let mut root = self.dict(writer, root_ref);
        root.insert(b"Count".to_vec(), PdfObject::Integer(kids.len() as i64));
        root.insert(b"Kids".to_vec(), PdfObject::Array(kids));
        if all_read {
            for key in [&b"MediaBox"[..], b"CropBox", b"Rotate", b"Resources"] {
                root.remove(key);
            }
        }
        self.replace(writer, root_ref, root);
    }

    fn share_resources(&self, writer: &mut PdfWriter, num: u32) -> PdfObject {
        let node_ref = writer.reference_to(num);
        match self.dict(writer, &node_ref).remove(b"Resources") {
            Some(PdfObject::Reference(r)) => PdfObject::Reference(r),
            direct => PdfObject::Reference(writer.add_object(direct.unwrap_or(PdfObject::Null))),
        }
    }

    fn track_last(&mut self, writer: &PdfWriter) {
        if let Some((num, _)) = writer.objects.last() {
            self.positions.insert(*num, writer.objects.len() - 1);
        }
    }

    fn separate(&mut self, writer: &mut PdfWriter, node: usize) {
        if let Some((parent, slot)) = self.nodes[node].listed {
            self.separate(writer, parent);
            let shared = self.nodes[node].node_ref.clone();
            if self.nodes.iter().filter(|n| n.node_ref == shared).count() < 2 {
                return;
            }
            let parent_ref = self.nodes[parent].node_ref.clone();
            let mut copy = self.dict(writer, &shared);
            copy.insert(b"Parent".to_vec(), PdfObject::Reference(parent_ref.clone()));
            let copy_ref = writer.add_object(PdfObject::Dict(copy));
            self.track_last(writer);

            let mut dict = self.dict(writer, &parent_ref);
            let mut kids = kids_of(&mut dict);
            kids[slot] = PdfObject::Reference(copy_ref.clone());
            dict.insert(b"Kids".to_vec(), PdfObject::Array(kids));
            self.replace(writer, &parent_ref, dict);
            self.nodes[node].node_ref = copy_ref;
        }
    }

    fn edit_kids(
        &self,
        writer: &mut PdfWriter,
        node: usize,
        added: i64,
        change: impl FnOnce(&mut Vec<PdfObject>),
    ) {
        let mut dict = self.dict(writer, &self.nodes[node].node_ref);
        let mut kids = kids_of(&mut dict);
        change(&mut kids);
        dict.insert(b"Kids".to_vec(), PdfObject::Array(kids));
        self.replace(writer, &self.nodes[node].node_ref, dict);

        let mut above = Some(node);
        while let Some(node) = above {
            let Node {
                node_ref,
                listed,
                page_count,
                ..
            } = &self.nodes[node];
            let mut dict = self.dict(writer, node_ref);
            let count = *page_count as i64 + added;
            dict.insert(b"Count".to_vec(), PdfObject::Integer(count));
            self.replace(writer, node_ref, dict);
            above = listed.map(|(parent, _)| parent);
        }
    }

    fn objects<'w>(&'w self, writer: &'w PdfWriter) -> Objects<'w> {
        Objects {
            writer,
            positions: &self.positions,
        }
    }

    fn dict(&self, writer: &PdfWriter, r: &IndirectRef) -> PdfDict {
        self.objects(writer)
            .named(r)
            .and_then(PdfObject::as_dict)
            .cloned()
            .unwrap_or_default()
    }

    fn replace(&self, writer: &mut PdfWriter, r: &IndirectRef, dict: PdfDict) {
        if let Some(&at) = self.positions.get(&r.obj_num) {
            writer.objects[at].1 = PdfObject::Dict(dict);
        }
    }
}

fn kids_of(dict: &mut PdfDict) -> Vec<PdfObject> {
    match dict.remove(b"Kids") {
        Some(PdfObject::Array(kids)) => kids,
        _ => Vec::new(),
    }
}
