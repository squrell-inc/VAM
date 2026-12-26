//! The recovery key of the copies: made here, shown once on the terminal, and never sent or
//! written anywhere (docs: storage/copies-elsewhere). VAM gets the public half and a check code
//! that only who had the key can have made.

use age::secrecy::{ExposeSecret, SecretString};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

/// What the check code is an HMAC over. The same text as in `vam_storage::copy_format`.
const CHECK_CODE_OF: &[u8] = b"vam-copies-check-1";
/// How many characters are asked for, from the end and from the middle.
const ASKED: usize = 6;
/// How many characters before the middle ones are shown, so that people find them.
const SHOWN_BEFORE: usize = 5;

/// A recovery key. Its `Debug` never shows it.
pub struct RecoveryKey {
    text: SecretString,
    public: String,
}

impl std::fmt::Debug for RecoveryKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RecoveryKey({})", self.public)
    }
}

impl RecoveryKey {
    /// A new key from the operating system's random numbers.
    pub fn generate() -> Self {
        Self::of(&age::x25519::Identity::generate())
    }

    fn of(identity: &age::x25519::Identity) -> Self {
        Self {
            text: identity.to_string(),
            public: identity.to_public().to_string(),
        }
    }

    /// The key itself. Only for the terminal.
    pub fn text(&self) -> &str {
        self.text.expose_secret()
    }

    /// The public half, `age1...`. It locks and can't open.
    pub fn public(&self) -> &str {
        &self.public
    }

    /// The name under which VAM looks for the check code of this key.
    pub fn secret_name(&self) -> String {
        let sum = hex(&Sha256::digest(self.public.as_bytes()));
        format!("copies/check-{}", &sum[..16])
    }

    /// What is stored under that name: the public key and the check code.
    pub fn secret_value(&self) -> String {
        // Any length of key is fine for HMAC; the fallback is never used.
        let mut mac = Hmac::<Sha256>::new_from_slice(self.text().as_bytes())
            .unwrap_or_else(|_| Hmac::new(&Default::default()));
        mac.update(CHECK_CODE_OF);
        format!("{}:{}", self.public, hex(&mac.finalize().into_bytes()))
    }

    pub fn is_end(&self, answer: &str) -> bool {
        let text = self.text();
        same(answer, &text[text.len().saturating_sub(ASKED)..])
    }

    /// The characters that come just before the ones asked for from the middle.
    pub fn before_middle(&self) -> &str {
        let at = self.middle();
        &self.text()[at - SHOWN_BEFORE..at]
    }

    pub fn is_middle(&self, answer: &str) -> bool {
        let at = self.middle();
        same(answer, &self.text()[at..at + ASKED])
    }

    /// Where the middle ones begin. What comes before them is nowhere else in the key.
    fn middle(&self) -> usize {
        let text = self.text();
        let half = text.len() / 2;
        let found_once = |at: &usize| text.matches(&text[at - SHOWN_BEFORE..*at]).count() == 1;
        (half..text.len() - 2 * ASKED)
            .find(found_once)
            .unwrap_or(half)
    }
}

/// People may type it in lower case or with spaces.
fn same(answer: &str, part: &str) -> bool {
    let answer: String = answer.split_whitespace().collect();
    answer.eq_ignore_ascii_case(part)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests;
