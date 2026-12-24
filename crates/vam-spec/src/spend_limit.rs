//! Spend limits: the texts vamd and the guest share. Token ceilings (harness hardening HH7)
//! and the money limit per run.
//!
//! vamd refuses a model call of a run at its `loop.maxRunTokens` with a message that starts with
//! [`RUN_TOKEN_CEILING`], and a job step's call at its `loop.maxStepTokens` with one that starts with
//! [`JOB_STEP_TOKEN_CEILING`] (HH-R73, HH-R77). The guest ends the run on the first, with
//! [`stop_text`] (HH-R76); the second is an ordinary failed job request, which ends job mode
//! (LV-R24). A call of a run at its money limit is refused with a message that starts with
//! [`RUN_MONEY_LIMIT`]; the guest ends the run on it, with [`money_stop_text`].

/// Shared prefix of a run ceiling refusal.
pub const RUN_TOKEN_CEILING: &str = "run_token_ceiling:";
/// Shared prefix of a money limit refusal.
pub const RUN_MONEY_LIMIT: &str = "run_money_limit:";
/// Shared prefix of a job step ceiling refusal.
pub const JOB_STEP_TOKEN_CEILING: &str = "job_step_token_ceiling:";
/// Denial subject of a run ceiling refusal (HH-R78).
pub const RUN_CEILING_SUBJECT: &str = "run token ceiling";
/// Denial subject of a job step ceiling refusal (HH-R78).
pub const STEP_CEILING_SUBJECT: &str = "job step token ceiling";

/// `run_token_ceiling: run token ceiling reached (<used> of <ceiling> tokens)`.
pub fn run_ceiling_message(used: u64, ceiling: u64) -> String {
    format!("{RUN_TOKEN_CEILING} run token ceiling reached ({used} of {ceiling} tokens)")
}

/// `job_step_token_ceiling: job step token ceiling reached (<used> of <ceiling> tokens)`.
pub fn step_ceiling_message(used: u64, ceiling: u64) -> String {
    format!("{JOB_STEP_TOKEN_CEILING} job step token ceiling reached ({used} of {ceiling} tokens)")
}

/// The ceiling a run ceiling refusal names, when `message` is one.
pub fn run_ceiling_of(message: &str) -> Option<u64> {
    let rest = message.strip_prefix(RUN_TOKEN_CEILING)?;
    let inner = rest.rsplit_once('(')?.1;
    let ceiling = inner.split(" of ").nth(1)?.strip_suffix(" tokens)")?;
    ceiling.trim().parse().ok()
}

/// The run's error when it stopped at its ceiling (HH-R76).
pub fn stop_text(ceiling: u64) -> String {
    format!("Stopped: this run reached its token ceiling of {ceiling} tokens.")
}

/// `$5.00`, or `EUR 5.00`: two decimals, up to six when the amount needs them.
fn money_amount(currency: &str, micro: i64) -> String {
    let sign = if micro < 0 { "-" } else { "" };
    let abs = micro.unsigned_abs();
    let mut fraction = format!("{:06}", abs % 1_000_000);
    while fraction.len() > 2 && fraction.ends_with('0') {
        fraction.pop();
    }
    let unit = match currency {
        "" | "USD" => "$".to_string(),
        code => format!("{code} "),
    };
    format!("{sign}{unit}{}.{fraction}", abs / 1_000_000)
}

/// `run_money_limit: Stopped: this run reached its money limit of $5.00.`
pub fn money_limit_message(currency: &str, limit_micro: i64) -> String {
    format!(
        "{RUN_MONEY_LIMIT} Stopped: this run reached its money limit of {}.",
        money_amount(currency, limit_micro)
    )
}

/// The run's error when it stopped at its money limit, when `message` is such a refusal.
pub fn money_stop_text(message: &str) -> Option<&str> {
    message.strip_prefix(RUN_MONEY_LIMIT).map(str::trim_start)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_carry_their_prefix_and_the_ceiling_reads_back() {
        let m = run_ceiling_message(120_000, 100_000);
        assert_eq!(
            m,
            "run_token_ceiling: run token ceiling reached (120000 of 100000 tokens)"
        );
        assert_eq!(run_ceiling_of(&m), Some(100_000));
        let s = step_ceiling_message(25_000, 20_000);
        assert!(s.starts_with(JOB_STEP_TOKEN_CEILING));
        assert_eq!(run_ceiling_of(&s), None);
        assert_eq!(run_ceiling_of("run_token_ceiling: garbled"), None);
        assert_eq!(
            stop_text(100_000),
            "Stopped: this run reached its token ceiling of 100000 tokens."
        );
    }

    #[test]
    fn the_money_limit_message_names_the_amount() {
        let m = money_limit_message("USD", 5_000_000);
        assert_eq!(
            m,
            "run_money_limit: Stopped: this run reached its money limit of $5.00."
        );
        assert_eq!(
            money_stop_text(&m),
            Some("Stopped: this run reached its money limit of $5.00.")
        );
        for (micro, amount) in [
            (0, "$0.00"),
            (10_000, "$0.01"),
            (500_000, "$0.50"),
            (12_345, "$0.012345"),
            (1_230_000, "$1.23"),
            (10_000_000_000, "$10000.00"),
        ] {
            assert!(money_limit_message("USD", micro).ends_with(&format!(" of {amount}.")));
        }
        assert!(money_limit_message("EUR", 5_000_000).ends_with(" of EUR 5.00."));
        assert_eq!(money_stop_text("run_token_ceiling: reached"), None);
    }
}
