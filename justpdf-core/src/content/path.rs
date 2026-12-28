use std::ops::Range;

use crate::content::interpret::Matrix;
use crate::content::{ContentOp, Operand};
use crate::page::Rect;

pub(crate) type Point = (f64, f64);

#[derive(Debug, Clone, Copy)]
pub(crate) struct StrokeStyle {
    pub(crate) width: Option<f64>,
    pub(crate) cap: Option<i64>,
    pub(crate) join: Option<i64>,
    pub(crate) miter_limit: Option<f64>,
}

impl Default for StrokeStyle {
    fn default() -> Self {
        Self {
            width: Some(1.0),
            cap: Some(0),
            join: Some(0),
            miter_limit: Some(10.0),
        }
    }
}

const MITER_LIMIT_TOLERANCE: f64 = 1.001;

impl StrokeStyle {
    pub(crate) fn set(&mut self, op: &ContentOp) {
        let operand = match &op.operands[..] {
            [operand] => Some(operand),
            _ => None,
        };
        match op.operator.as_slice() {
            b"w" => self.width = operand.and_then(Operand::as_f64),
            b"J" => self.cap = operand.and_then(Operand::as_i64),
            b"j" => self.join = operand.and_then(Operand::as_i64),
            _ => self.miter_limit = operand.and_then(Operand::as_f64),
        }
    }

    fn half_width(&self) -> Option<f64> {
        self.width.map(|width| width.abs() / 2.0)
    }

    fn reach(&self) -> Option<f64> {
        let half = self.half_width()?;
        Some(match self.cap {
            Some(0 | 1) => half,
            _ => half * std::f64::consts::SQRT_2,
        })
    }

    fn miter_tip(&self, previous: Point, corner: Point, next: Point) -> Option<Point> {
        if matches!(self.join, Some(1 | 2)) {
            return None;
        }
        let into = direction(previous, corner);
        let out_of = direction(corner, next);
        let half_cosine = (into.0 + out_of.0).hypot(into.1 + out_of.1) / 2.0;
        let outward = (into.0 - out_of.0, into.1 - out_of.1);
        let turn = outward.0.hypot(outward.1);
        let is_cut = self
            .miter_limit
            .is_some_and(|limit| 1.0 / half_cosine > limit * MITER_LIMIT_TOLERANCE);
        if is_cut || turn == 0.0 {
            return None;
        }
        let length = self.half_width()? / half_cosine / turn;
        Some((corner.0 + outward.0 * length, corner.1 + outward.1 * length))
    }
}

fn direction(from: Point, to: Point) -> Point {
    let (x, y) = (to.0 - from.0, to.1 - from.1);
    let length = x.hypot(y);
    (x / length, y / length)
}

#[derive(Debug, Clone, Copy)]
struct Vertex {
    at: Point,
    is_on_path: bool,
}

#[derive(Debug, Clone, Copy)]
struct Subpath {
    first: usize,
    is_closed: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Path {
    construction: Vec<usize>,
    vertices: Vec<Vertex>,
    subpaths: Vec<Subpath>,
    ctm: Option<Matrix>,
    is_unplaceable: bool,
}

pub(crate) fn is_construction(operator: &[u8]) -> bool {
    matches!(operator, b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re")
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct PathEnd {
    pub(crate) closes: bool,
    pub(crate) is_filled: bool,
    pub(crate) is_stroked: bool,
}

impl PathEnd {
    pub(crate) fn of(operator: &[u8]) -> Option<Self> {
        let (closes, is_filled, is_stroked) = match operator {
            b"n" => (false, false, false),
            b"f" | b"F" | b"f*" => (false, true, false),
            b"S" => (false, false, true),
            b"s" => (true, false, true),
            b"B" | b"B*" => (false, true, true),
            b"b" | b"b*" => (true, true, true),
            _ => return None,
        };
        Some(Self {
            closes,
            is_filled,
            is_stroked,
        })
    }
}

impl Path {
    pub(crate) fn construction(&self) -> &[usize] {
        &self.construction
    }

    pub(crate) fn clear(&mut self) {
        self.construction.clear();
        self.vertices.clear();
        self.subpaths.clear();
        self.ctm = None;
        self.is_unplaceable = false;
    }

    pub(crate) fn construct(&mut self, index: usize, op: &ContentOp, ctm: &Matrix) {
        self.construction.push(index);
        self.place(ctm);
        if self.extend(op).is_none() {
            self.is_unplaceable = true;
        }
    }

    pub(crate) fn end(&mut self, ctm: &Matrix, closes: bool) {
        if self.construction.is_empty() {
            return;
        }
        self.place(ctm);
        if closes {
            self.close();
        }
        self.drop_lone_move();
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.vertices.is_empty() && !self.is_unplaceable
    }

    fn place(&mut self, ctm: &Matrix) {
        if *self.ctm.get_or_insert(*ctm) != *ctm {
            self.is_unplaceable = true;
        }
    }

    fn extend(&mut self, op: &ContentOp) -> Option<()> {
        match op.operator.as_slice() {
            b"m" => {
                let [x, y] = numbers(op)?;
                self.start((x, y));
            }
            b"l" => {
                let [x, y] = numbers(op)?;
                self.reopen()?;
                self.push((x, y), true);
            }
            b"c" => {
                let [x1, y1, x2, y2, x3, y3] = numbers(op)?;
                self.reopen()?;
                self.push((x1, y1), false);
                self.push((x2, y2), false);
                self.push((x3, y3), true);
            }
            b"v" | b"y" => {
                let [x1, y1, x3, y3] = numbers(op)?;
                self.reopen()?;
                self.push((x1, y1), false);
                self.push((x3, y3), true);
            }
            b"re" => {
                let [x, y, width, height] = numbers(op)?;
                self.start((x, y));
                self.push((x + width, y), true);
                self.push((x + width, y + height), true);
                self.push((x, y + height), true);
                self.close();
            }
            _ => {
                self.reopen()?;
                self.close();
            }
        }
        Some(())
    }

    fn push(&mut self, at: Point, is_on_path: bool) {
        self.vertices.push(Vertex { at, is_on_path });
    }

    fn start(&mut self, at: Point) {
        self.drop_lone_move();
        self.subpaths.push(Subpath {
            first: self.vertices.len(),
            is_closed: false,
        });
        self.push(at, true);
    }

    fn reopen(&mut self) -> Option<()> {
        let last = *self.subpaths.last()?;
        if last.is_closed {
            self.start(self.vertices[last.first].at);
        }
        Some(())
    }

    fn close(&mut self) {
        if let Some(last) = self.subpaths.last_mut() {
            last.is_closed = true;
        }
    }

    fn drop_lone_move(&mut self) {
        if let Some(last) = self.subpaths.last()
            && !last.is_closed
            && last.first + 1 == self.vertices.len()
        {
            self.vertices.pop();
            self.subpaths.pop();
        }
    }

    pub(crate) fn fill_box(&self) -> Option<Rect> {
        self.placed_box((0.0, 0.0), std::iter::empty())
    }

    pub(crate) fn stroke_box(&self, style: &StrokeStyle) -> Option<Rect> {
        let Matrix { a, b, c, d, .. } = self.ctm?;
        let reach = style.reach()?;
        let tips = self.miter_tips(style);
        self.placed_box((reach * a.hypot(c), reach * b.hypot(d)), tips.into_iter())
    }

    pub(crate) fn rectangle(&self) -> Option<[Point; 4]> {
        let ctm = self.ctm.filter(|_| !self.is_unplaceable)?;
        let [_] = self.construction[..] else {
            return None;
        };
        let corners: &[Vertex; 4] = self.vertices.as_slice().try_into().ok()?;
        Some(corners.map(|corner| ctm.transform_point(corner.at.0, corner.at.1)))
    }

    fn placed_box(&self, reach: (f64, f64), tips: impl Iterator<Item = Point>) -> Option<Rect> {
        let ctm = self.ctm.filter(|_| !self.is_unplaceable)?;
        let place = |(x, y): Point| ctm.transform_point(x, y);
        let around = self.vertices.iter().flat_map(|vertex| {
            let (x, y) = place(vertex.at);
            [(x - reach.0, y - reach.1), (x + reach.0, y + reach.1)]
        });
        bounds(around.chain(tips.map(place)))
    }

    fn miter_tips(&self, style: &StrokeStyle) -> Vec<Point> {
        let ends = self.subpaths.iter().skip(1).map(|subpath| subpath.first);
        let ends = ends.chain([self.vertices.len()]);
        let mut tips = Vec::new();
        for (subpath, end) in self.subpaths.iter().zip(ends) {
            let corners = self.distinct_vertices(subpath.first..end, subpath.is_closed);
            let count = corners.len();
            if count < 2 {
                continue;
            }
            let joined = if subpath.is_closed {
                0..count
            } else {
                1..count.saturating_sub(1)
            };
            tips.extend(joined.filter(|&i| corners[i].is_on_path).filter_map(|i| {
                let previous = corners[(i + count - 1) % count].at;
                let next = corners[(i + 1) % count].at;
                style.miter_tip(previous, corners[i].at, next)
            }));
        }
        tips
    }

    fn distinct_vertices(&self, range: Range<usize>, is_closed: bool) -> Vec<Vertex> {
        let mut distinct: Vec<Vertex> = Vec::new();
        for vertex in &self.vertices[range] {
            match distinct.last_mut() {
                Some(last) if last.at == vertex.at => last.is_on_path |= vertex.is_on_path,
                _ => distinct.push(*vertex),
            }
        }
        while is_closed && distinct.len() > 1 && distinct[0].at == distinct[distinct.len() - 1].at {
            distinct.pop();
        }
        distinct
    }
}

fn numbers<const N: usize>(op: &ContentOp) -> Option<[f64; N]> {
    let operands: &[Operand; N] = op.operands.as_slice().try_into().ok()?;
    let mut values = [0.0; N];
    for (value, operand) in values.iter_mut().zip(operands) {
        *value = operand.as_f64()?;
    }
    Some(values)
}

fn bounds(points: impl Iterator<Item = Point>) -> Option<Rect> {
    let mut bounds: Option<Rect> = None;
    for (x, y) in points {
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        let b = bounds.get_or_insert(Rect {
            llx: x,
            lly: y,
            urx: x,
            ury: y,
        });
        b.llx = b.llx.min(x);
        b.lly = b.lly.min(y);
        b.urx = b.urx.max(x);
        b.ury = b.ury.max(y);
    }
    bounds
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Clip {
    bounds: Option<Rect>,
    is_rectangle: bool,
}

impl Default for Clip {
    fn default() -> Self {
        Self {
            bounds: None,
            is_rectangle: true,
        }
    }
}

impl Clip {
    pub(crate) fn narrow(&mut self, path: &Path) {
        self.is_rectangle &= path.rectangle().is_some_and(is_upright);
        let Some(path) = path.fill_box() else {
            return;
        };
        self.bounds = Some(match self.bounds {
            None => path,
            Some(old) => Rect {
                llx: old.llx.max(path.llx),
                lly: old.lly.max(path.lly),
                urx: old.urx.min(path.urx),
                ury: old.ury.min(path.ury),
            },
        });
    }

    pub(crate) fn is_rectangle(&self) -> bool {
        self.is_rectangle
    }

    pub(crate) fn region(&self, page: &Rect) -> Option<Rect> {
        let region = self.bounds.unwrap_or(*page);
        (region.llx <= region.urx && region.lly <= region.ury).then_some(region)
    }
}

fn is_upright([a, b, c, _]: [Point; 4]) -> bool {
    (a.1 == b.1 && b.0 == c.0) || (a.0 == b.0 && b.1 == c.1)
}
