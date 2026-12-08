// SPDX-License-Identifier: MPL-2.0
//! Length-prefixed XXTEA as used in Cocos2d-x resources and player metadata
//! directories. It uses little-endian 32-bit words, the key zero-padded to 16
//! bytes, and the plaintext length stored in the last word.

const DELTA: u32 = 0x9e37_79b9;

fn words(data: &[u8]) -> Vec<u32> {
    data.chunks(4)
        .map(|c| {
            let mut w = [0u8; 4];
            w[..c.len()].copy_from_slice(c);
            u32::from_le_bytes(w)
        })
        .collect()
}

/// `xxtea_decrypt`: `None` when the length word is inconsistent.
pub fn decrypt(data: &[u8], key: &[u8]) -> Option<Vec<u8>> {
    if data.is_empty() || data.len() % 4 != 0 {
        return None;
    }
    let mut k = [0u8; 16];
    let n = key.len().min(16);
    k[..n].copy_from_slice(&key[..n]);
    let k = words(&k);
    let mut v = words(data);
    let n = v.len();
    if n < 2 {
        return None;
    }
    let rounds = (6 + 52 / n) as u32;
    let mut sum = rounds.wrapping_mul(DELTA);
    let mut y = v[0];
    while sum != 0 {
        let e = (sum >> 2) & 3;
        for p in (0..n).rev() {
            let z = v[if p == 0 { n - 1 } else { p - 1 }];
            let mx = ((z >> 5 ^ y << 2).wrapping_add(y >> 3 ^ z << 4))
                ^ ((sum ^ y).wrapping_add(k[(p & 3) ^ e as usize] ^ z));
            v[p] = v[p].wrapping_sub(mx);
            y = v[p];
        }
        sum = sum.wrapping_sub(DELTA);
    }
    let len = v[n - 1] as usize;
    let max = (n - 1) * 4;
    if len > max || len < max.saturating_sub(6) {
        return None;
    }
    let mut out: Vec<u8> = v.iter().flat_map(|w| w.to_le_bytes()).collect();
    out.truncate(len);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encrypt(data: &[u8], key: &[u8]) -> Vec<u8> {
        let mut k = [0u8; 16];
        k[..key.len().min(16)].copy_from_slice(&key[..key.len().min(16)]);
        let k = words(&k);
        let mut v = words(data);
        v.push(data.len() as u32);
        let n = v.len();
        let rounds = (6 + 52 / n) as u32;
        let mut sum = 0u32;
        let mut z = v[n - 1];
        for _ in 0..rounds {
            sum = sum.wrapping_add(DELTA);
            let e = (sum >> 2) & 3;
            for p in 0..n {
                let y = v[(p + 1) % n];
                let mx = ((z >> 5 ^ y << 2).wrapping_add(y >> 3 ^ z << 4))
                    ^ ((sum ^ y).wrapping_add(k[(p & 3) ^ e as usize] ^ z));
                v[p] = v[p].wrapping_add(mx);
                z = v[p];
            }
        }
        v.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    #[test]
    fn round_trips_cocos_xxtea() {
        let plain = b"print('hello from an encrypted chunk')";
        let enc = encrypt(plain, b"2dxLua");
        assert_eq!(decrypt(&enc, b"2dxLua").as_deref(), Some(&plain[..]));
    }
}
