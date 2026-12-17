//! SHA-256 of file contents, backed by the embedded Velum core (`src/velum/crypto.rs`).

pub use crate::velum::crypto::sha256_hex;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_sha() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}
