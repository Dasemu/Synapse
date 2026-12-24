//! End-to-end encryption of a synced graph (`docs/sync.md`, "Encrypted graphs").
//!
//! A random 256-bit **data key** encrypts everything; the server only stores it wrapped by a
//! key derived from the passphrase (the [`Keyset`]). Subkeys for each purpose are derived from
//! the data key with blake3's key derivation mode, and everything encrypted is bound to its
//! kind, graph and identity through the associated data.

use crate::error::{Error, Result};
use crate::protocol::is_valid_graph_id;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::Path;
use synapse_core::Op;
use synapse_crypto::{
    KEY_LEN, Key, MAX_KDF_ITERATIONS, MAX_KDF_LANES, MAX_KDF_MEMORY_KIB, NONCE_LEN, TAG_LEN,
    Zeroizing, derive_key, open, open_with_nonce, random_bytes, random_key, seal, seal_with_nonce,
};
use unicode_normalization::UnicodeNormalization;

/// Version of the whole scheme (key derivation, associated data, blob format).
pub const ENCRYPTION_VERSION: u32 = 1;
/// The server holds everything needed to guess the passphrase offline, so it cannot be short.
pub const MIN_PASSPHRASE_CHARS: usize = 12;

const KDF_MEMORY_KIB: u32 = 64 * 1024;
const KDF_ITERATIONS: u32 = 3;
const KDF_LANES: u32 = 1;
/// Weaker parameters are never created by this client.
const MIN_KDF_MEMORY_KIB: u32 = 19 * 1024;
const MIN_KDF_ITERATIONS: u32 = 2;
const SALT_LEN: usize = 16;
const WRAPPED_LEN: usize = NONCE_LEN + KEY_LEN + TAG_LEN;

/// Ops are padded to a multiple of this, so their exact length is not visible.
const OP_PADDING: usize = 256;
/// Plaintext bytes per chunk of an encrypted blob.
const BLOB_CHUNK: usize = 64 * 1024;
const MIN_BLOB_SIZE: u64 = 1024;
const BLOB_HEADER: u64 = 8;

/// Argon2id parameters of a wrapped data key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kdf {
    pub memory_kib: u32,
    pub iterations: u32,
    pub lanes: u32,
    /// Base64.
    pub salt: String,
}

/// What the server stores about the key of an encrypted graph. Useless without the passphrase.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keyset {
    pub version: u32,
    /// Fingerprint of the data key. Never changes for a graph.
    pub key_id: String,
    pub kdf: Kdf,
    /// The data key, encrypted with the passphrase key (base64).
    pub wrapped_key: String,
}

impl Keyset {
    /// Structure and limits, checked by both sides: neither trusts what the other sends.
    pub fn validate(&self) -> std::result::Result<(), String> {
        if self.version != ENCRYPTION_VERSION {
            return Err(format!(
                "encryption version {} is not supported (this is version {ENCRYPTION_VERSION})",
                self.version
            ));
        }
        if self.key_id.len() != 32 || !self.key_id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("malformed key id".into());
        }
        let k = &self.kdf;
        if !(MIN_KDF_MEMORY_KIB..=MAX_KDF_MEMORY_KIB).contains(&k.memory_kib)
            || !(MIN_KDF_ITERATIONS..=MAX_KDF_ITERATIONS).contains(&k.iterations)
            || !(1..=MAX_KDF_LANES).contains(&k.lanes)
        {
            return Err("key derivation parameters out of range".into());
        }
        // Checked before decoding: 4 characters encode 3 bytes.
        let has_len = |s: &str, n: usize| {
            s.len() == n.div_ceil(3) * 4 && BASE64.decode(s).is_ok_and(|v| v.len() == n)
        };
        if !has_len(&k.salt, SALT_LEN) || !has_len(&self.wrapped_key, WRAPPED_LEN) {
            return Err("malformed wrapped key".into());
        }
        Ok(())
    }
}

/// The unlocked data key of one encrypted graph. Keys are zeroed on drop and never printed.
#[derive(Clone)]
pub struct GraphKey {
    graph_id: String,
    key_id: String,
    data_key: Key,
    op_key: Key,
    op_nonce_key: Key,
    blob_key: Key,
    blob_id_key: Key,
}

impl std::fmt::Debug for GraphKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GraphKey")
            .field("graph_id", &self.graph_id)
            .field("key_id", &self.key_id)
            .finish_non_exhaustive()
    }
}

fn subkey(data_key: &Key, purpose: &str) -> Key {
    let context = format!("synapse 2026-12-22 encrypted sync v1 {purpose}");
    Zeroizing::new(blake3::derive_key(&context, data_key.as_slice()))
}

/// Associated data: what is encrypted, where and which one. The graph id has no NUL and `item`
/// comes last, so two different triples never give the same bytes.
fn aad(kind: &str, graph_id: &str, item: &str) -> Vec<u8> {
    format!("synapse-sync/1\0{kind}\0{graph_id}\0{item}").into_bytes()
}

impl GraphKey {
    fn new(graph_id: &str, data_key: Key) -> Result<Self> {
        if !is_valid_graph_id(graph_id) {
            return Err(Error::Protocol(format!("invalid graph id {graph_id:?}")));
        }
        let id = subkey(&data_key, "key id");
        Ok(Self {
            graph_id: graph_id.to_string(),
            key_id: hex(&id[..16]),
            op_key: subkey(&data_key, "op encryption"),
            op_nonce_key: subkey(&data_key, "op nonce"),
            blob_key: subkey(&data_key, "blob encryption"),
            blob_id_key: subkey(&data_key, "blob id"),
            data_key,
        })
    }

    /// A new random data key.
    pub fn generate(graph_id: &str) -> Result<Self> {
        Self::new(graph_id, random_key()?)
    }

    pub fn graph_id(&self) -> &str {
        &self.graph_id
    }

    /// Public fingerprint: tells keys apart, reveals nothing about them.
    pub fn key_id(&self) -> &str {
        &self.key_id
    }

    // ------------------------------------------------------ recovery key

    /// The data key as text with a checksum: the **recovery key** the user can keep, and what
    /// the device stores in its keystore.
    pub fn to_recovery_key(&self) -> Zeroizing<String> {
        let mut bytes = Zeroizing::new(self.data_key.to_vec());
        bytes.extend(checksum(&self.data_key));
        let digits = Zeroizing::new(hex(&bytes));
        let mut out = Zeroizing::new(String::with_capacity(digits.len() + 8));
        for (i, c) in digits.chars().enumerate() {
            if i > 0 && i % 8 == 0 {
                out.push('-');
            }
            out.push(c);
        }
        out
    }

    /// `None` if `text` is not a recovery key (or has a typo).
    pub fn from_recovery_key(graph_id: &str, text: &str) -> Option<Self> {
        let mut digits = Zeroizing::new(Vec::with_capacity(2 * (KEY_LEN + 4)));
        for c in text.chars().filter(|c| !c.is_whitespace() && *c != '-') {
            digits.push(c.to_digit(16)? as u8);
            if digits.len() > 2 * (KEY_LEN + 4) {
                return None;
            }
        }
        if digits.len() != 2 * (KEY_LEN + 4) {
            return None;
        }
        let mut data_key: Key = Zeroizing::new([0; KEY_LEN]);
        let mut sum = [0u8; 4];
        for (i, [high, low]) in digits.as_chunks::<2>().0.iter().enumerate() {
            let byte = high << 4 | low;
            match i.checked_sub(KEY_LEN) {
                None => data_key[i] = byte,
                Some(j) => sum[j] = byte,
            }
        }
        (sum == checksum(&data_key))
            .then(|| Self::new(graph_id, data_key).ok())
            .flatten()
    }

    // -------------------------------------------------------- passphrase

    fn keyset_aad(&self) -> Vec<u8> {
        aad("keyset", &self.graph_id, &self.key_id)
    }

    /// Wraps the data key with a passphrase. Slow and memory-hungry on purpose.
    pub fn wrap(&self, passphrase: &str) -> Result<Keyset> {
        let passphrase = normalized(passphrase);
        if passphrase.chars().count() < MIN_PASSPHRASE_CHARS {
            return Err(Error::Encryption(format!(
                "the passphrase must have at least {MIN_PASSPHRASE_CHARS} characters"
            )));
        }
        let salt = random_bytes(SALT_LEN)?;
        let kek = derive_key(
            passphrase.as_bytes(),
            &salt,
            KDF_MEMORY_KIB,
            KDF_ITERATIONS,
            KDF_LANES,
        )?;
        Ok(Keyset {
            version: ENCRYPTION_VERSION,
            key_id: self.key_id.clone(),
            kdf: Kdf {
                memory_kib: KDF_MEMORY_KIB,
                iterations: KDF_ITERATIONS,
                lanes: KDF_LANES,
                salt: BASE64.encode(&salt),
            },
            wrapped_key: BASE64.encode(seal(&kek, self.data_key.as_slice(), &self.keyset_aad())?),
        })
    }

    /// Opens a keyset with the passphrase or, instead of it, the recovery key.
    pub fn unlock(graph_id: &str, keyset: &Keyset, secret: &str) -> Result<Self> {
        keyset
            .validate()
            .map_err(|e| Error::Encryption(format!("the server sent a bad key: {e}")))?;
        if let Some(key) = Self::from_recovery_key(graph_id, secret) {
            return if key.key_id == keyset.key_id {
                Ok(key)
            } else {
                Err(Error::Encryption(
                    "this recovery key belongs to another graph".into(),
                ))
            };
        }
        let bad = |_| Error::Encryption("the server sent a bad key".into());
        let salt = BASE64.decode(&keyset.kdf.salt).map_err(bad)?;
        let wrapped = BASE64.decode(&keyset.wrapped_key).map_err(bad)?;
        let kdf = &keyset.kdf;
        let kek = derive_key(
            normalized(secret).as_bytes(),
            &salt,
            kdf.memory_kib,
            kdf.iterations,
            kdf.lanes,
        )?;
        let plain = open(&kek, &wrapped, &aad("keyset", graph_id, &keyset.key_id))
            .map_err(|_| Error::WrongPassphrase)?;
        let mut data_key: Key = Zeroizing::new([0; KEY_LEN]);
        if plain.len() != KEY_LEN {
            return Err(Error::WrongPassphrase);
        }
        data_key.copy_from_slice(&plain);
        let key = Self::new(graph_id, data_key)?;
        if key.key_id != keyset.key_id {
            return Err(Error::Encryption(
                "the server sent a key with a wrong id".into(),
            ));
        }
        Ok(key)
    }

    // --------------------------------------------------------------- ops

    /// Encrypts an op. The nonce is a keyed hash of everything that goes in, so the same op
    /// always gives the same bytes (the server drops repeated pushes) and different ops never
    /// share a nonce.
    pub fn seal_op(&self, hlc: &str, op: &Op) -> Result<Vec<u8>> {
        let aad = aad("op", &self.graph_id, hlc);
        let mut plain = serde_json::to_vec(op).map_err(synapse_core::Error::from)?;
        // JSON ignores trailing spaces.
        plain.resize(plain.len().next_multiple_of(OP_PADDING), b' ');
        let mut mac = blake3::Hasher::new_keyed(&self.op_nonce_key);
        mac.update(&(aad.len() as u64).to_be_bytes());
        mac.update(&aad);
        mac.update(&plain);
        let mut nonce = [0u8; NONCE_LEN];
        nonce.copy_from_slice(&mac.finalize().as_bytes()[..NONCE_LEN]);
        let mut out = nonce.to_vec();
        out.extend(seal_with_nonce(&self.op_key, &nonce, &plain, &aad)?);
        Ok(out)
    }

    /// Fails unless `data` is exactly what a device with this key sealed for this graph and HLC.
    pub fn open_op(&self, hlc: &str, data: &[u8]) -> Result<Op> {
        let plain = open(&self.op_key, data, &aad("op", &self.graph_id, hlc))?;
        Ok(serde_json::from_slice(&plain).map_err(synapse_core::Error::from)?)
    }

    // ------------------------------------------------------------- blobs

    /// Name of a blob on the server. `hash` is the blake3 of its content, which the server
    /// must not see: it would reveal known files.
    pub fn blob_id(&self, hash: &str) -> String {
        blake3::keyed_hash(&self.blob_id_key, hash.as_bytes())
            .to_hex()
            .to_string()
    }

    fn blob_cipher(&self, hash: &str) -> (Key, Vec<u8>) {
        // One key per content, so chunk numbers can be the nonces and an interrupted upload
        // can be resumed: encrypting the same blob again gives the same bytes.
        let key = blake3::keyed_hash(&self.blob_key, hash.as_bytes());
        (
            Zeroizing::new(*key.as_bytes()),
            aad("blob", &self.graph_id, &self.blob_id(hash)),
        )
    }

    /// Encrypts the file `src`, whose blake3 is `hash`, into `dest`. Returns the blake3 of the
    /// encrypted file, or `None` (and no file) if the content of `src` does not match `hash`.
    ///
    /// Format: chunks of [`BLOB_CHUNK`] bytes, each sealed with its number and whether it is
    /// the last one as nonce, of `content length (u64) || content || zeros up to the padded
    /// size`.
    pub fn encrypt_blob(&self, hash: &str, src: &Path, dest: &Path) -> Result<Option<String>> {
        let file = File::open(src)?;
        let size = file.metadata()?.len();
        let total = padded_size(size + BLOB_HEADER);
        let mut content = HashingReader::new(BufReader::new(file).take(size));
        let mut out = HashingWriter::new(BufWriter::new(File::create(dest)?));
        let written = (|| -> Result<()> {
            let header = size.to_be_bytes();
            let mut plain = (&header[..])
                .chain(&mut content)
                .chain(io::repeat(0))
                .take(total);
            let (key, aad) = self.blob_cipher(hash);
            let chunks = total.div_ceil(BLOB_CHUNK as u64);
            let mut buf = Vec::with_capacity(BLOB_CHUNK);
            for i in 0..chunks {
                buf.clear();
                (&mut plain).take(BLOB_CHUNK as u64).read_to_end(&mut buf)?;
                let nonce = chunk_nonce(i, i + 1 == chunks);
                out.write_all(&seal_with_nonce(&key, &nonce, &buf, &aad)?)?;
            }
            out.flush()?;
            Ok(())
        })();
        // Nothing leaves this function unless the content is the one the key was derived from:
        // sealing another content with the same key and nonces would reveal both.
        if written.is_err() || content.digest() != hash {
            drop(out);
            let _ = std::fs::remove_file(dest);
            return written.map(|()| None);
        }
        Ok(Some(out.digest()))
    }

    /// Decrypts the file `src` into `dest` and checks that the content hashes to `hash`.
    /// `dest` is only left behind if everything is right.
    pub fn decrypt_blob(&self, hash: &str, src: &Path, dest: &Path) -> Result<()> {
        let done = self.decrypt_blob_to(hash, src, dest);
        if done.is_err() {
            let _ = std::fs::remove_file(dest);
        }
        done
    }

    fn decrypt_blob_to(&self, hash: &str, src: &Path, dest: &Path) -> Result<()> {
        const SEALED: u64 = (BLOB_CHUNK + TAG_LEN) as u64;
        let bad = || Error::Protocol("an encrypted file was damaged or changed".into());
        let file = File::open(src)?;
        let chunks = file.metadata()?.len().div_ceil(SEALED);
        let mut src = BufReader::new(file);
        let mut out = HashingWriter::new(BufWriter::new(File::create(dest)?));
        let (key, aad) = self.blob_cipher(hash);
        let mut left = None;
        let mut buf = Vec::with_capacity(SEALED as usize);
        for i in 0..chunks {
            buf.clear();
            (&mut src).take(SEALED).read_to_end(&mut buf)?;
            let nonce = chunk_nonce(i, i + 1 == chunks);
            let plain = open_with_nonce(&key, &nonce, &buf, &aad).map_err(|_| bad())?;
            let mut content = plain.as_slice();
            if i == 0 {
                let (size, rest) = content.split_first_chunk().ok_or_else(bad)?;
                left = Some(u64::from_be_bytes(*size));
                content = rest;
            }
            let left = left.as_mut().ok_or_else(bad)?;
            let n = (*left).min(content.len() as u64);
            out.write_all(&content[..n as usize])?;
            *left -= n;
        }
        out.flush()?;
        if left != Some(0) || out.digest() != hash {
            return Err(bad());
        }
        Ok(())
    }
}

/// The bytes a passphrase stands for: without spaces around it (phone keyboards add them) and in
/// Unicode's NFC, because some keyboards type "ñ" as one character and others as two. Part of
/// the format: changing it locks people out.
fn normalized(passphrase: &str) -> Zeroizing<String> {
    // Room for the longest result, so that no copy is left behind by growing.
    let mut out = Zeroizing::new(String::with_capacity(passphrase.len() * 3));
    out.extend(passphrase.trim().nfc());
    out
}

fn checksum(data_key: &Key) -> [u8; 4] {
    let sum = subkey(data_key, "recovery key checksum");
    [sum[0], sum[1], sum[2], sum[3]]
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

fn chunk_nonce(index: u64, last: bool) -> [u8; NONCE_LEN] {
    let mut nonce = [0u8; NONCE_LEN];
    nonce[..8].copy_from_slice(&index.to_be_bytes());
    nonce[8] = last.into();
    nonce
}

/// Padmé (Nikitin et al., PETS 2019): at most 12 % larger, and only the order of magnitude and
/// a few more bits of the size stay visible, so a known file cannot be told by its exact size.
fn padded_size(n: u64) -> u64 {
    let n = n.max(MIN_BLOB_SIZE);
    let exponent = n.ilog2();
    let kept_bits = exponent.ilog2() + 1;
    n.next_multiple_of(1 << (exponent - kept_bits))
}

/// Size of an encrypted blob whose content has `size` bytes.
pub(crate) fn encrypted_size(size: u64) -> u64 {
    // The size comes from an op: another device may have written anything there.
    let total = padded_size(size.min(1 << 60) + BLOB_HEADER);
    total + total.div_ceil(BLOB_CHUNK as u64) * TAG_LEN as u64
}

struct HashingReader<R> {
    inner: R,
    hasher: blake3::Hasher,
}

impl<R> HashingReader<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            hasher: blake3::Hasher::new(),
        }
    }
    fn digest(&self) -> String {
        self.hasher.finalize().to_hex().to_string()
    }
}

impl<R: Read> Read for HashingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.hasher.update(&buf[..n]);
        Ok(n)
    }
}

struct HashingWriter<W> {
    inner: W,
    hasher: blake3::Hasher,
}

impl<W> HashingWriter<W> {
    fn new(inner: W) -> Self {
        Self {
            inner,
            hasher: blake3::Hasher::new(),
        }
    }
    fn digest(&self) -> String {
        self.hasher.finalize().to_hex().to_string()
    }
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use synapse_core::{Asset, new_id};

    const HLC: &str = "0000000001000-00000-abc";
    const PASSPHRASE: &str = "correct horse battery";

    /// A fixed key, so that the format can be pinned.
    fn fixed_key(graph: &str) -> GraphKey {
        GraphKey::new(graph, Zeroizing::new([7; KEY_LEN])).unwrap()
    }

    fn op(text: &str) -> Op {
        Op::SetAlias {
            alias: text.into(),
            page: None,
        }
    }

    /// Existing graphs must stay readable: if this fails, the format changed and
    /// `ENCRYPTION_VERSION` has to go up.
    #[test]
    fn a_passphrase_opens_the_graph_however_the_keyboard_composes_it() {
        let (composed, decomposed) = ("contrase\u{f1}a muy larga", "contrasen\u{303}a muy larga");
        for (set, typed) in [(composed, decomposed), (decomposed, composed)] {
            let key = GraphKey::generate("g").unwrap();
            let keyset = key.wrap(set).unwrap();
            let opened = GraphKey::unlock("g", &keyset, typed).unwrap();
            assert_eq!(opened.key_id(), key.key_id());
        }
        // Counted as the user sees it: 11 characters, however they are encoded.
        let key = GraphKey::generate("g").unwrap();
        assert!(key.wrap(&"n\u{303}".repeat(11)).is_err());
    }

    #[test]
    fn format_is_stable() {
        let k = fixed_key("main");
        let sealed = k.seal_op(HLC, &op("x")).unwrap();
        let blob = k.blob_id(&"a".repeat(64));
        let dir = tempfile::tempdir().unwrap();
        let (src, dest) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::write(&src, b"hello").unwrap();
        let hash = blake3::hash(b"hello").to_hex().to_string();
        let digest = k.encrypt_blob(&hash, &src, &dest).unwrap().unwrap();
        assert_eq!(
            [
                k.key_id(),
                &k.to_recovery_key()[72..],
                blake3::hash(&sealed).to_hex().as_str(),
                &blob,
                &digest,
            ],
            PINNED
        );
    }
    const PINNED: [&str; 5] = [
        "13dc112833dfeb4b067336ca1e7fe8da",
        "9be45747",
        "cd763b7942e519b24d5131fc12c9020edda4ef589b3c640524c274ddcaa6e3d9",
        "38b79341d98735feafcb89600034174c9f6054da992992f820af97a49fda3c16",
        "bd82b5838233525cb6916cf451b3107111fe89a53dfb7f88354a0b6b4fb9d699",
    ];

    #[test]
    fn passphrase_and_recovery_key_unlock() {
        let k = GraphKey::generate("main").unwrap();
        let ks = k.wrap(PASSPHRASE).unwrap();
        ks.validate().unwrap();
        let same = GraphKey::unlock("main", &ks, PASSPHRASE).unwrap();
        assert_eq!(same.data_key, k.data_key);
        assert!(matches!(
            GraphKey::unlock("main", &ks, "wrong horse battery"),
            Err(Error::WrongPassphrase)
        ));
        assert!(GraphKey::unlock("main", &ks, &format!("{PASSPHRASE} ")).is_ok());
        // A keyset copied to another graph, or with another id, does not open.
        assert!(GraphKey::unlock("other", &ks, PASSPHRASE).is_err());
        let mut relabelled = ks.clone();
        relabelled.key_id = "0".repeat(32);
        assert!(GraphKey::unlock("main", &relabelled, PASSPHRASE).is_err());

        let recovery = k.to_recovery_key();
        let typed = format!(" {} ", recovery.to_uppercase().replace('-', " "));
        let same = GraphKey::unlock("main", &ks, &typed).unwrap();
        assert_eq!(same.data_key, k.data_key);
        let foreign = GraphKey::generate("main").unwrap().to_recovery_key();
        assert!(GraphKey::unlock("main", &ks, &foreign).is_err());
        let typo = if recovery.starts_with('0') { "1" } else { "0" };
        let typo = format!("{typo}{}", &recovery[1..]);
        assert!(GraphKey::from_recovery_key("main", &typo).is_none());

        // Changing the passphrase keeps the data key.
        let changed = k.wrap("another passphrase").unwrap();
        assert_eq!(changed.key_id, ks.key_id);
        assert!(GraphKey::unlock("main", &changed, PASSPHRASE).is_err());
        assert!(GraphKey::unlock("main", &changed, "another passphrase").is_ok());
        assert!(k.wrap("too short").is_err());
    }

    #[test]
    fn hostile_keysets_are_refused_before_any_work() {
        let good = GraphKey::generate("main")
            .unwrap()
            .wrap(PASSPHRASE)
            .unwrap();
        let refused = |change: &dyn Fn(&mut Keyset)| {
            let mut ks = good.clone();
            change(&mut ks);
            assert!(ks.validate().is_err(), "{ks:?}");
            assert!(matches!(
                GraphKey::unlock("main", &ks, PASSPHRASE),
                Err(Error::Encryption(_))
            ));
        };
        refused(&|k| k.kdf.memory_kib = u32::MAX);
        refused(&|k| k.kdf.memory_kib = 8);
        refused(&|k| k.kdf.iterations = 1000);
        refused(&|k| k.kdf.iterations = 1);
        refused(&|k| k.kdf.lanes = 0);
        refused(&|k| k.kdf.lanes = 100);
        refused(&|k| k.kdf.salt = String::new());
        refused(&|k| k.wrapped_key = "A".repeat(1 << 20));
        refused(&|k| k.version = 2);
        refused(&|k| k.key_id = "x".into());
    }

    #[test]
    fn debug_output_has_no_key_material() {
        let k = fixed_key("main");
        let shown = format!("{k:?}");
        assert!(shown.contains(k.key_id()));
        assert!(
            !shown.contains("7, 7") && !shown.contains("0707"),
            "{shown}"
        );
    }

    #[test]
    fn ops_are_bound_to_their_place() {
        let k = GraphKey::generate("main").unwrap();
        let sealed = k.seal_op(HLC, &op("secret title")).unwrap();
        assert_eq!(k.open_op(HLC, &sealed).unwrap(), op("secret title"));
        // Another HLC, graph or key.
        assert!(k.open_op("0000000001000-00001-abc", &sealed).is_err());
        assert!(k.open_op("0000000001000-00000-abd", &sealed).is_err());
        let other_graph = GraphKey::new("other", k.data_key.clone()).unwrap();
        assert!(other_graph.open_op(HLC, &sealed).is_err());
        let other_key = GraphKey::generate("main").unwrap();
        assert!(other_key.open_op(HLC, &sealed).is_err());
        for i in [0, NONCE_LEN, sealed.len() - 1] {
            let mut bad = sealed.clone();
            bad[i] ^= 1;
            assert!(k.open_op(HLC, &bad).is_err());
        }
        assert!(k.open_op(HLC, b"").is_err());
        // Plaintext is not accepted as an op.
        let plain = serde_json::to_vec(&op("x")).unwrap();
        assert!(k.open_op(HLC, &plain).is_err());
    }

    #[test]
    fn sealing_is_repeatable_and_hides_the_length() {
        let k = GraphKey::generate("main").unwrap();
        let a = k.seal_op(HLC, &op("a")).unwrap();
        assert_eq!(a, k.seal_op(HLC, &op("a")).unwrap());
        let b = k.seal_op(HLC, &op("bbbbbbbbbbbbbbbb")).unwrap();
        assert_eq!(a.len(), b.len());
        assert_ne!(a[..NONCE_LEN], b[..NONCE_LEN]);
        let later = k.seal_op("0000000001001-00000-abc", &op("a")).unwrap();
        assert_ne!(a[..NONCE_LEN], later[..NONCE_LEN]);
    }

    struct Files {
        dir: tempfile::TempDir,
    }
    impl Files {
        fn path(&self, name: &str) -> std::path::PathBuf {
            self.dir.path().join(name)
        }
    }

    #[test]
    fn blobs_round_trip_and_detect_changes() {
        let k = GraphKey::generate("main").unwrap();
        let f = Files {
            dir: tempfile::tempdir().unwrap(),
        };
        let (src, enc, dec) = (f.path("src"), f.path("enc"), f.path("dec"));
        for size in [0, 1, 1016, 1017, 65_528, 65_529, 131_072, 300_001] {
            let data: Vec<u8> = (0..size as u32).map(|i| (i % 251) as u8).collect();
            let hash = blake3::hash(&data).to_hex().to_string();
            std::fs::write(&src, &data).unwrap();
            let digest = k.encrypt_blob(&hash, &src, &enc).unwrap().unwrap();
            let sealed = std::fs::read(&enc).unwrap();
            assert_eq!(digest, blake3::hash(&sealed).to_hex().to_string());
            assert_eq!(sealed.len() as u64, encrypted_size(size));
            k.decrypt_blob(&hash, &enc, &dec).unwrap();
            assert_eq!(std::fs::read(&dec).unwrap(), data);
            // The same bytes again: an upload can be resumed.
            assert_eq!(k.encrypt_blob(&hash, &src, &enc).unwrap(), Some(digest));

            const SEALED: usize = BLOB_CHUNK + TAG_LEN;
            let mut variants = vec![Vec::new(), [&sealed[..], b"x"].concat()];
            for i in [0, sealed.len() / 2, sealed.len() - 1] {
                let mut bad = sealed.clone();
                bad[i] ^= 1;
                variants.push(bad);
            }
            variants.push(sealed[..sealed.len() - 1].to_vec());
            if sealed.len() > SEALED {
                // Cut at a chunk boundary, and chunks in another order.
                variants.push(sealed[..SEALED].to_vec());
                variants.push(sealed[SEALED..].to_vec());
            }
            for (i, bad) in variants.iter().enumerate() {
                std::fs::write(&enc, bad).unwrap();
                assert!(k.decrypt_blob(&hash, &enc, &dec).is_err(), "{size} #{i}");
                assert!(!dec.exists());
            }
        }
    }

    #[test]
    fn a_blob_cannot_stand_in_for_another() {
        let k = GraphKey::generate("main").unwrap();
        let f = Files {
            dir: tempfile::tempdir().unwrap(),
        };
        let (src, enc, dec) = (f.path("src"), f.path("enc"), f.path("dec"));
        std::fs::write(&src, b"one").unwrap();
        let one = blake3::hash(b"one").to_hex().to_string();
        let two = blake3::hash(b"two").to_hex().to_string();
        k.encrypt_blob(&one, &src, &enc).unwrap().unwrap();
        assert!(k.decrypt_blob(&two, &enc, &dec).is_err());
        assert_ne!(k.blob_id(&one), one);
        assert_ne!(k.blob_id(&one), k.blob_id(&two));
        let other = GraphKey::generate("main").unwrap();
        assert_ne!(k.blob_id(&one), other.blob_id(&one));
        assert!(other.decrypt_blob(&one, &enc, &dec).is_err());
        // Content that is not what the store says is never sealed.
        assert_eq!(k.encrypt_blob(&two, &src, &enc).unwrap(), None);
        assert!(!enc.exists());
    }

    #[test]
    fn padding_is_bounded() {
        for n in [1, 1024, 1025, 4097, 1_000_000, 123_456_789, u32::MAX as u64] {
            let p = padded_size(n);
            assert!(p >= n && p as f64 <= (n.max(1024) as f64) * 1.12, "{n} {p}");
        }
        assert_eq!(padded_size(1_000_001), padded_size(1_010_000));
    }

    #[test]
    fn every_op_kind_survives() {
        let k = GraphKey::generate("main").unwrap();
        let asset = Asset {
            hash: "a".repeat(64),
            size: 3,
            mime: None,
            original_name: Some("tax return.pdf".into()),
            created_at: 5,
        };
        for op in [
            Op::PutAsset { asset },
            Op::DeleteBlock { id: new_id() },
            Op::PutModuleData {
                module: "m".into(),
                key: "k".into(),
                value: Some("ñ \u{1F510}".into()),
            },
        ] {
            let sealed = k.seal_op(HLC, &op).unwrap();
            assert_eq!(k.open_op(HLC, &sealed).unwrap(), op);
        }
    }
}
