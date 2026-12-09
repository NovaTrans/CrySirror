// SPDX-License-Identifier: MPL-2.0
//! Windows Japanese ANSI/OEM conversion. The mapping data, including
//! best-fit and vendor extensions, is distributed under Unicode-3.0.
const DECODE: &[u8] = include_bytes!("cp932-decode.bin");
const ENCODE: &[u8] = include_bytes!("cp932-encode.bin");

fn lookup(table: &[u8], input: u16) -> u16 {
    let [high, low] = input.to_be_bytes();
    let page = usize::from(table[usize::from(high)]);
    let at = 256 + (page * 256 + usize::from(low)) * 2;
    u16::from_le_bytes([table[at], table[at + 1]])
}

pub fn decode(bytes: &[u8]) -> Vec<u16> {
    let mut result = Vec::with_capacity(bytes.len());
    let mut input = bytes.iter().copied().peekable();
    while let Some(first) = input.next() {
        let code = if matches!(first, 0x81..=0x9f | 0xe0..=0xfc) {
            match input.next_if(|&trail| trail != 0) {
                Some(trail) => u16::from_be_bytes([first, trail]),
                None => {
                    result.push(0x30fb);
                    continue;
                }
            }
        } else {
            u16::from(first)
        };
        result.push(lookup(DECODE, code));
    }
    result
}

pub fn encode(words: &[u16]) -> Vec<u8> {
    let mut result = Vec::with_capacity(words.len());
    for &unit in words {
        let [lead, trail] = lookup(ENCODE, unit).to_be_bytes();
        if lead != 0 {
            result.push(lead)
        }
        result.push(trail);
    }
    result
}
