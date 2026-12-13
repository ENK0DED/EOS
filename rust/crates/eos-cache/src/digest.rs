//! The digests of `core/cache.py`: `hashlib.sha256(...).hexdigest()` of the file keys.

use sha2::{Digest, Sha256};

/// `hashlib.sha256(data).hexdigest()`.
#[must_use]
pub fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
