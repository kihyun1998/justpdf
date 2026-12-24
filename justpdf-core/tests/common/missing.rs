pub fn without_object(mut bytes: Vec<u8>, num: u32) -> Vec<u8> {
    let header = format!("\n{num} 0 obj");
    let at = bytes
        .windows(header.len())
        .position(|w| w == header.as_bytes())
        .unwrap();
    bytes[at + 1..at + header.len()].fill(b'x');
    bytes
}
