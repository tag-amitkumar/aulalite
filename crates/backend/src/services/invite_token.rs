//! Invite tokens are session-minting bearers (see the token-accept design),
//! so only their SHA-256 hash is ever stored; lookups hash the presented
//! raw token and match on the hash.

use sha2::{Digest, Sha256};
use std::fmt::Write;

/// Lowercase SHA-256 hex of the raw token's UTF-8 bytes.
pub fn hash_invite_token(raw: &str) -> String {
    Sha256::digest(raw.as_bytes())
        .iter()
        .fold(String::with_capacity(64), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_is_stable_lowercase_hex() {
        let h = hash_invite_token("abc");
        assert_eq!(
            h,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(h.len(), 64);
        assert!(h.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
        assert_ne!(hash_invite_token("abc"), hash_invite_token("abd"));
    }
}
