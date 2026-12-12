//! `hash(str)` of CPython 3.13 with `PYTHONHASHSEED=0`, which `PydanticBaseModel.__hash__`
//! returns for the `_uuid` of an instance.
//!
//! CPython hashes the bytes of the string's internal form (one byte per character up to
//! U+00FF, two little-endian bytes up to U+FFFF, four above) with SipHash-1-3
//! (`Python/pyhash.c`, `Py_HASH_ALGORITHM = Py_HASH_SIPHASH13` on 64-bit builds). With
//! `PYTHONHASHSEED=0` the key is zero; with any other seed or a random one (the default)
//! the hash differs from run to run, so the reference's hash of an instance is only
//! reproducible under the seed the golden cases pin. The empty string hashes to 0 and a
//! result of -1 becomes -2 (`_Py_HashBytes`).

/// One SipHash round (`HALF_ROUND` twice in `pyhash.c`).
fn round(v: &mut [u64; 4]) {
    fn half(a: &mut u64, b: &mut u64, c: &mut u64, d: &mut u64, s: u32, t: u32) {
        *a = a.wrapping_add(*b);
        *c = c.wrapping_add(*d);
        *b = b.rotate_left(s) ^ *a;
        *d = d.rotate_left(t) ^ *c;
        *a = a.rotate_left(32);
    }
    let [mut v0, mut v1, mut v2, mut v3] = *v;
    half(&mut v0, &mut v1, &mut v2, &mut v3, 13, 16);
    half(&mut v2, &mut v1, &mut v0, &mut v3, 17, 21);
    *v = [v0, v1, v2, v3];
}

/// `siphash13(k0, k1, src, src_sz)` of `Python/pyhash.c` with the key zero.
fn siphash13(bytes: &[u8]) -> u64 {
    let (k0, k1) = (0_u64, 0_u64);
    let mut v = [
        k0 ^ 0x736f_6d65_7073_6575,
        k1 ^ 0x646f_7261_6e64_6f6d,
        k0 ^ 0x6c79_6765_6e65_7261,
        k1 ^ 0x7465_6462_7974_6573,
    ];
    let (blocks, remainder) = bytes.as_chunks::<8>();
    for block in blocks {
        let m = u64::from_le_bytes(*block);
        v[3] ^= m;
        round(&mut v);
        v[0] ^= m;
    }
    let mut tail = 0_u64;
    for (i, byte) in remainder.iter().enumerate() {
        tail |= u64::from(*byte) << (8 * i);
    }
    // The length modulo 256 in the top byte, as `pyhash.c` writes `src_sz << 56`.
    let b = ((bytes.len() as u64) << 56) | tail;
    v[3] ^= b;
    round(&mut v);
    v[0] ^= b;
    v[2] ^= 0xff;
    round(&mut v);
    round(&mut v);
    round(&mut v);
    v[0] ^ v[1] ^ v[2] ^ v[3]
}

/// Returns `hash(text)` of CPython 3.13 under `PYTHONHASHSEED=0`.
#[must_use]
pub fn str_hash(text: &str) -> i64 {
    if text.is_empty() {
        return 0;
    }
    let widest = text.chars().map(u32::from).max().unwrap_or(0);
    let mut bytes = Vec::with_capacity(text.len() * 4);
    for c in text.chars() {
        let code = u32::from(c);
        if widest <= 0xff {
            bytes.push(code.to_le_bytes()[0]);
        } else if widest <= 0xffff {
            bytes.extend_from_slice(&code.to_le_bytes()[..2]);
        } else {
            bytes.extend_from_slice(&code.to_le_bytes());
        }
    }
    let hash = i64::from_ne_bytes(siphash13(&bytes).to_ne_bytes());
    if hash == -1 { -2 } else { hash }
}

/// `hash(tuple)` of CPython 3.13 (`tuplehash` of `Objects/tupleobject.c`, the xxHash
/// scheme) over the hashes of the items.
#[must_use]
pub fn tuple_hash(lanes: &[i64]) -> i64 {
    const PRIME_1: u64 = 11_400_714_785_074_694_791;
    const PRIME_2: u64 = 14_029_467_366_897_019_727;
    const PRIME_5: u64 = 2_870_177_450_012_600_261;
    let mut acc = PRIME_5;
    for &lane in lanes {
        acc = acc.wrapping_add(lane.cast_unsigned().wrapping_mul(PRIME_2));
        acc = acc.rotate_left(31);
        acc = acc.wrapping_mul(PRIME_1);
    }
    acc = acc.wrapping_add((lanes.len() as u64) ^ (PRIME_5 ^ 3_527_539));
    if acc == u64::MAX {
        return 1_546_275_796;
    }
    acc.cast_signed()
}

#[cfg(test)]
mod tests {
    use super::str_hash;

    #[test]
    fn hashes_of_the_golden_case() {
        // coremodel/base/model_hash records these.
        assert_eq!(
            str_hash("0b7e5c2a-3f1d-4c8e-9a6b-1d2e3f405162"),
            -2_200_205_421_142_546_640
        );
        assert_eq!(str_hash(""), 0);
        assert_eq!(str_hash("a"), 4_644_417_185_603_328_019);
    }
}
