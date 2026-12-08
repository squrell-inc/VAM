//! SPIKE ONLY (AD-5b.2, phase 5b): the guest side of the data checkpoint spike.
//!
//! The host task driver sends a prompt task whose text is
//! `ad-spike-writer:<script>:<db>:<mode>:<rows>[:<fill_mb>[:r7]]`. This runs `ad-writer.py`
//! and answers its checkpoint requests: the script writes `CKPT <n>` after it
//! committed row `n`; the guest freezes the workspace through the existing guard,
//! asks the host for a data checkpoint with `app_data` set (the id rides in
//! `round`) and answers `ACK <n>`. Nothing here ships: it is never merged.

use std::process::Stdio;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use vam_spec::v1::ExecutionLease;

/// Marker of a spike writer task in the prompt text.
pub const WRITER_PREFIX: &str = "ad-spike-writer:";

/// The parts of a writer task text.
#[derive(Debug, PartialEq, Eq)]
pub struct WriterTask {
    pub script: String,
    pub db: String,
    pub mode: String,
    pub rows: u32,
    /// Megabytes of filler (one SQLite db plus files) written before the loop.
    pub fill_mb: u32,
    /// AD-R7: the writer edits `apps/notes/app.json` to name a second folder.
    pub edit_manifest: bool,
}

/// Parses `ad-spike-writer:<script>:<db>:<mode>:<rows>`; `None` for any other text.
pub fn parse_writer_task(text: &str) -> Option<WriterTask> {
    let rest = text.trim().strip_prefix(WRITER_PREFIX)?;
    let mut it = rest.split(':');
    let (script, db, mode, rows) = (it.next()?, it.next()?, it.next()?, it.next()?);
    let fill_mb = it.next().map(|v| v.parse().ok()).unwrap_or(Some(0))?;
    let edit_manifest = match it.next() {
        None => false,
        Some("r7") => true,
        Some(_) => return None,
    };
    if it.next().is_some() || !matches!(mode, "journal" | "wal") {
        return None;
    }
    Some(WriterTask {
        script: script.into(),
        db: db.into(),
        mode: mode.into(),
        rows: rows.parse().ok()?,
        fill_mb,
        edit_manifest,
    })
}

/// Runs the writer to its end (or until the VM is killed). Returns the last
/// acknowledged id and, per checkpoint, the microseconds from the request line
/// to the answer (sync, freeze, host read, thaw: AD-R3/R4).
pub async fn run_writer(
    lease: &ExecutionLease,
    task: &WriterTask,
) -> Result<(u32, Vec<u64>), String> {
    let mut child = tokio::process::Command::new("python3")
        .arg(&task.script)
        .arg(&task.db)
        .arg(&task.mode)
        .arg(task.rows.to_string())
        .arg(task.fill_mb.to_string())
        .arg(if task.edit_manifest { "r7" } else { "-" })
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| format!("python3: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let mut lines = BufReader::new(child.stdout.take().ok_or("no stdout")?).lines();
    let freezer = crate::freeze::drive9_freezer();
    let mut last = 0u32;
    let mut micros = Vec::new();
    while let Some(line) = lines.next_line().await.map_err(|e| e.to_string())? {
        let Some(n) = line
            .strip_prefix("CKPT ")
            .and_then(|n| n.trim().parse::<u32>().ok())
        else {
            continue;
        };
        let started = std::time::Instant::now();
        let answered =
            crate::freeze::around_frozen(&freezer, crate::freeze::FREEZE_WATCHDOG, || {
                crate::pep::request_data_checkpoint(lease, n)
            })
            .await;
        let reply = match answered {
            crate::freeze::Guarded::NotApplicable(r) | crate::freeze::Guarded::Held(r) => r,
            crate::freeze::Guarded::Skipped(why) => Err(crate::RuntimeError::Handler(why)),
        };
        match reply {
            Ok(hash) => {
                last = n;
                micros.push(started.elapsed().as_micros() as u64);
                stdin
                    .write_all(format!("ACK {n} {hash}\n").as_bytes())
                    .await
                    .map_err(|e| e.to_string())?;
            }
            Err(e) => {
                stdin
                    .write_all(format!("NACK {n} {e}\n").as_bytes())
                    .await
                    .map_err(|e| e.to_string())?;
            }
        }
    }
    let _ = child.wait().await;
    Ok((last, micros))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writer_task_text_parses() {
        let t = parse_writer_task("ad-spike-writer:/a/w.py:/d/app.db:wal:500").unwrap();
        assert_eq!(
            t,
            WriterTask {
                script: "/a/w.py".into(),
                db: "/d/app.db".into(),
                mode: "wal".into(),
                rows: 500,
                fill_mb: 0,
                edit_manifest: false
            }
        );
        let t = parse_writer_task("ad-spike-writer:/a:/b:journal:9:256:r7").unwrap();
        assert_eq!((t.fill_mb, t.edit_manifest), (256, true));
        assert!(parse_writer_task("ad-spike-writer:/a:/b:wal:9:1:zz").is_none());
        assert!(parse_writer_task("hello").is_none());
        assert!(parse_writer_task("ad-spike-writer:/a:/b:other:5").is_none());
        assert!(parse_writer_task("ad-spike-writer:/a:/b:wal:x").is_none());
    }
}
