//! Bounds of walks over PDF object trees: visits, cycles and depth.

use std::collections::HashMap;

use crate::error::{JustPdfError, Result};
use crate::object::{IndirectRef, PdfDict, PdfObject};

const MAX_NESTING_DEPTH: usize = 64;

pub(crate) fn nested(depth: usize) -> Option<usize> {
    (depth < MAX_NESTING_DEPTH).then_some(depth + 1)
}

pub(crate) fn nested_in(owner: &IndirectRef, depth: usize) -> Result<usize> {
    nested(depth).ok_or(limit_exceeded(owner))
}

fn limit_exceeded(at: &IndirectRef) -> JustPdfError {
    JustPdfError::LimitExceeded {
        obj_num: at.obj_num,
        gen_num: at.gen_num,
    }
}

#[derive(Default)]
pub(crate) struct Ancestors(Vec<Option<IndirectRef>>);

impl Ancestors {
    pub(crate) fn root(node: Option<IndirectRef>) -> Self {
        Self(vec![node])
    }

    pub(crate) fn contains(&self, node: &IndirectRef) -> bool {
        self.0.iter().flatten().any(|ancestor| ancestor == node)
    }

    pub(crate) fn check_depth(&self, node: Option<&IndirectRef>) -> Result<()> {
        let named = node.or_else(|| self.0.iter().flatten().next_back());
        nested_in(named.unwrap_or(&IndirectRef::NONE), self.0.len()).map(drop)
    }

    pub(crate) fn enter(&mut self, node: Option<&IndirectRef>) -> Result<()> {
        if let Some(node) = node.filter(|node| self.contains(node)) {
            return Err(JustPdfError::CircularReference {
                obj_num: node.obj_num,
                gen_num: node.gen_num,
            });
        }
        self.check_depth(node)?;
        self.0.push(node.cloned());
        Ok(())
    }

    pub(crate) fn leave(&mut self) {
        self.0.pop();
    }
}

/// Times a walk may read, in total, the size of the distinct nodes it has
/// resolved.
const READS_PER_NODE: usize = 4;

const EXTRA_VALUE_READS: usize = 1 << 20;

/// Charges one tree walk's visits by the size of each object read. The nodes
/// of the tree and the values it holds are counted apart, each against the
/// summed size of the distinct objects of its kind resolved: a visit that
/// would pass `READS_PER_NODE` times that sum, plus `EXTRA_VALUE_READS` for
/// values, is refused and not charged. An object already resolved is refused
/// without resolving it again, and one that could not be read is not read
/// again.
#[derive(Default)]
pub(crate) struct VisitBudget {
    nodes: Reads,
    values: Reads,
}

impl VisitBudget {
    /// Visits `node`, resolving it with `resolve`. `None` when the visit is
    /// refused.
    pub(crate) fn visit(
        &mut self,
        node: &IndirectRef,
        resolve: impl FnOnce() -> Result<PdfObject>,
    ) -> Result<Option<PdfObject>> {
        self.nodes.read(node, resolve, 0)
    }

    /// Visits `node`, resolving it with `resolve`; `LimitExceeded` when the
    /// visit is refused.
    pub(crate) fn enter(
        &mut self,
        node: &IndirectRef,
        resolve: impl FnOnce() -> Result<PdfObject>,
    ) -> Result<PdfObject> {
        self.visit(node, resolve)?.ok_or(limit_exceeded(node))
    }

    pub(crate) fn visit_value(
        &mut self,
        value: &IndirectRef,
        resolve: impl FnOnce() -> Result<PdfObject>,
    ) -> Result<Option<PdfObject>> {
        self.values.read(value, resolve, EXTRA_VALUE_READS)
    }

    pub(crate) fn enter_value(
        &mut self,
        value: &IndirectRef,
        resolve: impl FnOnce() -> Result<PdfObject>,
    ) -> Result<PdfObject> {
        self.visit_value(value, resolve)?
            .ok_or(limit_exceeded(value))
    }

    pub(crate) fn value(
        &mut self,
        value: &PdfObject,
        resolve: impl FnOnce(&IndirectRef) -> Result<PdfObject>,
    ) -> Result<Option<PdfObject>> {
        match value {
            PdfObject::Reference(r) => self.visit_value(r, || resolve(r)),
            direct => Ok(Some(direct.clone())),
        }
    }
}

#[derive(Default)]
struct Reads {
    seen: HashMap<IndirectRef, Result<usize>>,
    resolved_size: usize,
    charged: usize,
}

impl Reads {
    fn read(
        &mut self,
        iref: &IndirectRef,
        resolve: impl FnOnce() -> Result<PdfObject>,
        extra: usize,
    ) -> Result<Option<PdfObject>> {
        match self.seen.get(iref) {
            Some(&Ok(size)) => {
                return if self.charge(size, extra) {
                    resolve().map(Some)
                } else {
                    Ok(None)
                };
            }
            Some(Err(error)) => {
                if let Some(error) = error.rebuilt() {
                    return Err(error);
                }
            }
            None => {}
        }
        let obj = match resolve() {
            Ok(obj) => obj,
            Err(error) => {
                if let Some(kept) = error.rebuilt() {
                    self.seen.insert(iref.clone(), Err(kept));
                }
                return Err(error);
            }
        };
        let size = object_size(&obj);
        self.seen.insert(iref.clone(), Ok(size));
        self.resolved_size += size;
        Ok(self.charge(size, extra).then_some(obj))
    }

    fn charge(&mut self, size: usize, extra: usize) -> bool {
        let within = self.charged + size <= READS_PER_NODE * self.resolved_size + extra;
        if within {
            self.charged += size;
        }
        within
    }
}

/// The number of objects in `obj`, counting itself and every array element
/// and dictionary value it holds directly or through nested arrays and
/// dictionaries, plus the bytes of its strings and of a stream's data.
fn object_size(obj: &PdfObject) -> usize {
    let values = |dict: &PdfDict| dict.iter().map(|(_, value)| object_size(value)).sum();
    1 + match obj {
        PdfObject::Array(items) => items.iter().map(object_size).sum(),
        PdfObject::Dict(dict) => values(dict),
        PdfObject::Stream { dict, data } => values(dict) + data.len(),
        PdfObject::String(bytes) => bytes.len(),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(obj_num: u32) -> IndirectRef {
        IndirectRef {
            obj_num,
            gen_num: 0,
        }
    }

    #[test]
    fn a_refused_revisit_does_not_resolve_the_node() {
        let big = PdfObject::Array(vec![PdfObject::Integer(0); 100]);
        let mut budget = VisitBudget::default();
        let mut resolved = 0;
        let mut refused = 0;
        for _ in 0..10 {
            let visit = budget.visit(&node(1), || {
                resolved += 1;
                Ok(big.clone())
            });
            if visit.unwrap().is_none() {
                refused += 1;
            }
        }
        assert_eq!((resolved, refused), (4, 6));
    }

    #[test]
    fn values_are_read_one_mib_past_the_ratio_and_then_not_resolved() {
        let quarter_mib = PdfObject::String(vec![0; (1 << 18) - 1]);
        let mut budget = VisitBudget::default();
        let mut resolved = 0;
        let mut refused = 0;
        for _ in 0..20 {
            let visit = budget.visit_value(&node(1), || {
                resolved += 1;
                Ok(quarter_mib.clone())
            });
            if visit.unwrap().is_none() {
                refused += 1;
            }
        }
        assert_eq!((resolved, refused), (4 + 4, 12));
        let node_visits = (0..10)
            .filter(|_| {
                let visit = budget.visit(&node(1), || Ok(quarter_mib.clone()));
                visit.unwrap().is_some()
            })
            .count();
        assert_eq!(node_visits, 4);
    }

    #[test]
    fn an_object_that_cannot_be_read_is_resolved_once() {
        let mut budget = VisitBudget::default();
        let mut resolved = 0;
        for _ in 0..3 {
            let visit = budget.visit_value(&node(1), || {
                resolved += 1;
                Err(limit_exceeded(&node(9)))
            });
            assert!(matches!(
                visit,
                Err(JustPdfError::LimitExceeded { obj_num: 9, .. })
            ));
        }
        assert_eq!(resolved, 1);
    }

    fn visits_within_budget(shared: &PdfObject) -> usize {
        let mut budget = VisitBudget::default();
        let distinct = PdfObject::Array(vec![PdfObject::Null; 100]);
        budget.visit(&node(1), || Ok(distinct)).unwrap();
        (0..1000)
            .take_while(|_| {
                let visit = budget.visit(&node(2), || Ok(shared.clone()));
                visit.unwrap().is_some()
            })
            .count()
    }

    #[test]
    fn a_byte_of_a_string_or_of_stream_data_counts_as_an_element() {
        let bytes = vec![0; 100];
        let string = PdfObject::String(bytes.clone());
        let stream = PdfObject::Stream {
            dict: PdfDict::new(),
            data: bytes,
        };
        assert_eq!(visits_within_budget(&string), 7);
        assert_eq!(visits_within_budget(&stream), 7);
    }
}
