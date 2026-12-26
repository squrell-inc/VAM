//! The one place that locks and unlocks copies, so that the library behind it can be changed.
//!
//! A file is locked in the `age` v1 format for one X25519 key. VAM holds only the public half.

use std::fmt;
use std::io::{self, Read, Write};
use std::str::FromStr;

use age::secrecy::ExposeSecret;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

use super::{hex, unhex, CopyError};

/// What every recovery key begins with, in upper case.
pub const RECOVERY_KEY_PREFIX: &str = "AGE-SECRET-KEY-";

/// The recovery key: it opens every copy. VAM never holds one; the restore and tests do.
pub struct RecoveryKey(age::x25519::Identity);

impl fmt::Debug for RecoveryKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RecoveryKey(..)")
    }
}

impl RecoveryKey {
    /// Spaces and lower case are forgiven, because people type it. The answer never repeats it.
    pub fn parse(text: &str) -> Option<Self> {
        let text: String = text.split_whitespace().collect();
        age::x25519::Identity::from_str(&text.to_ascii_uppercase())
            .ok()
            .map(Self)
    }

    /// A new key from the operating system's random numbers.
    pub fn generate() -> Self {
        Self(age::x25519::Identity::generate())
    }

    pub fn text(&self) -> age::secrecy::SecretString {
        self.0.to_string()
    }

    #[cfg(test)]
    pub(super) fn text_for_tests(&self) -> String {
        self.text().expose_secret().to_string()
    }

    pub fn lock_key(&self) -> LockKey {
        LockKey(self.0.to_public())
    }

    /// Made from the secret half, so only who had the recovery key can have made it (DS-R609).
    pub fn check_code(&self) -> CheckCode {
        CheckCode(hmac(
            self.text().expose_secret().as_bytes(),
            &[b"vam-copies-check-1"],
        ))
    }
}

/// The public half: it locks and can't open.
#[derive(Clone)]
pub struct LockKey(age::x25519::Recipient);

impl LockKey {
    /// Only the exact text that `age` prints, `age1...`.
    pub fn parse(text: &str) -> Option<Self> {
        let key = age::x25519::Recipient::from_str(text).ok().map(Self)?;
        (key.to_string() == text).then_some(key)
    }

    /// The name of the secret that holds the check code of this key.
    pub fn check_code_name(&self) -> String {
        let sum = hex(&Sha256::digest(self.to_string().as_bytes()));
        format!("copies/check-{}", &sum[..16])
    }
}

impl fmt::Display for LockKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl fmt::Debug for LockKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl PartialEq for LockKey {
    fn eq(&self, other: &Self) -> bool {
        self.to_string() == other.to_string()
    }
}

/// Signs lists. Who has it can sign, and can't open.
#[derive(Clone, PartialEq, Eq)]
pub struct CheckCode([u8; 32]);

impl fmt::Debug for CheckCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CheckCode(..)")
    }
}

impl CheckCode {
    /// 64 lower-case hex characters.
    pub fn parse(text: &str) -> Option<Self> {
        unhex(text).map(Self)
    }

    /// The text that is stored as a secret.
    pub fn to_hex(&self) -> String {
        hex(&self.0)
    }

    /// What a row may keep to notice another code. It says nothing about the code.
    pub fn checksum(&self) -> String {
        hex(&Sha256::digest(self.0))
    }

    pub(super) fn sign(&self, parts: &[&[u8]]) -> [u8; 32] {
        hmac(&self.0, parts)
    }

    pub(super) fn signed(&self, parts: &[&[u8]], mac: &[u8]) -> bool {
        with_key(&self.0, parts).verify_slice(mac).is_ok()
    }
}

fn with_key(key: &[u8], parts: &[&[u8]]) -> Hmac<Sha256> {
    // Any length of key is fine for HMAC; the fallback is never used.
    let mut mac =
        Hmac::<Sha256>::new_from_slice(key).unwrap_or_else(|_| Hmac::new(&Default::default()));
    parts.iter().for_each(|part| mac.update(part));
    mac
}

fn hmac(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    with_key(key, parts).finalize().into_bytes().into()
}

/// Locks what is written. Without [`finish`](Self::finish) the file is cut, and nobody opens it.
pub struct LockWriter<W: Write>(age::stream::StreamWriter<W>);

impl<W: Write> LockWriter<W> {
    pub fn new(key: &LockKey, out: W) -> io::Result<Self> {
        let keys = std::iter::once(&key.0 as &dyn age::Recipient);
        age::Encryptor::with_recipients(keys)
            .map_err(io::Error::other)?
            .wrap_output(out)
            .map(Self)
    }

    pub fn finish(self) -> io::Result<W> {
        self.0.finish()
    }
}

impl<W: Write> Write for LockWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// Opens a locked file. Its content is checked as it is read; a cut or changed one ends in an error.
pub fn unlock<'k, R: Read + 'k>(
    key: &'k RecoveryKey,
    input: R,
) -> Result<impl Read + 'k, CopyError> {
    use age::DecryptError as E;
    let locked = age::Decryptor::new(input).map_err(|e| match e {
        E::Io(e) if e.kind() != io::ErrorKind::UnexpectedEof => CopyError::Io(e),
        _ => CopyError::Damaged("open a locked file"),
    })?;
    locked
        .decrypt(std::iter::once(&key.0 as &dyn age::Identity))
        .map_err(|e| match e {
            E::NoMatchingKeys => CopyError::WrongKey,
            E::Io(e) => CopyError::Io(e),
            _ => CopyError::Damaged("open a locked file"),
        })
}

/// Locks a small content in memory.
pub fn lock_bytes(key: &LockKey, content: &[u8]) -> io::Result<Vec<u8>> {
    let mut out = LockWriter::new(key, Vec::with_capacity(content.len() + 512))?;
    out.write_all(content)?;
    out.finish()
}
