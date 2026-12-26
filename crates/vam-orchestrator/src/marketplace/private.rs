//! Private marketplaces (design/private-marketplaces.md, PM1): a repo on github.com that VAM reads
//! with an access key an admin pasted. "Private" means that VAM holds a key for the marketplace.
//!
//! The key is stored locked with the vault's master key in `node_marketplace_keys` and nowhere else.
//! It is opened in one place, [`super::fetch::Fetcher`]'s start of a Git process that reads the
//! network, and given to Git only through that process's environment.

use base64::Engine;
use secrecy::{ExposeSecret, SecretString};

use super::fetch::FetchError;
use crate::error::OrchestratorError;
use crate::secrets::ValueLock;
use crate::workflow::SqliteWorkflowStore;

/// `on` allows private marketplaces on this node; `off`, not set or empty doesn't.
pub const ENV_PRIVATE: &str = "VAMD_PRIVATE_MARKETPLACES";
/// The one host a key is sent to.
pub const PRIVATE_HOST: &str = "github.com";
const KEY_PREFIX: &str = "github_pat_";
const MAX_KEY_REST: usize = 244;

pub const OFF: &str = "Private marketplaces are off on this node.";
pub const NOT_FOR_SQURELL: &str = "The Squrell marketplace can't have an access key.";
const WRONG_HOST: &str = "only a repo on github.com can be private";
const WRONG_KIND: &str = "must be a fine-grained GitHub key, which starts with github_pat_";
const OLD_GIT: &str = "Private marketplaces need Git 2.31 or newer on this node.";
const CANT_OPEN: &str = "The saved access key can't be opened on this node. Add a new one.";
/// Git reads settings from `GIT_CONFIG_COUNT` from this version on; an older one ignores them.
const MIN_GIT: (u32, u32) = (2, 31);

/// The node's part of private marketplaces: the setting, and the lock of the vault.
#[derive(Clone, Default)]
pub struct PrivateRepos {
    pub allowed: bool,
    lock: Option<ValueLock>,
}

impl std::fmt::Debug for PrivateRepos {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrivateRepos")
            .field("allowed", &self.allowed)
            .finish_non_exhaustive()
    }
}

impl PrivateRepos {
    pub fn new(allowed: bool, lock: ValueLock) -> Self {
        Self {
            allowed,
            lock: Some(lock),
        }
    }

    /// The setting as `vamd` reads it at the start.
    pub fn allowed_from_env() -> Result<bool, String> {
        let raw = std::env::var_os(ENV_PRIVATE);
        allowed_from(raw.as_ref().map(|v| v.to_string_lossy()).as_deref())
    }

    pub(super) fn lock_key(&self, key: &AccessKey) -> Result<LockedKey, OrchestratorError> {
        let lock = self
            .lock
            .as_ref()
            .ok_or_else(|| OrchestratorError::Conflict(OFF.into()))?;
        let (nonce, ciphertext) = lock.seal(key.0.expose_secret())?;
        Ok(LockedKey { nonce, ciphertext })
    }
}

fn allowed_from(raw: Option<&str>) -> Result<bool, String> {
    match raw.map(str::trim) {
        Some("on") => Ok(true),
        None | Some("" | "off") => Ok(false),
        Some(_) => Err(format!("{ENV_PRIVATE} must be `on` or `off`")),
    }
}

/// A key as it is stored.
#[derive(Clone)]
pub struct LockedKey {
    pub nonce: Vec<u8>,
    pub ciphertext: Vec<u8>,
}

/// A fine-grained GitHub key. It never prints: `SecretString` hides it from `Debug`.
#[derive(Debug, Clone)]
pub struct AccessKey(SecretString);

impl AccessKey {
    /// A pasted key: outer spaces and line breaks are dropped, then it must be `github_pat_` and 1
    /// to 244 letters, digits or `_`.
    pub fn parse(raw: &str) -> Result<Self, OrchestratorError> {
        let key = raw.trim();
        let ok = key.strip_prefix(KEY_PREFIX).is_some_and(|rest| {
            (1..=MAX_KEY_REST).contains(&rest.len())
                && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        });
        if ok {
            Ok(Self(SecretString::new(key.to_string())))
        } else {
            Err(about_the_key(WRONG_KIND))
        }
    }

    /// `base64(x-access-token:<key>)`: the form GitHub takes a key in, in a login header.
    fn header_form(&self) -> SecretString {
        let login = format!("x-access-token:{}", self.0.expose_secret());
        SecretString::new(base64::engine::general_purpose::STANDARD.encode(login))
    }

    /// Git's settings that send the key to `origin` (`https://github.com`), as environment variables.
    /// They only hold with `http.followRedirects=false` (`fetch.rs`): Git picks the header by the
    /// address it was given, and would take it along to where a redirect leads.
    pub(super) fn git_env(&self, origin: &str) -> [(&'static str, String); 3] {
        let header = self.header_form();
        [
            ("GIT_CONFIG_COUNT", "1".into()),
            ("GIT_CONFIG_KEY_0", format!("http.{origin}/.extraHeader")),
            (
                "GIT_CONFIG_VALUE_0",
                format!("Authorization: Basic {}", header.expose_secret()),
            ),
        ]
    }

    /// `text` without the key and without its header form. With `cut` the text was cut off, so a
    /// first part of either at its end goes too.
    pub(super) fn remove_from(&self, text: &str, cut: bool) -> String {
        let header = self.header_form();
        let forms = [self.0.expose_secret().as_str(), header.expose_secret()];
        let mut out = text.to_string();
        for form in forms {
            out = out.replace(form, "***");
        }
        if cut {
            let part = forms
                .iter()
                .filter_map(|form| (1..form.len()).rev().find(|n| out.ends_with(&form[..*n])))
                .max();
            if let Some(n) = part {
                out.truncate(out.len() - n);
                out.push_str("***");
            }
        }
        out
    }
}

/// A 400 that is about the key: the app shows it at the key's field.
pub(super) fn about_the_key(why: &str) -> OrchestratorError {
    OrchestratorError::InvalidContract(format!("accessKey: {why}"))
}

/// What every new key is checked for before GitHub is asked: the setting, the host, its kind.
pub(super) fn check_new_key(
    private: &PrivateRepos,
    host: &str,
    raw: &str,
) -> Result<AccessKey, OrchestratorError> {
    if !private.allowed {
        return Err(OrchestratorError::Conflict(OFF.into()));
    }
    if host != PRIVATE_HOST {
        return Err(about_the_key(WRONG_HOST));
    }
    AccessKey::parse(raw)
}

/// How a read of a repository logs in.
#[derive(Clone, Copy, Default)]
pub enum Login<'a> {
    #[default]
    Nobody,
    /// A key that an admin just sent and that isn't saved yet.
    New(&'a AccessKey),
    /// The saved key of a marketplace, if it has one.
    Saved {
        store: &'a SqliteWorkflowStore,
        id: &'a str,
    },
}

enum Found<'a> {
    New(&'a AccessKey),
    Locked(LockedKey),
}

impl Login<'_> {
    /// The key for one read of `host`, or `None` for a read without a login. A key that is there
    /// but can't be used fails the read; it never becomes a read without a login.
    pub(super) fn key(
        &self,
        private: &PrivateRepos,
        host: Option<&str>,
        git_version: impl FnOnce() -> Result<String, FetchError>,
    ) -> Result<Option<AccessKey>, FetchError> {
        let refused = |m: &str| FetchError::Refused(m.to_string());
        let found = match self {
            Login::Nobody => return Ok(None),
            Login::New(key) => Found::New(key),
            Login::Saved { store, id } => match store.marketplace_key(id) {
                Ok(None) => return Ok(None),
                Ok(Some(k)) => Found::Locked(k),
                Err(e) => {
                    tracing::warn!(marketplace = id, "access key lookup: {e}");
                    return Err(refused("The saved access key could not be looked up."));
                }
            },
        };
        if !private.allowed {
            return Err(refused(OFF));
        }
        if host != Some(PRIVATE_HOST) {
            return Err(refused(WRONG_HOST));
        }
        if !reads_settings_from_env(&git_version()?) {
            return Err(refused(OLD_GIT));
        }
        match found {
            Found::New(key) => Ok(Some(key.clone())),
            Found::Locked(k) => private
                .lock
                .as_ref()
                .and_then(|l| l.open(&k.nonce, &k.ciphertext).ok())
                .map(|v| Some(AccessKey(SecretString::new(v))))
                .ok_or_else(|| refused(CANT_OPEN)),
        }
    }
}

/// Whether the Git that printed `version` (`git version 2.43.0`) takes settings from its
/// environment. A text that isn't understood counts as an old Git.
fn reads_settings_from_env(version: &str) -> bool {
    let number = version.split_whitespace().nth(2).unwrap_or_default();
    let mut parts = number.split('.').map(|p| p.parse::<u32>().ok());
    match (parts.next().flatten(), parts.next().flatten()) {
        (Some(major), Some(minor)) => (major, minor) >= MIN_GIT,
        _ => false,
    }
}

#[cfg(test)]
#[path = "private_tests.rs"]
mod tests;
