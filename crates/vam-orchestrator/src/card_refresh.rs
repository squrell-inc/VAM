//! Card refresh runs (DB-R17 to DB-R33): the run source, the hourly cap and the host prompts.
//!
//! A refresh is a short run vamd starts for a pin's owner with `runs.source =
//! 'card_refresh:<pinId>'`. The route is `api/pin_refresh.rs`; the pin's state follows the run
//! through `pins::on_run_state` and the publish hook in `page_publish.rs`.

use crate::pins::PinRow;

/// What `runs.source` starts with for a card refresh run.
pub const SOURCE_PREFIX: &str = "card_refresh:";
/// A refresh run stops at 5 minutes of active time (DB-R28).
pub const MAX_RUN_SECS: i64 = 300;
/// Default `VAMD_CARD_REFRESH_PER_HOUR` (DB-R23).
pub const DEFAULT_PER_HOUR: usize = 4;
/// The hour the cap counts over, in seconds.
pub const WINDOW_SECS: i64 = 3600;

/// The cap: `VAMD_CARD_REFRESH_PER_HOUR` when it is a number, else 4.
pub fn per_hour_cap() -> usize {
    std::env::var("VAMD_CARD_REFRESH_PER_HOUR")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(DEFAULT_PER_HOUR)
}

/// `Some(Retry-After seconds)` when `times` (the start times of the pin's refresh runs inside the
/// window, oldest first) hold `cap` or more: the time until enough of them leave the hour for a
/// new run to fit, at least 1.
pub fn retry_after(times: &[i64], cap: usize, now: i64) -> Option<i64> {
    if times.len() < cap {
        return None;
    }
    let frees = times.get(times.len() - cap).copied().unwrap_or(now);
    Some((frees + WINDOW_SECS - now).max(1))
}

/// The host prompt of a page refresh (DB-R25): title, path, the maker's note and the instruction.
pub fn page_prompt(title: &str, path: &str, note: Option<&str>) -> String {
    let mut out = format!("Refresh your pinned page \"{title}\" (file {path}).");
    if let Some(note) = note.map(str::trim).filter(|n| !n.is_empty()) {
        out.push_str(&format!("\nHow to refresh it, from your own note: {note}"));
    }
    out.push_str(&format!(
        "\nTo refresh it, update the data, then call page_publish with the same path ({path})."
    ));
    out
}

/// The host prompt of a tool card refresh (DB-R26): the tool and the stored arguments.
pub fn tool_card_prompt(tool: &str, args_json: Option<&str>) -> String {
    let args = args_json.map(str::trim).filter(|a| !a.is_empty());
    match args {
        Some(args) => format!(
            "Refresh a pinned card: call the tool {tool} again with these arguments, exactly as \
             stored: {args}\nThen answer in one short line."
        ),
        None => format!(
            "Refresh a pinned card: call the tool {tool} again (no arguments were stored for \
             it).\nThen answer in one short line."
        ),
    }
}

/// Whether a pin can be refreshed at all (DB-R20).
pub fn refreshable(pin: &PinRow) -> bool {
    matches!(pin.kind.as_str(), "page" | "tool_card")
}

#[cfg(test)]
mod tests;
