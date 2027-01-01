pub fn segment(marker: u8, body: &[u8]) -> Vec<u8> {
    let length = (body.len() as u16 + 2).to_be_bytes();
    [&[0xFF, marker][..], &length, body].concat()
}

/// A JPEG of 8 × 8 blocks, `columns` in a row, each of one colour given as the
/// samples it stores. `sof` is the frame's marker: 0xC2 is written as
/// progressive, any other as baseline. `segments` come right before the frame.
pub fn flat_jpeg(sof: u8, columns: usize, blocks: &[&[u8]], segments: &[u8]) -> Vec<u8> {
    let count = blocks[0].len();
    let rows = blocks.len() / columns;
    let is_progressive = sof == 0xC2;
    let scan = |ids: &[u8], last_coefficient: [u8; 2], bits: String| {
        let named = ids.iter().flat_map(|id| [*id, 0]);
        let header: Vec<u8> = std::iter::once(ids.len() as u8)
            .chain(named)
            .chain(last_coefficient)
            .chain([0])
            .collect();
        let padded = bits.len().next_multiple_of(8);
        let bits = format!("{bits:1<padded$}");
        let data = (0..padded).step_by(8).flat_map(|at| {
            let byte = u8::from_str_radix(&bits[at..at + 8], 2).unwrap();
            [byte, 0].into_iter().take(if byte == 0xFF { 2 } else { 1 })
        });
        [segment(0xDA, &header), data.collect()].concat()
    };

    let mut previous = vec![128; count];
    let mut bits = String::new();
    for (sample, before) in blocks
        .iter()
        .flat_map(|block| block.iter().zip(0..count))
        .map(|(sample, component)| (i32::from(*sample), component))
    {
        let change = sample - previous[before];
        previous[before] = sample;
        let size = (32 - change.unsigned_abs().leading_zeros()) as usize;
        bits += &format!("{size:04b}");
        if size > 0 {
            let value = if change < 0 {
                change + (1 << size) - 1
            } else {
                change
            };
            bits += &format!("{value:0size$b}");
        }
        if !is_progressive {
            bits.push('0');
        }
    }
    let ids: Vec<u8> = (1..=count as u8).collect();
    let scans = if is_progressive {
        let first = scan(&ids, [0, 0], bits);
        let rest = ids
            .iter()
            .map(|id| scan(&[*id], [1, 63], "0".repeat(blocks.len())));
        std::iter::once(first)
            .chain(rest)
            .collect::<Vec<_>>()
            .concat()
    } else {
        scan(&ids, [0, 63], bits)
    };

    let side = |blocks: usize| (blocks as u16 * 8).to_be_bytes();
    let mut frame = vec![8];
    frame.extend(side(rows));
    frame.extend(side(columns));
    frame.push(count as u8);
    frame.extend(ids.iter().flat_map(|id| [*id, 0x11, 0]));
    let dc_codes: Vec<u8> = [0, 0, 0, 0, 12]
        .into_iter()
        .chain([0; 12])
        .chain(0..12)
        .collect();
    let ac_codes: Vec<u8> = [0x10, 1].into_iter().chain([0; 15]).chain([0]).collect();
    [
        vec![0xFF, 0xD8],
        segment(0xDB, &[&[0][..], &[8; 64]].concat()),
        segments.to_vec(),
        segment(sof, &frame),
        segment(0xC4, &dc_codes),
        segment(0xC4, &ac_codes),
        scans,
        vec![0xFF, 0xD9],
    ]
    .concat()
}
