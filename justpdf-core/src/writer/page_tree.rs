use std::collections::{BTreeMap, HashMap, HashSet};

use crate::error::{JustPdfError, Result};
use crate::object::{IndirectRef, PdfDict, PdfObject};
use crate::page::{Rect, TreeStep, walk_page_tree};
use crate::writer::{PageBuilder, PdfWriter};

pub(crate) struct PageTree {
    nodes: Vec<Node>,
    pages: Vec<Page>,
    positions: HashMap<u32, usize>,
    direct_kid: Option<IndirectRef>,
    moved_resources: MovedResources,
}

pub(crate) type MovedResources = HashMap<u32, u32>;

pub(crate) struct Rebuilt {
    pub(crate) left_out: HashSet<u32>,
    pub(crate) copied_a_page: bool,
    pub(crate) moved_resources: MovedResources,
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
pub(crate) struct Objects<'w> {
    pub(crate) writer: &'w PdfWriter,
    pub(crate) positions: &'w HashMap<u32, usize>,
}

impl<'w> Objects<'w> {
    pub(crate) fn all(self) -> impl Iterator<Item = (u32, &'w PdfObject)> {
        let object = |at: usize| &self.writer.objects[at].1;
        self.positions
            .iter()
            .map(move |(&num, &at)| (num, object(at)))
    }

    pub(crate) fn numbered(self, num: u32) -> Option<&'w PdfObject> {
        let &at = self.positions.get(&num)?;
        Some(&self.writer.objects[at].1)
    }

    pub(crate) fn named(self, r: &IndirectRef) -> Option<&'w PdfObject> {
        self.numbered(r.obj_num)
            .filter(|_| self.writer.generation(r.obj_num) == r.gen_num)
    }

    pub(crate) fn resolved<'v>(self, value: &'v PdfObject) -> Option<&'v PdfObject>
    where
        'w: 'v,
    {
        match value {
            PdfObject::Reference(r) => self.named(r),
            direct => Some(direct),
        }
    }

    pub(crate) fn is_page_or_catalog(self, object: &PdfObject) -> bool {
        let kind = object.as_dict().and_then(|dict| dict.get(b"Type"));
        let kind = kind.and_then(|kind| self.resolved(kind)?.as_name());
        matches!(kind, Some(b"Page" | b"Pages" | b"Catalog"))
    }

    pub(crate) fn walk_pages(
        self,
        root: &IndirectRef,
        step: impl FnMut(&IndirectRef, usize, TreeStep<'_>) -> Result<()>,
    ) -> Result<()> {
        let node = |r: &IndirectRef| Ok(self.named(r).cloned().unwrap_or(PdfObject::Null));
        walk_page_tree(root, node, step)
    }

    fn rect(self, value: &PdfObject) -> Option<PdfObject> {
        let corners = self.resolved(value)?.as_array()?.iter().take(4);
        let corners = corners.map(|corner| self.resolved(corner).cloned());
        let corners: Vec<PdfObject> = corners.collect::<Option<_>>()?;
        Rect::from_pdf_array(&corners).map(|_| PdfObject::Array(corners))
    }
}

pub(crate) fn positions(writer: &PdfWriter) -> HashMap<u32, usize> {
    let mut positions = HashMap::with_capacity(writer.objects.len());
    for (at, (num, _)) in writer.objects.iter().enumerate() {
        positions.entry(*num).or_insert(at);
    }
    positions
}

fn invalid(detail: impl Into<String>) -> JustPdfError {
    JustPdfError::InvalidObject {
        offset: 0,
        detail: detail.into(),
    }
}

impl PageTree {
    pub(crate) fn read(writer: &PdfWriter, root: &IndirectRef) -> Result<Self> {
        let positions = positions(writer);
        let objects = Objects {
            writer,
            positions: &positions,
        };
        let mut nodes: Vec<Node> = Vec::new();
        let mut pages = Vec::new();
        let mut unreadable = None;
        let mut direct_kid = None;
        let mut root_count = None;
        let mut open: Vec<usize> = Vec::new();
        objects.walk_pages(root, |node_ref, slot, step| {
            let listed = open.last().map(|&node| (node, slot));
            match step {
                TreeStep::Enter(dict) => {
                    if dict.get_ref(b"Kids").is_some() {
                        return Err(invalid(format!(
                            "the /Kids of {node_ref} is a reference, which page edits do not follow"
                        )));
                    }
                    let kids = dict.get_array(b"Kids").unwrap_or_default();
                    if kids.iter().any(|kid| kid.as_dict().is_some()) {
                        direct_kid.get_or_insert_with(|| node_ref.clone());
                    }
                    let inherited = match open.last() {
                        Some(&above) => {
                            let above: &Node = &nodes[above];
                            above.inherited.with(node_ref.obj_num, dict, objects)
                        }
                        None => {
                            let count = dict.get(b"Count");
                            let count = count.and_then(|value| objects.resolved(value));
                            root_count = count.and_then(PdfObject::as_i64);
                            Inherited::default().with(node_ref.obj_num, dict, objects)
                        }
                    };
                    open.push(nodes.len());
                    nodes.push(Node {
                        node_ref: node_ref.clone(),
                        listed,
                        page_count: 0,
                        inherited,
                    });
                }
                TreeStep::Leave => drop(open.pop()),
                TreeStep::Page(_) | TreeStep::NotADict => {
                    let Some(listed) = listed else { return Ok(()) };
                    if matches!(step, TreeStep::NotADict) {
                        unreadable.get_or_insert_with(|| node_ref.clone());
                    }
                    for &node in &open {
                        nodes[node].page_count += 1;
                    }
                    pages.push(Page {
                        page_ref: node_ref.clone(),
                        listed,
                    });
                }
            }
            Ok(())
        })?;
        if nodes.is_empty() {
            return Err(invalid("the root of the page tree is not a /Pages node"));
        }
        if let Some(kid) = unreadable
            && root_count != Some(pages.len() as i64)
        {
            return Err(invalid(format!(
                "the pages cannot be counted: {kid} cannot be read, and the /Count of the root does not agree with the {} pages found",
                pages.len()
            )));
        }
        Ok(Self {
            nodes,
            pages,
            positions,
            direct_kid,
            moved_resources: MovedResources::new(),
        })
    }

    fn check_rebuildable(&self) -> Result<()> {
        match &self.direct_kid {
            Some(node) => Err(invalid(format!(
                "the /Kids of {node} holds a dictionary instead of a reference to one"
            ))),
            None => Ok(()),
        }
    }

    fn page(&self, index: usize) -> Result<&Page> {
        let count = self.pages.len();
        self.pages
            .get(index)
            .ok_or(JustPdfError::PageOutOfRange { index, count })
    }

    pub(crate) fn delete(mut self, writer: &mut PdfWriter, index: usize) -> Result<MovedResources> {
        let (node, slot) = self.page(index)?.listed;
        self.separate(writer, node);
        self.edit_kids(writer, node, -1, |kids| {
            kids.remove(slot);
        });
        Ok(self.moved_resources)
    }

    pub(crate) fn insert(
        mut self,
        writer: &mut PdfWriter,
        index: usize,
        page: PageBuilder,
    ) -> Result<MovedResources> {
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
        self.track(writer, &page_ref);
        if turned || cropped {
            self.change_dict(writer, &page_ref, |dict| {
                if turned {
                    dict.insert(b"Rotate".to_vec(), PdfObject::Integer(0));
                }
                if cropped && let Some(media_box) = dict.get(b"MediaBox").cloned() {
                    dict.insert(b"CropBox".to_vec(), media_box);
                }
            });
        }
        self.edit_kids(writer, node, 1, |kids| {
            kids.insert(slot, PdfObject::Reference(page_ref));
        });
        Ok(self.moved_resources)
    }

    pub(crate) fn reorder(mut self, writer: &mut PdfWriter, order: &[usize]) -> Result<Rebuilt> {
        self.check_rebuildable()?;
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
        Ok(Rebuilt {
            left_out: HashSet::new(),
            copied_a_page: self.flatten(writer, order),
            moved_resources: self.moved_resources,
        })
    }

    pub(crate) fn select(mut self, writer: &mut PdfWriter, indices: &[usize]) -> Result<Rebuilt> {
        self.check_rebuildable()?;
        if indices.is_empty() {
            return Err(invalid("no page is selected"));
        }
        let mut kept = HashSet::new();
        for &index in indices {
            let page = self.page(index)?;
            if self.page_dict(writer, page).is_none() {
                return Err(invalid(format!(
                    "the page at page index {index} cannot be read"
                )));
            }
            kept.insert(page.page_ref.obj_num);
        }
        let left_out = self
            .pages
            .iter()
            .filter(|page| self.page_dict(writer, page).is_some())
            .map(|page| page.page_ref.obj_num)
            .filter(|num| !kept.contains(num))
            .collect();
        Ok(Rebuilt {
            left_out,
            copied_a_page: self.flatten(writer, indices),
            moved_resources: self.moved_resources,
        })
    }

    fn page_dict<'w>(&'w self, writer: &'w PdfWriter, page: &Page) -> Option<&'w PdfDict> {
        self.objects(writer).named(&page.page_ref)?.as_dict()
    }

    fn flatten(&mut self, writer: &mut PdfWriter, indices: &[usize]) -> bool {
        let root_ref = self.nodes[0].node_ref.clone();
        let mut listed = HashSet::new();
        let mut rewritten = Vec::new();
        let mut kids = Vec::with_capacity(indices.len());
        let mut all_read = true;
        let mut copied_a_page = false;
        for &index in indices {
            let page = &self.pages[index];
            let Some(dict) = self.page_dict(writer, page) else {
                all_read = false;
                kids.push(PdfObject::Reference(page.page_ref.clone()));
                continue;
            };
            let mut dict = dict.clone();
            let page_ref = page.page_ref.clone();
            let page_num = page_ref.obj_num;
            let above = &self.nodes[page.listed.0].inherited;
            let attributes = above.with(page_num, &dict, self.objects(writer));
            for (key, value) in attributes.values {
                dict.insert(key.to_vec(), value);
            }
            if let Some(num) = attributes.resources
                && num != page_num
            {
                let resources = self.share_resources(writer, num);
                dict.insert(b"Resources".to_vec(), resources);
            }
            dict.insert(b"Parent".to_vec(), PdfObject::Reference(root_ref.clone()));
            let page_ref = if listed.insert(page_num) {
                rewritten.push((page_ref.clone(), dict));
                page_ref
            } else {
                copied_a_page = true;
                writer.add_object(PdfObject::Dict(dict))
            };
            kids.push(PdfObject::Reference(page_ref));
        }
        for (page_ref, dict) in rewritten {
            self.change_dict(writer, &page_ref, |page| *page = dict);
        }

        self.change_dict(writer, &root_ref, |root| {
            root.insert(b"Count".to_vec(), PdfObject::Integer(kids.len() as i64));
            root.insert(b"Kids".to_vec(), PdfObject::Array(kids));
            if all_read {
                for key in [&b"MediaBox"[..], b"CropBox", b"Rotate", b"Resources"] {
                    root.remove(key);
                }
            }
        });
        copied_a_page
    }

    fn share_resources(&mut self, writer: &mut PdfWriter, num: u32) -> PdfObject {
        let node_ref = writer.reference_to(num);
        let node = self.objects(writer).named(&node_ref);
        let resources = node.and_then(|node| node.as_dict()?.get(b"Resources"));
        match resources.cloned().unwrap_or(PdfObject::Null) {
            PdfObject::Reference(r) => PdfObject::Reference(r),
            direct => {
                let moved = writer.add_object(direct);
                self.moved_resources.insert(num, moved.obj_num);
                let moved = PdfObject::Reference(moved);
                self.change_dict(writer, &node_ref, |node| {
                    node.insert(b"Resources".to_vec(), moved.clone());
                });
                moved
            }
        }
    }

    fn track(&mut self, writer: &PdfWriter, added: &IndirectRef) {
        let mut newest_first = writer.objects.iter().enumerate().rev();
        if let Some((at, _)) = newest_first.find(|(_, (num, _))| *num == added.obj_num) {
            self.positions.insert(added.obj_num, at);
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
            if self.dict(writer, &shared).contains_key(b"Resources") {
                self.share_resources(writer, shared.obj_num);
            }
            let mut copy = self.dict(writer, &shared);
            copy.insert(b"Parent".to_vec(), PdfObject::Reference(parent_ref.clone()));
            let copy_ref = writer.add_object(PdfObject::Dict(copy));
            self.track(writer, &copy_ref);
            self.change_kids(writer, &parent_ref, |kids| {
                kids[slot] = PdfObject::Reference(copy_ref.clone());
            });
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
        self.change_kids(writer, &self.nodes[node].node_ref, change);

        let mut above = Some(node);
        while let Some(node) = above {
            let Node {
                node_ref,
                listed,
                page_count,
                ..
            } = &self.nodes[node];
            let count = PdfObject::Integer(*page_count as i64 + added);
            self.change_dict(writer, node_ref, |dict| {
                dict.insert(b"Count".to_vec(), count);
            });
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

    fn change_dict(
        &self,
        writer: &mut PdfWriter,
        r: &IndirectRef,
        change: impl FnOnce(&mut PdfDict),
    ) {
        if let Some(&at) = self.positions.get(&r.obj_num)
            && let PdfObject::Dict(dict) = &mut writer.objects[at].1
        {
            change(dict);
        }
    }

    fn change_kids(
        &self,
        writer: &mut PdfWriter,
        node_ref: &IndirectRef,
        change: impl FnOnce(&mut Vec<PdfObject>),
    ) {
        self.change_dict(writer, node_ref, |dict| {
            let mut kids = match dict.remove(b"Kids") {
                Some(PdfObject::Array(kids)) => kids,
                _ => Vec::new(),
            };
            change(&mut kids);
            dict.insert(b"Kids".to_vec(), PdfObject::Array(kids));
        });
    }
}
