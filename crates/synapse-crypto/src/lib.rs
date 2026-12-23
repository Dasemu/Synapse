//! The cryptographic primitives of Synapse, in one place: random keys, Argon2id key derivation
//! and XChaCha20-Poly1305 authenticated encryption. Used by the module host (`crypto`
//! permission) and by encrypted sync. Protocols (what is bound to what) live in the callers.

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::XChaCha20Poly1305;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use thiserror::Error;
pub use zeroize::Zeroizing;

pub const KEY_LEN: usize = 32;
pub const NONCE_LEN: usize = 24;
/// Bytes a ciphertext is longer than its plaintext (without the nonce).
pub const TAG_LEN: usize = 16;

/// Upper bounds for Argon2id parameters that come from outside (memory in KiB).
pub const MAX_KDF_MEMORY_KIB: u32 = 128 * 1024;
pub const MAX_KDF_ITERATIONS: u32 = 10;
pub const MAX_KDF_LANES: u32 = 4;

/// Zeroed when dropped.
pub type Key = Zeroizing<[u8; KEY_LEN]>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("Argon2 parameters out of range")]
    KdfParams,
    #[error("no randomness: {0}")]
    Random(String),
    #[error("cryptography failed: {0}")]
    Internal(String),
    /// Wrong key, or the data or its associated data were changed.
    #[error("decryption failed")]
    Decrypt,
}

pub type Result<T> = std::result::Result<T, Error>;

pub fn fill_random(buf: &mut [u8]) -> Result<()> {
    getrandom::fill(buf).map_err(|e| Error::Random(e.to_string()))
}

pub fn random_bytes(n: usize) -> Result<Vec<u8>> {
    let mut v = vec![0u8; n];
    fill_random(&mut v)?;
    Ok(v)
}

pub fn random_key() -> Result<Key> {
    let mut k = Zeroizing::new([0u8; KEY_LEN]);
    fill_random(k.as_mut())?;
    Ok(k)
}

/// Derives a key from a password with Argon2id. Refuses parameters above the `MAX_KDF_*`.
pub fn derive_key(
    password: &[u8],
    salt: &[u8],
    memory_kib: u32,
    iterations: u32,
    lanes: u32,
) -> Result<Key> {
    if memory_kib > MAX_KDF_MEMORY_KIB
        || iterations > MAX_KDF_ITERATIONS
        || lanes > MAX_KDF_LANES
        || !(8..=64).contains(&salt.len())
    {
        return Err(Error::KdfParams);
    }
    let params =
        Params::new(memory_kib, iterations, lanes, Some(KEY_LEN)).map_err(|_| Error::KdfParams)?;
    let mut key = Zeroizing::new([0u8; KEY_LEN]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password, salt, key.as_mut())
        .map_err(|e| Error::Internal(format!("Argon2: {e}")))?;
    Ok(key)
}

fn cipher(key: &[u8; KEY_LEN]) -> Result<XChaCha20Poly1305> {
    XChaCha20Poly1305::new_from_slice(key).map_err(|_| Error::Internal("bad key length".into()))
}

/// Encrypts with a fresh random nonce; returns `nonce || ciphertext`.
pub fn seal(key: &[u8; KEY_LEN], plaintext: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
    let mut nonce = [0u8; NONCE_LEN];
    fill_random(&mut nonce)?;
    let mut out = nonce.to_vec();
    out.extend(seal_with_nonce(key, &nonce, plaintext, aad)?);
    Ok(out)
}

/// Decrypts `nonce || ciphertext`; fails when the key, data or associated data is wrong.
pub fn open(key: &[u8; KEY_LEN], data: &[u8], aad: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    let (nonce, ct) = data
        .split_first_chunk::<NONCE_LEN>()
        .ok_or(Error::Decrypt)?;
    open_with_nonce(key, nonce, ct, aad)
}

/// Encrypts with a nonce chosen by the caller, which must never use it for two different
/// messages under the same key. Returns the ciphertext without the nonce.
pub fn seal_with_nonce(
    key: &[u8; KEY_LEN],
    nonce: &[u8; NONCE_LEN],
    plaintext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>> {
    let msg = Payload {
        msg: plaintext,
        aad,
    };
    cipher(key)?
        .encrypt(&(*nonce).into(), msg)
        .map_err(|_| Error::Internal("encryption failed".into()))
}

pub fn open_with_nonce(
    key: &[u8; KEY_LEN],
    nonce: &[u8; NONCE_LEN],
    ciphertext: &[u8],
    aad: &[u8],
) -> Result<Zeroizing<Vec<u8>>> {
    let msg = Payload {
        msg: ciphertext,
        aad,
    };
    cipher(key)?
        .decrypt(&(*nonce).into(), msg)
        .map(Zeroizing::new)
        .map_err(|_| Error::Decrypt)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        let s: String = s.split_whitespace().collect();
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    /// draft-irtf-cfrg-xchacha-03, A.3.1.
    #[test]
    fn xchacha20poly1305_vector() {
        let key: [u8; 32] = hex("808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f")
            .try_into()
            .unwrap();
        let nonce: [u8; 24] = hex("404142434445464748494a4b4c4d4e4f5051525354555657")
            .try_into()
            .unwrap();
        let aad = hex("50515253c0c1c2c3c4c5c6c7");
        let msg = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
        let expected = hex(
            "bd6d179d3e83d43b9576579493c0e939572a1700252bfaccbed2902c21396cbb
             731c7f1b0b4aa6440bf3a82f4eda7e39ae64c6708c54c216cb96b72e1213b452
             2f8c9ba40db5d945b11b69b982c1bb9e3f3fac2bc369488f76b2383565d3fff9
             21f9664c97637da9768812f615c68b13b52e
             c0875924c1c7987947deafd8780acf49",
        );
        let ct = seal_with_nonce(&key, &nonce, msg, &aad).unwrap();
        assert_eq!(ct, expected);
        assert_eq!(
            open_with_nonce(&key, &nonce, &ct, &aad).unwrap().as_slice(),
            msg
        );
    }

    #[test]
    fn round_trip_and_tampering() {
        let key = random_key().unwrap();
        let ct = seal(&key, b"hunter2", b"entry/1").unwrap();
        assert_eq!(open(&key, &ct, b"entry/1").unwrap().as_slice(), b"hunter2");
        assert!(open(&key, &ct, b"entry/2").is_err());
        assert!(open(&random_key().unwrap(), &ct, b"entry/1").is_err());
        for i in 0..ct.len() {
            let mut bad = ct.clone();
            bad[i] ^= 1;
            assert!(open(&key, &bad, b"entry/1").is_err(), "byte {i}");
        }
        assert!(open(&key, &ct[..NONCE_LEN - 1], b"entry/1").is_err());
        assert_ne!(ct, seal(&key, b"hunter2", b"entry/1").unwrap());
    }

    #[test]
    fn refuses_extreme_kdf_parameters() {
        let salt = b"saltsaltsalt";
        assert!(derive_key(b"p", salt, MAX_KDF_MEMORY_KIB + 1, 1, 1).is_err());
        assert!(derive_key(b"p", salt, 1024, MAX_KDF_ITERATIONS + 1, 1).is_err());
        assert!(derive_key(b"p", salt, 1024, 1, MAX_KDF_LANES + 1).is_err());
        assert!(derive_key(b"p", b"short", 1024, 1, 1).is_err());
        assert_ne!(
            derive_key(b"p", salt, 1024, 1, 1).unwrap(),
            derive_key(b"q", salt, 1024, 1, 1).unwrap()
        );
    }
}
