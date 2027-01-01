use crate::jpeg::segment;

pub fn exif(big_endian: bool, tag: u16, field_type: u16, count: u32, value: u16) -> Vec<u8> {
    let short = |v: u16| {
        if big_endian {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        }
    };
    let long = |v: u32| {
        if big_endian {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        }
    };
    let order = if big_endian { b"MM" } else { b"II" };
    let other = [&short(0x0100)[..], &short(3), &long(1), &short(8), &[0, 0]].concat();
    let asked = [
        &short(tag)[..],
        &short(field_type),
        &long(count),
        &short(value),
        &[0, 0],
    ];
    let body = [
        &b"Exif\0\0"[..],
        order,
        &short(42),
        &long(8),
        &short(2),
        &other,
        &asked.concat(),
        &long(0),
    ]
    .concat();
    segment(0xE1, &body)
}

pub fn orientation(value: u16) -> Vec<u8> {
    exif(true, 0x0112, 3, 1, value)
}
