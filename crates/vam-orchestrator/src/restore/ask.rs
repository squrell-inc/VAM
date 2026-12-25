//! The questions of a restore, and the terminal they are asked on (DS-R704).
//!
//! The storage password and the recovery key are only read here, never shown again and never part
//! of an error.

use std::io::{self, IsTerminal, Write};

use secrecy::{ExposeSecret, SecretString};
use vam_storage::copy_format::RecoveryKey;

use super::{Exit, Halt};
use crate::copies::storage::Storage;
use crate::node_copies::{checked_storage, storage_client, Refusal, StorageSettings};

/// The name that a restore stores the storage password under.
pub const PASSWORD_NAME: &str = "copies/storage-password";
/// How often one question is asked again after an answer that can't be right.
const TRIES: usize = 3;

/// What can be given on the command line. A secret can't.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    /// Only look, and change nothing.
    pub check: bool,
    pub set: Option<String>,
    pub endpoint: Option<String>,
    pub region: Option<String>,
    pub bucket: Option<String>,
    pub folder: Option<String>,
    pub access_key_id: Option<String>,
}

impl Options {
    /// From what follows `vamd --restore`. The error is for the person who typed it.
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut options = Self::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            let (name, inline) = match arg.split_once('=') {
                Some((name, value)) => (name, Some(value.to_string())),
                None => (arg.as_str(), None),
            };
            let into = match name {
                "--restore" => continue,
                "--check" => {
                    options.check = true;
                    continue;
                }
                "--set" => &mut options.set,
                "--endpoint" => &mut options.endpoint,
                "--region" => &mut options.region,
                "--bucket" => &mut options.bucket,
                "--folder" => &mut options.folder,
                "--access-key-id" => &mut options.access_key_id,
                // It may be a secret that was typed in the wrong place, so it isn't repeated.
                _ => return Err("--restore was given an option that it doesn't know".into()),
            };
            let value = inline.or_else(|| args.next().cloned());
            *into = Some(value.ok_or_else(|| format!("{name} needs a value"))?);
        }
        Ok(options)
    }
}

/// The terminal that a person sits at, so that tests can stand in for it.
pub trait Terminal: Send {
    /// Whether a person can read what is shown and answer.
    fn is_there(&self) -> bool;
    fn show(&mut self, text: &str) -> io::Result<()>;
    /// The answer without the spaces around it.
    fn ask(&mut self, question: &str) -> io::Result<String>;
    /// The same, and what is typed isn't shown.
    fn ask_hidden(&mut self, question: &str) -> io::Result<SecretString>;
}

/// The terminal of this process.
pub struct RealTerminal;

impl Terminal for RealTerminal {
    fn is_there(&self) -> bool {
        io::stdin().is_terminal() && io::stdout().is_terminal()
    }

    fn show(&mut self, text: &str) -> io::Result<()> {
        let mut out = io::stdout().lock();
        writeln!(out, "{text}")?;
        out.flush()
    }

    fn ask(&mut self, question: &str) -> io::Result<String> {
        let mut out = io::stdout().lock();
        write!(out, "{question} ")?;
        out.flush()?;
        let mut line = String::new();
        if io::stdin().read_line(&mut line)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(line.trim().to_string())
    }

    fn ask_hidden(&mut self, question: &str) -> io::Result<SecretString> {
        let typed = rpassword::prompt_password(format!("{question} "))?;
        Ok(SecretString::new(typed.trim().to_string()))
    }
}

/// How the storage is reached, and the key.
pub struct Access {
    pub settings: StorageSettings,
    pub password: SecretString,
    pub key: RecoveryKey,
    pub storage: Storage,
}

fn closed(_: io::Error) -> Halt {
    Halt::new(Exit::Failure, "The terminal was closed before the answer.")
}

pub(super) fn show(terminal: &mut dyn Terminal, text: &str) -> Result<(), Halt> {
    terminal.show(text).map_err(closed)
}

/// Whether the answer is the word `yes`.
pub(super) fn is_yes(terminal: &mut dyn Terminal, question: &str) -> Result<bool, Halt> {
    let answer = terminal
        .ask(&format!("{question} Type yes:"))
        .map_err(closed)?;
    Ok(answer.eq_ignore_ascii_case("yes"))
}

pub(super) fn line(terminal: &mut dyn Terminal, question: &str) -> Result<String, Halt> {
    terminal.ask(question).map_err(closed)
}

/// Asks for what the options don't say, then for the password and the key.
pub(super) fn access(terminal: &mut dyn Terminal, options: &Options) -> Result<Access, Halt> {
    let settings = settings(terminal, options)?;
    let hidden = |terminal: &mut dyn Terminal, question: &str| {
        let typed = terminal.ask_hidden(question).map_err(closed)?;
        if typed.expose_secret().is_empty() {
            return Err(Halt::new(Exit::Auth, "Nothing was typed."));
        }
        Ok(typed)
    };
    let password = hidden(terminal, "Storage password (hidden):")?;
    let mut tries = 0;
    let key = loop {
        let typed = hidden(terminal, "Recovery key (hidden):")?;
        if let Some(key) = RecoveryKey::parse(typed.expose_secret()) {
            break key;
        }
        tries += 1;
        if tries == TRIES {
            return Err(Halt::new(Exit::Auth, "That isn't a recovery key."));
        }
        show(
            terminal,
            "That isn't a recovery key. It begins with AGE-SECRET-KEY-.",
        )?;
    };
    let storage = storage_client(&settings, password.expose_secret());
    let storage = storage.map_err(|_| Halt::new(Exit::Usage, "The storage can't be used."))?;
    Ok(Access {
        settings,
        password,
        key,
        storage,
    })
}

fn settings(terminal: &mut dyn Terminal, options: &Options) -> Result<StorageSettings, Halt> {
    // The name in an error, the question, and what was given.
    let mut fields = [
        (
            "storage.endpoint",
            "Storage address, https://...:",
            &options.endpoint,
        ),
        ("storage.region", "Region:", &options.region),
        ("storage.bucket", "Bucket:", &options.bucket),
        ("storage.folder", "Folder:", &options.folder),
        (
            "storage.accessKeyId",
            "Access key id:",
            &options.access_key_id,
        ),
    ]
    .map(|(name, question, given)| (name, question, given.clone(), given.is_some()));
    for _ in 0..TRIES * fields.len() {
        for (_, question, value, _) in &mut fields {
            if value.is_none() {
                *value = Some(line(terminal, question)?);
            }
        }
        let [endpoint, region, bucket, folder, access_key_id] = fields
            .each_ref()
            .map(|field| field.2.clone().unwrap_or_default());
        let settings = StorageSettings {
            endpoint,
            region,
            bucket,
            folder,
            access_key_id,
            secret_key_ref: PASSWORD_NAME.to_string(),
        };
        let (field, text) = match checked_storage(&settings) {
            Ok(settings) => return Ok(settings),
            Err(Refusal::Invalid { field, text }) => (field, text),
            Err(_) => break,
        };
        let Some(wrong) = fields.iter_mut().find(|known| known.0 == field) else {
            break;
        };
        let name = wrong.1.trim_end_matches(':').split(',').next();
        let text = format!("{}: {text}.", name.unwrap_or_default());
        if wrong.3 {
            return Err(Halt::new(Exit::Usage, text));
        }
        show(terminal, &text)?;
        wrong.2 = None;
    }
    Err(Halt::new(Exit::Usage, "The storage can't be used."))
}
