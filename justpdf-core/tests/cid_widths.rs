//! Text extraction advances a Type0 font by its descendant CID font's `/W`
//! and `/DW`, read in core.

#[path = "common/pdf.rs"]
mod pdf;
#[path = "common/type0.rs"]
mod type0;

use type0::{cid_font, round, type0_page};

fn char_xs(descendants: &str, shown: &str, objects_from_6: &[&str]) -> Vec<f64> {
    type0_page(
        &format!("/Encoding /Identity-H /DescendantFonts {descendants}"),
        &format!("10 100 Td <{shown}> Tj"),
        objects_from_6,
    )
    .chars
    .iter()
    .map(|c| round(c.x))
    .collect()
}

/// `char_xs` with the descendant font `cid` as object 6.
fn xs(cid: &str, shown: &str, extra: &[&str]) -> Vec<f64> {
    let mut objects = vec![cid];
    objects.extend_from_slice(extra);
    char_xs("[6 0 R]", shown, &objects)
}

#[test]
fn both_w_forms_place_the_glyphs() {
    // CID 1 is 2000 units (list form), CID 2 is 500 (range form).
    let cid = cid_font("/DW 1000 /W [1 [2000] 2 2 500]");
    assert_eq!(xs(&cid, "000100020001", &[]), vec![10.0, 30.0, 35.0]);
}

#[test]
fn a_cid_outside_w_advances_by_dw_or_1000() {
    assert_eq!(xs(&cid_font("/DW 300"), "00050005", &[]), vec![10.0, 13.0]);
    assert_eq!(xs(&cid_font(""), "00050005", &[]), vec![10.0, 20.0]);
}

#[test]
fn an_indirect_w_is_read() {
    let cid = cid_font("/W 7 0 R");
    assert_eq!(
        xs(&cid, "000100020001", &["[1 [2000] 2 2 500]"]),
        vec![10.0, 30.0, 35.0]
    );
}

#[test]
fn indirect_values_inside_w_are_read() {
    let cid = cid_font("/W [1 7 0 R 2 2 8 0 R]");
    assert_eq!(
        xs(&cid, "000100020001", &["[2000]", "500"]),
        vec![10.0, 30.0, 35.0]
    );
}

#[test]
fn an_indirect_width_inside_a_w_list_is_read() {
    let cid = cid_font("/W [1 [7 0 R] 2 2 500]");
    assert_eq!(xs(&cid, "000100020001", &["2000"]), vec![10.0, 30.0, 35.0]);
}

#[test]
fn a_non_number_in_a_w_list_keeps_the_widths_after_it_in_place() {
    // CID 2 takes the name's place (0 wide); CID 3 is still 500.
    let cid = cid_font("/W [1 [2000 /bad 500]]");
    assert_eq!(xs(&cid, "000100030001", &[]), vec![10.0, 30.0, 35.0]);
}

#[test]
fn a_direct_descendant_font_is_read() {
    let cid = cid_font("/W [1 [2000] 2 2 500]");
    assert_eq!(
        char_xs(&format!("[{cid}]"), "000100020001", &[]),
        vec![10.0, 30.0, 35.0]
    );
}
