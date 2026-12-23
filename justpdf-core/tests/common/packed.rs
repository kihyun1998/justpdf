pub fn file(plain: &[(u32, Vec<u8>)], packed: &[(u32, u32, u32)]) -> Vec<u8> {
    let numbers = plain.iter().map(|o| o.0).chain(packed.iter().map(|o| o.0));
    let xref_num = numbers.max().unwrap() + 1;
    let mut entries = vec![[0u8; 9]; xref_num as usize + 1];
    let entry = |kind: u8, second: u32, third: u32| {
        let mut e = [kind, 0, 0, 0, 0, 0, 0, 0, 0];
        e[1..5].copy_from_slice(&second.to_be_bytes());
        e[5..].copy_from_slice(&third.to_be_bytes());
        e
    };
    let mut out = b"%PDF-1.7\n".to_vec();
    for (num, body) in plain {
        entries[*num as usize] = entry(1, out.len() as u32, 0);
        out.extend_from_slice(format!("{num} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    for (num, container, index) in packed {
        entries[*num as usize] = entry(2, *container, *index);
    }
    let xref = out.len();
    entries[xref_num as usize] = entry(1, xref as u32, 0);
    let entries = entries.concat();
    out.extend_from_slice(
        format!(
            "{xref_num} 0 obj\n<< /Type /XRef /W [1 4 4] /Size {} /Root 1 0 R /Length {} >>\nstream\n",
            xref_num + 1,
            entries.len()
        )
        .as_bytes(),
    );
    out.extend_from_slice(&entries);
    out.extend_from_slice(format!("\nendstream\nendobj\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    out
}
