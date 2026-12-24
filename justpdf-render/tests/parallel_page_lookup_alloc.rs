#![cfg(feature = "parallel")]

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use justpdf_core::page::collect_pages;
use justpdf_render::render::render_page_info;
use justpdf_render::{RenderOptions, render_pages_parallel};

struct Counting;

static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn allocations_during(run: impl FnOnce()) -> usize {
    let before = ALLOCATIONS.load(Ordering::Relaxed);
    run();
    ALLOCATIONS.load(Ordering::Relaxed) - before
}

#[test]
fn rendering_pages_in_parallel_walks_the_tree_once() {
    const PAGES: usize = 300;
    let kids: String = (0..PAGES).map(|i| format!("{} 0 R ", i + 3)).collect();
    let root = format!("<< /Type /Pages /Kids [{kids}] /Count {PAGES} >>");
    let mut objects = vec![
        common::Plain("<< /Type /Catalog /Pages 2 0 R >>"),
        common::Plain(&root),
    ];
    objects.extend(
        (0..PAGES).map(|_| common::Plain("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>")),
    );
    let doc = common::pdf(&objects);
    let options = RenderOptions::default();
    let indices: Vec<usize> = (0..PAGES).collect();
    let in_parallel = || {
        let results = render_pages_parallel(&doc, &indices, &options);
        assert!(results.iter().all(Result::is_ok));
    };
    in_parallel();

    let one_walk = allocations_during(|| {
        for page in collect_pages(&doc).unwrap() {
            render_page_info(&doc, &page, &options).unwrap();
        }
    });
    let parallel = allocations_during(in_parallel);
    assert!(
        parallel < 2 * one_walk,
        "{parallel} allocations, against {one_walk} for one walk"
    );
}
