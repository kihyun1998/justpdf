pub(crate) mod contents;

use std::sync::Arc;

use crate::error::{JustPdfError, Result};
use crate::object::{IndirectRef, PdfDict, PdfObject};
use crate::parser::PdfDocument;
use crate::tree_walk::{Ancestors, VisitBudget};

/// A rectangle defined by [llx, lly, urx, ury].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub llx: f64,
    pub lly: f64,
    pub urx: f64,
    pub ury: f64,
}

impl Rect {
    pub fn width(&self) -> f64 {
        (self.urx - self.llx).abs()
    }

    pub fn height(&self) -> f64 {
        (self.ury - self.lly).abs()
    }

    /// Parse a Rect from a PDF array of two opposite corners, normalised:
    /// `llx ≤ urx` and `lly ≤ ury` whichever corners the array gives.
    pub fn from_pdf_array(arr: &[PdfObject]) -> Option<Self> {
        if arr.len() < 4 {
            return None;
        }
        Some(
            Self {
                llx: arr[0].as_f64()?,
                lly: arr[1].as_f64()?,
                urx: arr[2].as_f64()?,
                ury: arr[3].as_f64()?,
            }
            .normalized(),
        )
    }

    /// The same rectangle with `llx ≤ urx` and `lly ≤ ury`.
    pub fn normalized(self) -> Self {
        Self {
            llx: self.llx.min(self.urx),
            lly: self.lly.min(self.ury),
            urx: self.llx.max(self.urx),
            ury: self.lly.max(self.ury),
        }
    }

    pub(crate) fn transformed_bounds(self, [a, b, c, d, e, f]: [f64; 6]) -> Self {
        let mut bounds = Self {
            llx: f64::INFINITY,
            lly: f64::INFINITY,
            urx: f64::NEG_INFINITY,
            ury: f64::NEG_INFINITY,
        };
        for (x, y) in [
            (self.llx, self.lly),
            (self.urx, self.lly),
            (self.llx, self.ury),
            (self.urx, self.ury),
        ] {
            let (tx, ty) = (a * x + c * y + e, b * x + d * y + f);
            bounds.llx = bounds.llx.min(tx);
            bounds.lly = bounds.lly.min(ty);
            bounds.urx = bounds.urx.max(tx);
            bounds.ury = bounds.ury.max(ty);
        }
        bounds
    }
}

impl std::fmt::Display for Rect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{} {} {} {}]", self.llx, self.lly, self.urx, self.ury)
    }
}

/// Information about a single PDF page.
#[derive(Debug, Clone)]
pub struct PageInfo {
    /// 0-based page index.
    pub index: usize,
    /// The indirect reference to this page object.
    pub page_ref: IndirectRef,
    /// MediaBox (required, possibly inherited).
    pub media_box: Rect,
    /// CropBox (optional, defaults to MediaBox).
    pub crop_box: Option<Rect>,
    /// BleedBox (optional).
    pub bleed_box: Option<Rect>,
    /// TrimBox (optional).
    pub trim_box: Option<Rect>,
    /// ArtBox (optional).
    pub art_box: Option<Rect>,
    /// `/Rotate` as the file gives it, or 0 without one. [`normalize_rotation`]
    /// turns it into the angle the page is displayed at.
    pub rotate: i64,
    /// Reference to the Contents (stream or array of streams).
    pub contents_ref: Option<PdfObject>,
    /// The page's own or inherited `/Resources`: a dictionary or a reference
    /// to one. Pages that inherit it from the same node share one value.
    pub resources_ref: Option<Arc<PdfObject>>,
}

/// The angle a page is displayed at, 0, 90, 180 or 270 degrees clockwise, for
/// a `/Rotate` value such as [`PageInfo::rotate`].
///
/// The value is reduced to a full turn, so -90 is 270 and 450 is 90. One that
/// is not a multiple of 90 is 0.
pub fn normalize_rotation(rotate: i64) -> i64 {
    match rotate.rem_euclid(360) {
        quarter_turn @ (90 | 180 | 270) => quarter_turn,
        _ => 0,
    }
}

/// Walk the page tree and collect all pages in order.
///
/// This expands the whole tree and does not read `/Count`, unlike
/// [`page_count`] and [`get_page`]. Where a file lists the same nodes many
/// times under an honest `/Count` of N, `page_count` is N and
/// `get_page(doc, N - 1)` finds the last page, while this can fail with
/// `LimitExceeded`.
///
/// Fails with `CircularReference` when a `/Pages` node lists one of its own
/// ancestors as a kid, and with `LimitExceeded` when shared nodes make the
/// walk read more than a few times the size of the tree or a node is nested
/// more than 64 levels deep.
pub fn collect_pages(doc: &PdfDocument) -> Result<Vec<PageInfo>> {
    let pages = collect_pages_with_inherited(doc)?;
    Ok(pages.into_iter().map(|(page, _)| page).collect())
}

pub(crate) fn collect_pages_with_inherited(
    doc: &PdfDocument,
) -> Result<Vec<(PageInfo, InheritedAttrs)>> {
    let catalog_ref = doc
        .catalog_ref()
        .ok_or(JustPdfError::TrailerNotFound)?
        .clone();

    let catalog = doc.resolve(&catalog_ref)?;
    let catalog_dict = catalog.as_dict().ok_or(JustPdfError::InvalidObject {
        offset: 0,
        detail: "catalog is not a dict".into(),
    })?;

    let pages_ref = catalog_dict
        .get_ref(b"Pages")
        .ok_or(JustPdfError::InvalidObject {
            offset: 0,
            detail: "catalog has no /Pages".into(),
        })?
        .clone();

    let mut pages = Vec::new();
    let nothing_inherited = InheritedAttrs::default();
    let mut above: Vec<InheritedAttrs> = Vec::new();
    walk_page_tree(
        &pages_ref,
        |r| doc.resolve(r),
        |node_ref, _, step| {
            let inherited = above.last().unwrap_or(&nothing_inherited);
            match step {
                TreeStep::Enter(dict) => {
                    let mut own = inherited.with_overrides(dict);
                    own.keep_as_written(dict);
                    above.push(own);
                }
                TreeStep::Leave => drop(above.pop()),
                TreeStep::Page(dict) => {
                    let page = inherited.page_info(pages.len(), node_ref, dict);
                    pages.push((page, inherited.clone()));
                }
                TreeStep::NotADict => return Err(node_is_not_a_dict()),
            }
            Ok(())
        },
    )?;
    Ok(pages)
}

/// Get the number of pages: the root `/Count` of the page tree, or, where that
/// is not a non-negative number, the number of pages a walk of the tree counts.
///
/// A usable root `/Count` is returned as it is, without checking it against the
/// tree, so [`collect_pages`] can find another number of pages, or fail.
///
/// The walk does not read the `/Count` of inner nodes, by which [`get_page`]
/// skips subtrees; where one is false, `get_page` can find no page at an index
/// below this number. [`find_page`] finds one.
///
/// The walk fails with `CircularReference` when a `/Pages` node lists one of
/// its own ancestors as a kid, with `LimitExceeded` when shared nodes make it
/// read more than a few times the size of the tree or a node is nested more
/// than 64 levels deep, and with `InvalidObject` when a node is not a
/// dictionary.
pub fn page_count(doc: &PdfDocument) -> Result<usize> {
    let catalog_ref = doc
        .catalog_ref()
        .ok_or(JustPdfError::TrailerNotFound)?
        .clone();

    let catalog = doc.resolve(&catalog_ref)?;
    let catalog_dict = catalog.as_dict().ok_or(JustPdfError::InvalidObject {
        offset: 0,
        detail: "catalog is not a dict".into(),
    })?;

    let pages_ref = catalog_dict
        .get_ref(b"Pages")
        .ok_or(JustPdfError::InvalidObject {
            offset: 0,
            detail: "catalog has no /Pages".into(),
        })?
        .clone();

    let pages_obj = doc.resolve(&pages_ref)?;
    let pages_dict = pages_obj.as_dict().ok_or(JustPdfError::InvalidObject {
        offset: 0,
        detail: "Pages is not a dict".into(),
    })?;

    match subtree_count(pages_dict) {
        Some(count) => Ok(count),
        None => count_pages(doc, &pages_ref),
    }
}

fn is_page(dict: &PdfDict, inherits_media_box: bool) -> bool {
    dict.get_name(b"Type") == Some(b"Page") || dict.contains_key(b"MediaBox") || inherits_media_box
}

pub(crate) fn is_page_tree_node(dict: &PdfDict) -> bool {
    dict.get_name(b"Type") == Some(b"Pages") || is_page(dict, false)
}

fn count_pages(doc: &PdfDocument, root: &IndirectRef) -> Result<usize> {
    let mut count = 0;
    walk_page_tree(
        root,
        |r| doc.resolve(r),
        |_, _, step| {
            match step {
                TreeStep::Page(_) => count += 1,
                TreeStep::NotADict => return Err(node_is_not_a_dict()),
                TreeStep::Enter(_) | TreeStep::Leave => {}
            }
            Ok(())
        },
    )?;
    Ok(count)
}

/// A `/Pages` node's `/Count`, when it is a non-negative number.
fn subtree_count(dict: &PdfDict) -> Option<usize> {
    dict.get_i64(b"Count").and_then(|n| usize::try_from(n).ok())
}

/// Get a single page by 0-based index without collecting all pages.
///
/// Pages are numbered by `/Count`: a subtree is skipped as holding as many
/// pages as its `/Count` says. Where one is false, the index of a page here is
/// not its index in [`collect_pages`]; [`find_page`] follows that one.
///
/// This walks the page tree, counting pages as it goes, and returns the
/// `PageInfo` for the requested page as soon as it is found.  For documents
/// with many pages this avoids allocating and resolving every page object when
/// only a single page is needed.
///
/// A `/Count` that is missing or negative skips no subtree. Any other is
/// trusted, so this can find a page of a file whose tree [`collect_pages`]
/// refuses to expand.
///
/// Fails with `PageOutOfRange` when `index` is not below the root `/Count`,
/// or, where the root has no `/Count`, when the tree holds no page at
/// `index` — `count` is then the root `/Count`, or the number of pages the
/// walk counted. Fails with `InvalidObject` when `index` is below the root
/// `/Count` but the tree holds no page there. Fails with
/// `CircularReference` when a `/Pages` node lists one of its own
/// ancestors as a kid, and with `LimitExceeded` when shared nodes make the
/// walk read more than a few times the size of the tree or a node is nested
/// more than 64 levels deep.
pub fn get_page(doc: &PdfDocument, index: usize) -> Result<PageInfo> {
    let catalog_ref = doc
        .catalog_ref()
        .ok_or(JustPdfError::TrailerNotFound)?
        .clone();

    let catalog = doc.resolve(&catalog_ref)?;
    let catalog_dict = catalog.as_dict().ok_or(JustPdfError::InvalidObject {
        offset: 0,
        detail: "catalog is not a dict".into(),
    })?;

    let pages_ref = catalog_dict
        .get_ref(b"Pages")
        .ok_or(JustPdfError::InvalidObject {
            offset: 0,
            detail: "catalog has no /Pages".into(),
        })?
        .clone();

    // Optional: fast-path bounds check via /Count.
    let pages_obj = doc.resolve(&pages_ref)?;
    let pages_dict = pages_obj.as_dict().ok_or(JustPdfError::InvalidObject {
        offset: 0,
        detail: "Pages is not a dict".into(),
    })?;
    let root_count = subtree_count(pages_dict);
    if let Some(count) = root_count
        && index >= count
    {
        return Err(JustPdfError::PageOutOfRange { index, count });
    }

    let inherited = InheritedAttrs::default();
    let mut counter: usize = 0;
    walk_page_tree_find(
        doc,
        &pages_ref,
        &inherited,
        index,
        &mut counter,
        &mut Ancestors::default(),
        &mut VisitBudget::default(),
    )
    .and_then(|opt| match (opt, root_count) {
        (Some(page), _) => Ok(page),
        (None, None) => Err(JustPdfError::PageOutOfRange {
            index,
            count: counter,
        }),
        (None, Some(_)) => Err(JustPdfError::InvalidObject {
            offset: 0,
            detail: format!("page index {index} not found in page tree"),
        }),
    })
}

/// Get a single page by the 0-based index it has in [`collect_pages`]'s list.
///
/// Where `collect_pages` fails, or its list holds no page at `index`, this is
/// what [`get_page`] returns: its page, such as one of a tree `collect_pages`
/// refuses to expand, or its error, such as `PageOutOfRange` past the last page.
///
/// Every call walks the page tree. To look up many pages, call `collect_pages`
/// once and `get_page` for the indices its list does not give.
pub fn find_page(doc: &PdfDocument, index: usize) -> Result<PageInfo> {
    let pages = collect_pages(doc).unwrap_or_default();
    match pages.into_iter().nth(index) {
        Some(page) => Ok(page),
        None => get_page(doc, index),
    }
}

pub(crate) fn listed_page(doc: &PdfDocument, index: usize) -> Result<PageInfo> {
    let pages = collect_pages(doc)?;
    let count = pages.len();
    pages
        .into_iter()
        .nth(index)
        .ok_or(JustPdfError::PageOutOfRange { index, count })
}

/// Recursively walk the page tree looking for the page at `target` index.
/// `counter` tracks how many leaf pages have been seen so far.
/// Returns `Ok(Some(page))` as soon as the target page is found, or
/// `Ok(None)` after exhausting the subtree without finding it.
/// `ancestors` holds the `/Pages` nodes above `node_ref`; meeting one again
/// is `CircularReference`, and too many of them `LimitExceeded`. Every node
/// visit is charged to `budget`; past it is `LimitExceeded`.
fn walk_page_tree_find(
    doc: &PdfDocument,
    node_ref: &IndirectRef,
    inherited: &InheritedAttrs,
    target: usize,
    counter: &mut usize,
    ancestors: &mut Ancestors,
    budget: &mut VisitBudget,
) -> Result<Option<PageInfo>> {
    ancestors.check_depth(Some(node_ref))?;
    let node_obj = budget.enter(node_ref, || doc.resolve(node_ref))?;
    let dict = node_obj.as_dict().ok_or_else(node_is_not_a_dict)?;

    let node_type = dict.get_name(b"Type").unwrap_or(b"");

    match node_type {
        b"Pages" => {
            // Pruning: if this subtree's /Count means the target lies beyond
            // it, skip the entire subtree.
            if let Some(count) = subtree_count(dict)
                && counter.saturating_add(count) <= target
            {
                *counter += count;
                return Ok(None);
            }

            let updated = inherited.with_overrides(dict);
            ancestors.enter(Some(node_ref))?;
            if let Some(kids) = dict.get_array(b"Kids") {
                let kid_refs: Vec<IndirectRef> = kids
                    .iter()
                    .filter_map(|obj| obj.as_reference().cloned())
                    .collect();

                for kid_ref in kid_refs {
                    if let Some(page) = walk_page_tree_find(
                        doc, &kid_ref, &updated, target, counter, ancestors, budget,
                    )? {
                        return Ok(Some(page));
                    }
                }
            }
            ancestors.leave();
            Ok(None)
        }
        _ if is_page(dict, inherited.media_box.is_some()) => {
            let current_index = *counter;
            *counter += 1;

            if current_index != target {
                return Ok(None);
            }

            Ok(Some(inherited.page_info(current_index, node_ref, dict)))
        }
        _ => Ok(None),
    }
}

/// Attributes that can be inherited from parent Pages nodes.
#[derive(Debug, Clone, Default)]
pub(crate) struct InheritedAttrs {
    media_box: Option<Rect>,
    crop_box: Option<Rect>,
    rotate: Option<i64>,
    resources: Option<Arc<PdfObject>>,
    as_written: [Option<Arc<PdfObject>>; AS_WRITTEN.len()],
}

const AS_WRITTEN: [&[u8]; 3] = [b"MediaBox", b"CropBox", b"Rotate"];

impl InheritedAttrs {
    pub(crate) fn as_written(&self, key: &[u8]) -> Option<&Arc<PdfObject>> {
        if key == b"Resources" {
            return self.resources.as_ref();
        }
        let at = AS_WRITTEN.iter().position(|written| *written == key)?;
        self.as_written[at].as_ref()
    }

    fn keep_as_written(&mut self, dict: &PdfDict) {
        for (kept, key) in self.as_written.iter_mut().zip(AS_WRITTEN) {
            let value = match dict.get(key) {
                Some(reference @ PdfObject::Reference(_)) => reference.clone(),
                Some(angle) if key == b"Rotate" && angle.as_i64().is_some() => angle.clone(),
                Some(PdfObject::Array(corners))
                    if key != b"Rotate" && Rect::from_pdf_array(corners).is_some() =>
                {
                    PdfObject::Array(corners[..4].to_vec())
                }
                _ => continue,
            };
            *kept = Some(Arc::new(value));
        }
    }

    /// Create a child copy with overrides from a Pages/Page dict.
    fn with_overrides(&self, dict: &PdfDict) -> Self {
        let mut child = self.clone();

        child.media_box = own_media_box(dict).or(child.media_box);
        if let Some(arr) = dict.get_array(b"CropBox")
            && let Some(rect) = Rect::from_pdf_array(arr)
        {
            child.crop_box = Some(rect);
        }
        if let Some(r) = dict.get_i64(b"Rotate") {
            child.rotate = Some(r);
        }
        if let Some(resources) = dict.get(b"Resources") {
            child.resources = Some(Arc::new(resources.clone()));
        }

        child
    }

    fn page_info(&self, index: usize, page_ref: &IndirectRef, dict: &PdfDict) -> PageInfo {
        let own = self.with_overrides(dict);
        PageInfo {
            index,
            page_ref: page_ref.clone(),
            media_box: own.media_box.unwrap_or(Rect {
                llx: 0.0,
                lly: 0.0,
                urx: 612.0,
                ury: 792.0,
            }),
            crop_box: own.crop_box,
            bleed_box: dict.get_array(b"BleedBox").and_then(Rect::from_pdf_array),
            trim_box: dict.get_array(b"TrimBox").and_then(Rect::from_pdf_array),
            art_box: dict.get_array(b"ArtBox").and_then(Rect::from_pdf_array),
            rotate: own.rotate.unwrap_or(0),
            contents_ref: dict.get(b"Contents").cloned(),
            resources_ref: own.resources,
        }
    }
}

fn own_media_box(dict: &PdfDict) -> Option<Rect> {
    dict.get_array(b"MediaBox").and_then(Rect::from_pdf_array)
}

fn node_is_not_a_dict() -> JustPdfError {
    JustPdfError::InvalidObject {
        offset: 0,
        detail: "page tree node is not a dict".into(),
    }
}

pub(crate) enum TreeStep<'a> {
    Enter(&'a PdfDict),
    Leave,
    Page(&'a PdfDict),
    NotADict,
}

pub(crate) fn walk_page_tree(
    root: &IndirectRef,
    resolve: impl Fn(&IndirectRef) -> Result<PdfObject>,
    step: impl FnMut(&IndirectRef, usize, TreeStep<'_>) -> Result<()>,
) -> Result<()> {
    PageTreeWalk {
        resolve,
        step,
        ancestors: Ancestors::default(),
        budget: VisitBudget::default(),
    }
    .visit(root, 0, false)
}

struct PageTreeWalk<R, S> {
    resolve: R,
    step: S,
    ancestors: Ancestors,
    budget: VisitBudget,
}

impl<R, S> PageTreeWalk<R, S>
where
    R: Fn(&IndirectRef) -> Result<PdfObject>,
    S: FnMut(&IndirectRef, usize, TreeStep<'_>) -> Result<()>,
{
    fn visit(
        &mut self,
        node_ref: &IndirectRef,
        slot: usize,
        inherits_media_box: bool,
    ) -> Result<()> {
        self.ancestors.check_depth(Some(node_ref))?;
        let node = self.budget.enter(node_ref, || (self.resolve)(node_ref))?;
        let Some(dict) = node.as_dict() else {
            return (self.step)(node_ref, slot, TreeStep::NotADict);
        };
        if dict.get_name(b"Type") != Some(b"Pages") {
            if is_page(dict, inherits_media_box) {
                (self.step)(node_ref, slot, TreeStep::Page(dict))?;
            }
            return Ok(());
        }

        let inherits_media_box = inherits_media_box || own_media_box(dict).is_some();
        self.ancestors.enter(Some(node_ref))?;
        (self.step)(node_ref, slot, TreeStep::Enter(dict))?;
        for (slot, kid) in dict.get_array(b"Kids").into_iter().flatten().enumerate() {
            if let Some(kid_ref) = kid.as_reference() {
                self.visit(kid_ref, slot, inherits_media_box)?;
            }
        }
        self.ancestors.leave();
        (self.step)(node_ref, slot, TreeStep::Leave)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pdf(objects: &[String]) -> PdfDocument {
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut xref = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
        for (i, body) in objects.iter().enumerate() {
            xref += &format!("{:010} 00000 n \n", out.len());
            out.extend(format!("{} 0 obj\n{body}\nendobj\n", i + 1).into_bytes());
        }
        let xref_at = out.len();
        out.extend(xref.into_bytes());
        out.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_at}\n%%EOF\n",
                objects.len() + 1
            )
            .into_bytes(),
        );
        PdfDocument::from_bytes(out).unwrap()
    }

    fn resources(page: &PageInfo) -> &Arc<PdfObject> {
        page.resources_ref.as_ref().unwrap()
    }

    fn only_key(page: &PageInfo) -> &[u8] {
        let dict = resources(page).as_dict().unwrap();
        assert_eq!(dict.len(), 1);
        dict.iter().next().unwrap().0
    }

    #[test]
    fn a_rotation_is_reduced_to_a_quarter_turn() {
        for (rotate, displayed) in [
            (0, 0),
            (90, 90),
            (180, 180),
            (270, 270),
            (360, 0),
            (450, 90),
            (-90, 270),
            (-180, 180),
            (-450, 270),
            (45, 0),
            (-45, 0),
            (91, 0),
            (i64::MAX, 0),
            (i64::MIN, 0),
        ] {
            assert_eq!(normalize_rotation(rotate), displayed, "/Rotate {rotate}");
        }
    }

    #[test]
    fn pages_inheriting_a_direct_resources_dictionary_share_it() {
        const N: usize = 4000;
        let fonts: String = (0..N).map(|i| format!("/F{i} 3 0 R ")).collect();
        let kids: String = (0..N).map(|i| format!("{} 0 R ", i + 4)).collect();
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            format!(
                "<< /Type /Pages /Count {N} /Resources << /Font << {fonts}>> >> /Kids [{kids}] >>"
            ),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
        ];
        objects.resize(N + 3, "<< /Type /Page /Parent 2 0 R >>".to_string());

        let pages = collect_pages(&pdf(&objects)).unwrap();

        assert_eq!(pages.len(), N);
        let shared = resources(&pages[0]);
        assert_eq!(
            shared.as_dict().unwrap().get_dict(b"Font").unwrap().len(),
            N
        );
        assert!(pages.iter().all(|p| Arc::ptr_eq(resources(p), shared)));
        assert_eq!(Arc::strong_count(shared), N);
    }

    #[test]
    fn a_page_shares_resources_only_with_pages_inheriting_from_the_same_node() {
        let doc = pdf(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Count 6 /Resources << /Root 1 >> /Kids [3 0 R 4 0 R 5 0 R 6 0 R 9 0 R] >>",
            "<< /Type /Page /Parent 2 0 R >>",
            "<< /Type /Page /Parent 2 0 R /Resources << /Own 1 >> >>",
            "<< /Type /Page /Parent 2 0 R /Resources << /Own 1 >> >>",
            "<< /Type /Pages /Parent 2 0 R /Count 2 /Resources << /Inner 1 >> /Kids [7 0 R 8 0 R] >>",
            "<< /Type /Page /Parent 6 0 R >>",
            "<< /Type /Page /Parent 6 0 R >>",
            "<< /Type /Page /Parent 2 0 R >>",
        ]
        .map(String::from));

        let pages = collect_pages(&doc).unwrap();

        let keys: Vec<&[u8]> = pages.iter().map(only_key).collect();
        let expected: [&[u8]; 6] = [b"Root", b"Own", b"Own", b"Inner", b"Inner", b"Root"];
        assert_eq!(keys, expected);
        let sharing = |i: usize| -> Vec<usize> {
            (0..pages.len())
                .filter(|&j| Arc::ptr_eq(resources(&pages[i]), resources(&pages[j])))
                .collect()
        };
        assert_eq!(sharing(0), [0, 5]);
        assert_eq!(sharing(1), [1]);
        assert_eq!(sharing(2), [2]);
        assert_eq!(sharing(3), [3, 4]);
        for (i, page) in pages.iter().enumerate() {
            let found = get_page(&doc, i).unwrap();
            assert_eq!(found.resources_ref, page.resources_ref);
        }
    }

    #[test]
    fn test_rect_from_array() {
        let arr = vec![
            PdfObject::Integer(0),
            PdfObject::Integer(0),
            PdfObject::Integer(612),
            PdfObject::Integer(792),
        ];
        let rect = Rect::from_pdf_array(&arr).unwrap();
        assert_eq!(rect.llx, 0.0);
        assert_eq!(rect.ury, 792.0);
        assert_eq!(rect.width(), 612.0);
        assert_eq!(rect.height(), 792.0);
    }

    #[test]
    fn test_rect_from_real_array() {
        let arr = vec![
            PdfObject::Real(10.5),
            PdfObject::Real(20.5),
            PdfObject::Real(595.0),
            PdfObject::Real(842.0),
        ];
        let rect = Rect::from_pdf_array(&arr).unwrap();
        assert_eq!(rect.llx, 10.5);
        assert_eq!(rect.width(), 584.5);
    }

    #[test]
    fn a_rect_written_upper_right_first_is_normalised() {
        let arr = [100, 120, 0, 100].map(PdfObject::Integer).to_vec();
        assert_eq!(
            Rect::from_pdf_array(&arr),
            Some(Rect {
                llx: 0.0,
                lly: 100.0,
                urx: 100.0,
                ury: 120.0,
            })
        );
    }

    #[test]
    fn test_rect_too_short() {
        let arr = vec![PdfObject::Integer(0), PdfObject::Integer(0)];
        assert!(Rect::from_pdf_array(&arr).is_none());
    }

    #[test]
    fn test_rect_display() {
        let rect = Rect {
            llx: 0.0,
            lly: 0.0,
            urx: 612.0,
            ury: 792.0,
        };
        assert_eq!(rect.to_string(), "[0 0 612 792]");
    }
}
