use std::collections::HashSet;

use crate::error::{JustPdfError, Result};
use crate::object::{IndirectRef, PdfDict, PdfObject};
use crate::parser::PdfDocument;
use crate::tree_walk::VisitBudget;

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
    /// Page rotation in degrees (0, 90, 180, 270).
    pub rotate: i64,
    /// Reference to the Contents (stream or array of streams).
    pub contents_ref: Option<PdfObject>,
    /// Reference to the Resources dict.
    pub resources_ref: Option<PdfObject>,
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
/// walk read more than a few times the size of the tree.
pub fn collect_pages(doc: &PdfDocument) -> Result<Vec<PageInfo>> {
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
    let inherited = InheritedAttrs::default();
    walk_page_tree(
        doc,
        &pages_ref,
        &inherited,
        &mut HashSet::new(),
        &mut VisitBudget::default(),
        &mut pages,
    )?;
    Ok(pages)
}

/// Get the number of pages: the root `/Count` of the page tree, or, where that
/// is not a non-negative integer, the number of pages a walk of the tree counts.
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
/// read more than a few times the size of the tree, and with `InvalidObject`
/// when a node is not a dictionary.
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
        None => count_pages(
            doc,
            &pages_ref,
            false,
            &mut HashSet::new(),
            &mut VisitBudget::default(),
        ),
    }
}

fn is_page(dict: &PdfDict, inherits_media_box: bool) -> bool {
    dict.get_name(b"Type") == Some(b"Page") || dict.contains_key(b"MediaBox") || inherits_media_box
}

fn count_pages(
    doc: &PdfDocument,
    node_ref: &IndirectRef,
    inherits_media_box: bool,
    ancestors: &mut HashSet<IndirectRef>,
    budget: &mut VisitBudget,
) -> Result<usize> {
    let node_obj = budget.enter(node_ref, || doc.resolve(node_ref))?;
    let dict = node_obj.as_dict().ok_or(JustPdfError::InvalidObject {
        offset: 0,
        detail: "page tree node is not a dict".into(),
    })?;

    if dict.get_name(b"Type") != Some(b"Pages") {
        return Ok(usize::from(is_page(dict, inherits_media_box)));
    }

    let inherits_media_box = inherits_media_box || own_media_box(dict).is_some();
    enter_pages_node(ancestors, node_ref)?;
    let mut count = 0;
    for kid in dict.get_array(b"Kids").into_iter().flatten() {
        if let Some(kid_ref) = kid.as_reference() {
            count += count_pages(doc, kid_ref, inherits_media_box, ancestors, budget)?;
        }
    }
    ancestors.remove(node_ref);
    Ok(count)
}

/// A `/Pages` node's `/Count`, when it is a non-negative integer.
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
/// walk read more than a few times the size of the tree.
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
        &mut HashSet::new(),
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
/// is `CircularReference`. Every node visit is charged to `budget`; past it
/// is `LimitExceeded`.
fn walk_page_tree_find(
    doc: &PdfDocument,
    node_ref: &IndirectRef,
    inherited: &InheritedAttrs,
    target: usize,
    counter: &mut usize,
    ancestors: &mut HashSet<IndirectRef>,
    budget: &mut VisitBudget,
) -> Result<Option<PageInfo>> {
    let node_obj = budget.enter(node_ref, || doc.resolve(node_ref))?;
    let dict = node_obj.as_dict().ok_or(JustPdfError::InvalidObject {
        offset: 0,
        detail: "page tree node is not a dict".into(),
    })?;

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
            enter_pages_node(ancestors, node_ref)?;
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
            ancestors.remove(node_ref);
            Ok(None)
        }
        _ if is_page(dict, inherited.media_box.is_some()) => {
            let current_index = *counter;
            *counter += 1;

            if current_index != target {
                return Ok(None);
            }

            let updated = inherited.with_overrides(dict);

            let media_box = updated.media_box.unwrap_or(Rect {
                llx: 0.0,
                lly: 0.0,
                urx: 612.0,
                ury: 792.0,
            });

            Ok(Some(PageInfo {
                index: current_index,
                page_ref: node_ref.clone(),
                media_box,
                crop_box: updated
                    .crop_box
                    .or_else(|| dict.get_array(b"CropBox").and_then(Rect::from_pdf_array)),
                bleed_box: dict.get_array(b"BleedBox").and_then(Rect::from_pdf_array),
                trim_box: dict.get_array(b"TrimBox").and_then(Rect::from_pdf_array),
                art_box: dict.get_array(b"ArtBox").and_then(Rect::from_pdf_array),
                rotate: updated.rotate.unwrap_or(0),
                contents_ref: dict.get(b"Contents").cloned(),
                resources_ref: updated
                    .resources
                    .or_else(|| dict.get(b"Resources").cloned()),
            }))
        }
        _ => Ok(None),
    }
}

/// Attributes that can be inherited from parent Pages nodes.
#[derive(Debug, Clone, Default)]
struct InheritedAttrs {
    media_box: Option<Rect>,
    crop_box: Option<Rect>,
    rotate: Option<i64>,
    resources: Option<PdfObject>,
}

impl InheritedAttrs {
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
        if dict.get(b"Resources").is_some() {
            child.resources = dict.get(b"Resources").cloned();
        }

        child
    }
}

fn own_media_box(dict: &PdfDict) -> Option<Rect> {
    dict.get_array(b"MediaBox").and_then(Rect::from_pdf_array)
}

/// Records `node_ref` as an ancestor of the kids about to be walked.
fn enter_pages_node(ancestors: &mut HashSet<IndirectRef>, node_ref: &IndirectRef) -> Result<()> {
    if ancestors.insert(node_ref.clone()) {
        Ok(())
    } else {
        Err(JustPdfError::CircularReference {
            obj_num: node_ref.obj_num,
            gen_num: node_ref.gen_num,
        })
    }
}

/// Recursively walk the page tree. `ancestors` holds the `/Pages` nodes
/// above `node_ref`; meeting one again is `CircularReference`. Every node
/// visit is charged to `budget`; past it is `LimitExceeded`.
fn walk_page_tree(
    doc: &PdfDocument,
    node_ref: &IndirectRef,
    inherited: &InheritedAttrs,
    ancestors: &mut HashSet<IndirectRef>,
    budget: &mut VisitBudget,
    pages: &mut Vec<PageInfo>,
) -> Result<()> {
    let node_obj = budget.enter(node_ref, || doc.resolve(node_ref))?;
    let dict = node_obj.as_dict().ok_or(JustPdfError::InvalidObject {
        offset: 0,
        detail: "page tree node is not a dict".into(),
    })?;

    let node_type = dict.get_name(b"Type").unwrap_or(b"");

    match node_type {
        b"Pages" => {
            let updated = inherited.with_overrides(dict);
            enter_pages_node(ancestors, node_ref)?;
            if let Some(kids) = dict.get_array(b"Kids") {
                let kid_refs: Vec<IndirectRef> = kids
                    .iter()
                    .filter_map(|obj| obj.as_reference().cloned())
                    .collect();

                for kid_ref in kid_refs {
                    walk_page_tree(doc, &kid_ref, &updated, ancestors, budget, pages)?;
                }
            }
            ancestors.remove(node_ref);
        }
        _ if is_page(dict, inherited.media_box.is_some()) => {
            let updated = inherited.with_overrides(dict);

            let media_box = updated.media_box.unwrap_or(Rect {
                llx: 0.0,
                lly: 0.0,
                urx: 612.0,
                ury: 792.0,
            });

            let page_info = PageInfo {
                index: pages.len(),
                page_ref: node_ref.clone(),
                media_box,
                crop_box: updated
                    .crop_box
                    .or_else(|| dict.get_array(b"CropBox").and_then(Rect::from_pdf_array)),
                bleed_box: dict.get_array(b"BleedBox").and_then(Rect::from_pdf_array),
                trim_box: dict.get_array(b"TrimBox").and_then(Rect::from_pdf_array),
                art_box: dict.get_array(b"ArtBox").and_then(Rect::from_pdf_array),
                rotate: updated.rotate.unwrap_or(0),
                contents_ref: dict.get(b"Contents").cloned(),
                resources_ref: updated
                    .resources
                    .or_else(|| dict.get(b"Resources").cloned()),
            };

            pages.push(page_info);
        }
        _ => {
            // Unknown type, skip
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
