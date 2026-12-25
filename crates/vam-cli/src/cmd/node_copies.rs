//! `vam node copies`: where locked copies of app data go, how they are doing, and the recovery key
//! that opens them (docs: storage/copies-elsewhere).

use std::fmt::Display;
use std::io::Write;
use std::net::{ToSocketAddrs, UdpSocket};

use anyhow::Result;
use clap::{Args, Subcommand};
use serde_json::{json, Map, Value};
use vam_spec::v1::PutHostSecretRequest;

use super::access::clean;
use super::copies_key::RecoveryKey;
use crate::client::{self, Client};
use crate::output::{self, ExitCode};

const ROUTE: &str = "/v1/node/copies";
/// How many wrong answers about the new key end the command.
const WRONG_ANSWERS: usize = 3;

#[derive(Subcommand)]
pub enum CopiesCmd {
    /// How the copies are doing, what waits, and what is not in them (the default)
    Show,
    /// Change the settings. What you don't name stays as it is.
    Set(SetArgs),
    /// Make the recovery key that opens the copies. It is shown once, on this terminal, and VAM
    /// never gets it.
    NewKey {
        /// Make the key although VAM runs on this same computer.
        #[arg(long)]
        on_this_computer: bool,
    },
}

#[derive(Args, Default)]
pub struct SetArgs {
    /// Turn copies on.
    #[arg(long, conflicts_with = "off")]
    pub on: bool,
    /// Turn copies off. What was sent stays on the storage.
    #[arg(long)]
    pub off: bool,
    /// The storage's address, https://host or https://host:port.
    #[arg(long)]
    pub endpoint: Option<String>,
    #[arg(long)]
    pub region: Option<String>,
    #[arg(long)]
    pub bucket: Option<String>,
    /// The folder in the bucket, for example vam.
    #[arg(long)]
    pub folder: Option<String>,
    #[arg(long)]
    pub access_key_id: Option<String>,
    /// The name of the stored secret that holds the storage's password, copies/<name>. The
    /// password itself is never sent here.
    #[arg(long, value_name = "SECRET_NAME")]
    pub password_ref: Option<String>,
    /// Send everything again into a new copy, and leave the present one as it is.
    #[arg(long)]
    pub start_over: bool,
    /// Take an older copy off the list, by its path, once you have deleted it on the storage
    /// (repeatable).
    #[arg(long, value_name = "PATH")]
    pub forget_older: Vec<String>,
}

/// The terminal that a person sits at, so that tests can stand in for it.
pub trait Terminal {
    /// True when a person can read what is shown and answer.
    fn is_there(&self) -> bool;
    fn show(&mut self, text: &str) -> Result<()>;
    /// Asks, and gives the answer without the spaces around it.
    fn ask(&mut self, question: &str) -> Result<String>;
    /// Empties the screen, and the lines above it where the terminal can.
    fn clear(&mut self) -> Result<()>;
}

struct RealTerminal;

impl Terminal for RealTerminal {
    fn is_there(&self) -> bool {
        output::stdin_is_tty() && output::stdout_is_tty() && !output::is_json()
    }

    fn show(&mut self, text: &str) -> Result<()> {
        writeln!(std::io::stdout(), "{text}")?;
        Ok(())
    }

    fn ask(&mut self, question: &str) -> Result<String> {
        let mut out = std::io::stdout();
        write!(out, "{question} ")?;
        out.flush()?;
        let mut line = String::new();
        if std::io::stdin().read_line(&mut line)? == 0 {
            return Err(output::fail(
                ExitCode::Failure,
                "the terminal was closed before the answer",
            ));
        }
        Ok(line.trim().to_string())
    }

    fn clear(&mut self) -> Result<()> {
        let mut out = std::io::stdout();
        write!(out, "\x1b[H\x1b[2J\x1b[3J")?;
        out.flush()?;
        Ok(())
    }
}

pub async fn run(c: &Client, host: &str, cmd: CopiesCmd) -> Result<()> {
    match cmd {
        CopiesCmd::Show => {
            let body = c.get(ROUTE).await?;
            print(&body)
        }
        CopiesCmd::Set(args) => {
            let body = set(c, &mut RealTerminal, &args).await?;
            print(&body)
        }
        CopiesCmd::NewKey { on_this_computer } => {
            new_key(c, &mut RealTerminal, host, on_this_computer).await
        }
    }
}

fn print(body: &str) -> Result<()> {
    if output::is_json() {
        client::print_json(body);
    } else {
        println!("{}", lines(&serde_json::from_str(body)?).join("\n"));
    }
    Ok(())
}

// ---- the settings ------------------------------------------------------------------------------

/// The settings as the operator sees them. Others don't get the place and the key.
async fn settings(c: &Client) -> Result<Value> {
    let body: Value = serde_json::from_str(&c.get(ROUTE).await?)?;
    if body.get("storage").is_none() {
        return Err(output::fail(
            ExitCode::Auth,
            "only the operator of this VAM may set up copies; sign in as the operator",
        ));
    }
    Ok(body)
}

/// Today's settings as the body of a `PUT`.
fn unchanged(current: &Value) -> Value {
    json!({
        "enabled": current["enabled"].as_bool().unwrap_or(false),
        "storage": current["storage"],
        "key": current["key"],
        "basedOn": current["updatedAt"],
    })
}

/// Today's settings with the named changes over them.
pub fn laid_over(current: &Value, args: &SetArgs) -> Result<Value> {
    let named = [
        ("endpoint", "--endpoint", &args.endpoint),
        ("region", "--region", &args.region),
        ("bucket", "--bucket", &args.bucket),
        ("folder", "--folder", &args.folder),
        ("accessKeyId", "--access-key-id", &args.access_key_id),
        ("secretKeyRef", "--password-ref", &args.password_ref),
    ];
    let place = named.iter().any(|(_, _, value)| value.is_some());
    if !(place || args.on || args.off || args.start_over || !args.forget_older.is_empty()) {
        return Err(output::fail(
            ExitCode::Usage,
            "nothing to change was named; `vam node copies set --help` lists what you can set",
        ));
    }
    let mut body = unchanged(current);
    if args.on || args.off {
        body["enabled"] = json!(args.on);
    }
    if place {
        let mut storage = match &current["storage"] {
            Value::Object(storage) => storage.clone(),
            _ => Map::new(),
        };
        for (field, _, value) in &named {
            if let Some(value) = value {
                storage.insert((*field).to_string(), json!(value));
            }
        }
        let missing: Vec<&str> = named
            .iter()
            .filter(|(field, _, _)| !storage.contains_key(*field))
            .map(|(_, flag, _)| *flag)
            .collect();
        if !missing.is_empty() {
            return Err(output::fail(
                ExitCode::Usage,
                format!("the storage also needs {}", missing.join(", ")),
            ));
        }
        body["storage"] = Value::Object(storage);
    }
    if args.start_over {
        body["startOver"] = json!(true);
    }
    if !args.forget_older.is_empty() {
        body["forgetOlder"] = json!(args.forget_older);
    }
    Ok(body)
}

/// Sends the changes. Gives the settings that VAM answers with.
pub async fn set(c: &Client, terminal: &mut dyn Terminal, args: &SetArgs) -> Result<String> {
    let current = settings(c).await?;
    let body = laid_over(&current, args)?;
    if args.start_over {
        if !terminal.is_there() {
            return Err(output::fail(
                ExitCode::Usage,
                "--start-over asks you first, so it needs a terminal",
            ));
        }
        terminal.show(
            "VAM sends everything again into a new copy. The present copy stays on the storage as \
             it is.\nLater deletes don't reach it, so you delete its folder there yourself. \
             `vam node copies show` says where.",
        )?;
        yes(terminal, "Start over?")?;
    }
    put(c, &body).await
}

async fn put(c: &Client, body: &Value) -> Result<String> {
    c.put_raw_json(ROUTE, &body.to_string(), None).await
}

/// Goes on only after a yes.
fn yes(terminal: &mut dyn Terminal, question: &str) -> Result<()> {
    let answer = terminal.ask(&format!("{question} Type yes to go on:"))?;
    if answer.eq_ignore_ascii_case("yes") {
        return Ok(());
    }
    Err(output::fail(
        ExitCode::Failure,
        "stopped, nothing was changed",
    ))
}

// ---- the key -----------------------------------------------------------------------------------

/// True when `host` is this computer: a loopback address or one of its own.
fn is_this_computer(host: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(host) else {
        return false;
    };
    let name = url.host_str().unwrap_or_default();
    if crate::transport::is_loopback_host(name.trim_matches(['[', ']'])) {
        return true;
    }
    let port = url.port_or_known_default().unwrap_or(443);
    let Ok(addresses) = (name.trim_matches(['[', ']']), port).to_socket_addrs() else {
        return false;
    };
    // Only an address of this computer can be bound here. Nothing is sent.
    addresses.into_iter().any(|address| {
        let ip = address.ip();
        ip.is_loopback() || ip.is_unspecified() || UdpSocket::bind((ip, 0)).is_ok()
    })
}

/// Makes the recovery key, shows it once and sends VAM only its public half and the check code.
pub async fn new_key(
    c: &Client,
    terminal: &mut dyn Terminal,
    host: &str,
    on_this_computer: bool,
) -> Result<()> {
    if !terminal.is_there() {
        return Err(output::fail(
            ExitCode::Usage,
            "the recovery key is shown once and only on a terminal, so run this in one, without \
             --json and without sending the output elsewhere",
        ));
    }
    let same = is_this_computer(host);
    if same && !on_this_computer {
        return Err(output::fail(
            ExitCode::Usage,
            "VAM runs on this same computer, and the key must not be where VAM is. Run this on \
             your own computer, with --host and VAM's address. To make it here all the same, add \
             --on-this-computer",
        ));
    }
    let current = settings(c).await?;
    if same {
        terminal.show(
            "Warning: VAM runs on this same computer. Someone who breaks into it could have read \
             the key.",
        )?;
    }
    if !current["key"].is_null() {
        terminal.show(
            "There is a recovery key already. With a new one VAM sends every app's data again \
             into a new copy, and removes the old copy app by app once the new one has that app. \
             Keep the old key until `vam node copies show` names no older copy, because the new \
             key doesn't open it.",
        )?;
        yes(terminal, "Make a new key?")?;
    }

    let key = RecoveryKey::generate();
    let kept = shown_and_kept(terminal, &key);
    // Also after wrong answers or a failure: the key is on the screen.
    terminal.clear()?;
    terminal.show(
        "The screen is cleared. Clear the terminal's scrollback too, because the key may still be \
         in it.",
    )?;
    kept?;

    let sent = send_key(c, &current, &key).await;
    match settings(c).await {
        Ok(now) if now["key"]["recipient"] == key.public() => {
            terminal.show(&format!(
                "VAM uses this key now. Its public half is {}.",
                key.public()
            ))?;
            if now["enabled"] != true {
                terminal.show("Copies are off. Turn them on with `vam node copies set --on`.")?;
            }
            Ok(())
        }
        Ok(_) => {
            terminal.show("VAM doesn't use this key. Throw it away and make a new one.")?;
            sent?;
            Err(output::fail(
                ExitCode::Failure,
                "the settings name another key",
            ))
        }
        Err(unread) => {
            terminal.show(&format!(
                "It isn't known whether VAM uses this key, because the settings couldn't be read \
                 back. Keep the key, and look with `vam node copies show`. VAM uses it if the \
                 public key there is {}.",
                key.public()
            ))?;
            sent?;
            Err(unread)
        }
    }
}

/// Shows the key and asks for two parts of it.
fn shown_and_kept(terminal: &mut dyn Terminal, key: &RecoveryKey) -> Result<()> {
    terminal.show(&format!(
        "\nThis is the recovery key. It is shown only now:\n\n  {}\n\n\
         - This key and the storage together open every app's data.\n\
         - Without this key nobody can open the copies, Squrell included.\n\
         - Let two trusted people keep it, each in a safe place that isn't this VAM.\n\
         - Keep with it the storage's address, region, bucket and folder, and a way to a new \
         storage password. Nothing else knows them when the machine is gone.\n",
        key.text()
    ))?;
    let mut wrong = 0;
    let mut asked = |question: &str, right: &dyn Fn(&str) -> bool| -> Result<()> {
        while !right(&terminal.ask(question)?) {
            wrong += 1;
            if wrong == WRONG_ANSWERS {
                return Err(output::fail(
                    ExitCode::Failure,
                    "three wrong answers, so this key is not used. Nothing was sent and nothing \
                     was changed",
                ));
            }
            terminal.show("That isn't in the key.")?;
        }
        Ok(())
    };
    asked("Its last 6 characters, from where you saved it:", &|a| {
        key.is_end(a)
    })?;
    let middle = format!(
        "The 6 characters that come after {} in it:",
        key.before_middle()
    );
    asked(&middle, &|a| key.is_middle(a))
}

/// First the check code, because VAM refuses a key without it.
async fn send_key(c: &Client, current: &Value, key: &RecoveryKey) -> Result<()> {
    let secret = PutHostSecretRequest {
        binding_id: key.secret_name(),
        value: key.secret_value(),
        kind: 2,
        scope: 1,
        ..Default::default()
    };
    c.put_json("/v1/secrets", "vam.v1.PutHostSecretRequest", &secret, None)
        .await?;
    let mut body = unchanged(current);
    body["key"] = json!({ "recipient": key.public() });
    put(c, &body).await?;
    Ok(())
}

// ---- in plain words ----------------------------------------------------------------------------

/// A code of the route in plain words. A code this program doesn't know gives no reason.
pub(crate) fn reason(code: &str) -> &'static str {
    match code {
        "unreachable" => "the storage can't be reached",
        "not_trusted" => "the storage's certificate isn't trusted",
        "redirected" => "the address sends VAM on to another one, which VAM doesn't follow",
        "refused" => "the storage refused the access key or the password",
        "bucket_missing" => "there is no such bucket",
        "wrong_region" => "the region is wrong",
        "clock_wrong" => "the clock of the VAM machine is wrong",
        "cant_delete" => "this access key may not delete files",
        "no_safe_replace" => {
            "the storage can't replace a file only if nobody changed it, so VAM can't use it safely"
        }
        "storage_error" => "the storage answered with an error",
        "password_missing" => "the stored password is missing, or isn't allowed for this address",
        "check_code_changed" => "the stored check code of the key is missing or was changed",
        "disk_full" => "the disk of the VAM machine is too full",
        "list_changed" => "something else changed the copy on the storage, so VAM leaves it alone",
        "data_went_back" => "the data here is older than the copy, so VAM leaves the copy alone",
        "data_unreadable" => "the app's data here can't be read",
        "records_missing" => {
            "VAM has lost its record of a copy on the storage, so it leaves it alone. The way out \
             is `vam node copies set --start-over`"
        }
        "too_large" => "a version is too large to copy",
        "newer_in_old_copy" => "the older copy has changes that this machine doesn't have",
        _ => "no reason given",
    }
}

fn text(value: &Value) -> String {
    clean(value.as_str().unwrap_or("?"))
}

fn counted(count: u64, one: &str, many: &str) -> String {
    match count {
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    }
}

/// What `vam node copies show` prints for the body of `GET /v1/node/copies`.
pub fn lines(body: &Value) -> Vec<String> {
    let number = |field: &str| body[field].as_u64().unwrap_or(0);
    let storage = &body["storage"];
    let deletions = number("deletionsWaiting");
    let mut out: Vec<String> = Vec::new();
    out.push(
        match body["state"].as_str().unwrap_or_default() {
            "off" => "Copies are off.",
            "working" => "Copies are on and working.",
            "failing" => "Copies are on, but the last try failed. VAM goes on trying.",
            "stopped" => "Copies have stopped. Nothing got through for an hour or longer. VAM goes on trying.",
            "taken_over" => {
                "Copies have stopped. They were brought back on another machine, which sends its \
                 own now. If this machine is the one in use, turn copies on again with `vam node \
                 copies set --start-over`. If it isn't, turn it off."
            }
            _ => "This VAM gives a state that this program doesn't know. Update vam.",
        }
        .to_string(),
    );
    let mut row = |name: &str, value: &dyn Display| out.push(format!("  {name:<20}{value}"));
    if storage.is_object() {
        row("Storage", &text(&storage["endpoint"]));
        row("Region", &text(&storage["region"]));
        row("Bucket", &text(&storage["bucket"]));
        row("Folder", &text(&storage["folder"]));
        row("Access key id", &text(&storage["accessKeyId"]));
        row(
            "Password",
            &format!("the stored secret {}", text(&storage["secretKeyRef"])),
        );
    } else if !storage.is_null() || body.get("storage").is_some() {
        row("Storage", &"not set");
    }
    match body.get("key") {
        Some(Value::Null) => row(
            "Public key",
            &"none yet, make one with `vam node copies new-key`",
        ),
        Some(key) => row("Public key", &text(&key["recipient"])),
        None => {}
    }
    match &body["lastCopyAt"] {
        Value::Null => row("Last copy", &"never complete yet"),
        at => row(
            "Last copy",
            &format!("everything was copied at {}", text(at)),
        ),
    }
    row("Apps copied", &number("appsCopied"));
    row("Apps waiting", &number("appsWaiting"));
    row("Deletions waiting", &deletions);

    let error = &body["lastError"];
    if error.is_object() {
        let said = match error["storageCode"].as_str() {
            Some(code) => format!(" (the storage said {})", clean(code)),
            None => String::new(),
        };
        let why = reason(error["code"].as_str().unwrap_or_default());
        out.push(format!(
            "Last error: {why}{said}, at {}.",
            text(&error["at"])
        ));
    }
    if body["state"] == "off" && storage.is_object() {
        let waiting = match deletions {
            0 => String::new(),
            n => format!(
                ", and so does the data of {} that waits to be removed there",
                counted(n, "deleted app", "deleted apps")
            ),
        };
        out.push(format!(
            "What was sent stays on the storage{waiting}: {}, bucket {}, folder {}. VAM removes \
             nothing there while copies are off.",
            text(&storage["endpoint"]),
            text(&storage["bucket"]),
            text(&storage["folder"]),
        ));
    }
    let list = |field: &str| body[field].as_array().cloned().unwrap_or_default();
    let problems = list("problems");
    if !problems.is_empty() {
        out.push("Not copied:".to_string());
    }
    for problem in &problems {
        let why = reason(problem["code"].as_str().unwrap_or_default());
        let app = match problem["pageId"].as_str() {
            Some(app) => format!("app {}", clean(app)),
            None => "a copy that belongs to no app here".to_string(),
        };
        let missing = match (&problem["versionsNotCopied"], &problem["pageId"]) {
            (_, Value::Null) => String::new(),
            (Value::Null, _) => " How many versions are missing can't be read.".to_string(),
            (count, _) => format!(
                " Not in the copy: {}.",
                counted(count.as_u64().unwrap_or(0), "version", "versions")
            ),
        };
        out.push(format!("  - {app}: {why}.{missing}"));
    }
    if body["storageKeepsOldFiles"] == true {
        out.push(
            "Warning: the storage keeps old files, so deleted data would stay there. Turn off \
             versioning for the bucket on the storage, and delete the old versions."
                .to_string(),
        );
    }
    out.extend(list("olderCopies").iter().map(older));
    out.push(
        "The copies are not a full backup of VAM. Not in them: chats, other workspace files, \
         connections, stored passwords, API keys, statistics of share pages, pins, older \
         published versions, calls of apps, and apps without data."
            .to_string(),
    );
    out
}

/// One older copy, and whose job it is to remove it (DS-R636).
fn older(copy: &Value) -> String {
    let path = text(&copy["path"]);
    let place = format!(
        "{}, bucket {}, folder {path}",
        text(&copy["endpoint"]),
        text(&copy["bucket"])
    );
    let deleted = match copy["deletedInside"].as_u64().unwrap_or(0) {
        0 => String::new(),
        n => format!(
            ", with the data of {} in it",
            counted(n, "deleted app", "deleted apps")
        ),
    };
    let forget = format!("Then run `vam node copies set --forget-older {path}`.");
    let what = match copy["why"].as_str().unwrap_or_default() {
        "new_key" => {
            return format!(
                "Older copy: {place}{deleted}. Only the old key opens it. VAM removes it app by \
                 app once the new copy has that app. Keep the old key until then."
            )
        }
        "moved" => "It was left when the place changed",
        "started_over" => "It was left when you started over",
        "taken_over" => {
            return format!(
                "Older copy: {place}{deleted}. It belongs to the machine that brought it back, \
                 which removes it. Later deletes here don't reach it."
            )
        }
        "restored" => {
            return format!(
                "Older copy: {place}{deleted}. This machine was brought back from it. VAM removes \
                 the apps that came back whole. What stays holds an app that didn't. When nobody \
                 needs that any more, delete that folder on the storage yourself. {forget}"
            )
        }
        _ => {
            return format!(
                "Unknown copy: {place}. VAM has no record of it, and it may be another VAM's. \
                 Delete it only if you know that nobody needs it."
            )
        }
    };
    format!(
        "Older copy: {place}{deleted}. {what}, and it still holds app data. Later deletes don't \
         reach it, so delete that folder on the storage yourself. {forget}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_computer_is_known_by_its_addresses() {
        for host in [
            "http://127.0.0.1:8080",
            "https://localhost",
            "https://[::1]:8443",
            "http://0.0.0.0:8080",
        ] {
            assert!(is_this_computer(host), "{host}");
        }
        // Addresses kept for examples, so nobody's own.
        for host in ["https://192.0.2.7", "https://[2001:db8::7]", "nonsense"] {
            assert!(!is_this_computer(host), "{host}");
        }
    }

    #[test]
    fn every_code_of_vam_has_plain_words() {
        let codes = include_str!("../../../vam-orchestrator/src/copies.rs");
        let table = codes.split_once("const CODES").unwrap().1;
        let table = table.split_once("];").unwrap().0;
        let mut found = 0;
        for line in table.lines().filter(|line| line.contains("(Code::")) {
            let code = line.split('"').nth(1).unwrap();
            assert_ne!(reason(code), reason("something else"), "{code}");
            found += 1;
        }
        assert_eq!(found, 19);
    }
}
