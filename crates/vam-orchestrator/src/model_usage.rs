//! Usage and cost by provider or model over a UTC date range (MR-R26 to MR-R29).

use chrono::{Duration, NaiveDate};
use rusqlite::params;

use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

/// The longest range a read may span, in days.
pub const MAX_RANGE_DAYS: i64 = 366;
const DAY_SECONDS: i64 = 86_400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageBy {
    Provider,
    Model,
}

impl UsageBy {
    pub fn as_str(self) -> &'static str {
        match self {
            UsageBy::Provider => "provider",
            UsageBy::Model => "model",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UsageRow {
    pub provider: String,
    pub model_id: String,
    pub model: String,
    pub calls: i64,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub cost_micro: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageReport {
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub by: UsageBy,
    pub rows: Vec<UsageRow>,
    pub totals: UsageRow,
    pub unpriced_calls: i64,
}

fn invalid(message: String) -> OrchestratorError {
    OrchestratorError::InvalidContract(message)
}

fn parse_day(field: &str, value: &str) -> Result<NaiveDate, OrchestratorError> {
    let well_formed = value.len() == 10
        && value.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        });
    well_formed
        .then(|| NaiveDate::parse_from_str(value, "%Y-%m-%d").ok())
        .flatten()
        .ok_or_else(|| invalid(format!("{field} must be a date as YYYY-MM-DD")))
}

/// Reads the query: the last 30 UTC days ending `today` and `by=provider` when left out
/// (MR-R27); a bad value names its field (MR-R28).
pub fn parse_query(
    from: Option<&str>,
    to: Option<&str>,
    by: Option<&str>,
    today: NaiveDate,
) -> Result<(NaiveDate, NaiveDate, UsageBy), OrchestratorError> {
    fn blank(v: Option<&str>) -> Option<&str> {
        v.map(str::trim).filter(|v| !v.is_empty())
    }
    let to_day = match blank(to) {
        Some(v) => parse_day("to", v)?,
        None => today,
    };
    let from_day = match blank(from) {
        Some(v) => parse_day("from", v)?,
        None => to_day - Duration::days(29),
    };
    let by = match blank(by) {
        None | Some("provider") => UsageBy::Provider,
        Some("model") => UsageBy::Model,
        Some(_) => return Err(invalid("by must be provider or model".to_string())),
    };
    if from_day > to_day {
        return Err(invalid("from must not be after to".to_string()));
    }
    if (to_day - from_day).num_days() + 1 > MAX_RANGE_DAYS {
        return Err(invalid(format!(
            "from and to span more than {MAX_RANGE_DAYS} days"
        )));
    }
    Ok((from_day, to_day, by))
}

pub fn utc_today() -> NaiveDate {
    chrono::DateTime::from_timestamp(crate::catalog::unix_timestamp(), 0)
        .map(|t| t.date_naive())
        .unwrap_or_default()
}

fn day_start(day: NaiveDate) -> i64 {
    day.and_hms_opt(0, 0, 0)
        .map(|t| t.and_utc().timestamp())
        .unwrap_or(0)
}

impl SqliteWorkflowStore {
    /// Sums `run_models` rows whose `first_at` falls on the UTC days `from` to `to` inclusive.
    pub fn model_usage(
        &self,
        from: NaiveDate,
        to: NaiveDate,
        by: UsageBy,
    ) -> Result<UsageReport, OrchestratorError> {
        let start = day_start(from);
        let end = day_start(to) + DAY_SECONDS;
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let sql = match by {
            UsageBy::Provider => {
                "SELECT provider, '', '', SUM(calls), SUM(prompt_tokens),
                        SUM(completion_tokens), SUM(cost_micro)
                 FROM run_models WHERE first_at >= ?1 AND first_at < ?2
                 GROUP BY provider ORDER BY SUM(cost_micro) DESC, provider"
            }
            UsageBy::Model => {
                "SELECT provider, model_id, model, SUM(calls), SUM(prompt_tokens),
                        SUM(completion_tokens), SUM(cost_micro)
                 FROM run_models WHERE first_at >= ?1 AND first_at < ?2
                 GROUP BY provider, model_id, model
                 ORDER BY SUM(cost_micro) DESC, provider, model_id, model"
            }
        };
        let mut statement = connection.prepare(sql)?;
        let rows = statement
            .query_map(params![start, end], |row| {
                Ok(UsageRow {
                    provider: row.get(0)?,
                    model_id: row.get(1)?,
                    model: row.get(2)?,
                    calls: row.get(3)?,
                    prompt_tokens: row.get(4)?,
                    completion_tokens: row.get(5)?,
                    cost_micro: row.get(6)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let unpriced_calls: i64 = connection.query_row(
            "SELECT IFNULL(SUM(calls), 0) FROM run_models
             WHERE first_at >= ?1 AND first_at < ?2 AND cost_micro = 0 AND model_id = ''",
            params![start, end],
            |row| row.get(0),
        )?;
        let mut totals = UsageRow::default();
        for row in &rows {
            totals.calls += row.calls;
            totals.prompt_tokens += row.prompt_tokens;
            totals.completion_tokens += row.completion_tokens;
            totals.cost_micro += row.cost_micro;
        }
        Ok(UsageReport {
            from,
            to,
            by,
            rows,
            totals,
            unpriced_calls,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run_facts::ModelUsage;

    fn store() -> SqliteWorkflowStore {
        SqliteWorkflowStore::in_memory().unwrap()
    }

    fn put(
        store: &SqliteWorkflowStore,
        run: &str,
        provider: &str,
        id: &str,
        model: &str,
        cost: i64,
    ) {
        store
            .record_model_usage(&ModelUsage {
                run_id: run,
                model_id: id,
                model,
                provider,
                endpoint_host: "h",
                prompt_tokens: 10,
                completion_tokens: 5,
                cost_micro: cost,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                cache_reported: false,
                role: "main",
                review: None,
            })
            .unwrap();
    }

    fn today() -> NaiveDate {
        utc_today()
    }

    #[test]
    fn unpriced_rows_are_counted() {
        let store = store();
        put(&store, "r1", "mock", "", "old", 0);
        put(&store, "r1", "mock", "", "old", 0);
        put(&store, "r2", "mock", "mock-model", "mock-model", 0);
        put(&store, "r3", "anthropic", "claude", "claude", 700);
        let report = store.model_usage(today(), today(), UsageBy::Model).unwrap();
        assert_eq!(report.unpriced_calls, 2);
        assert_eq!(report.totals.calls, 4);
        assert_eq!(report.totals.cost_micro, 700);
    }

    #[test]
    fn usage_sums_by_provider_or_model_highest_cost_first() {
        let store = store();
        put(&store, "r1", "anthropic", "a", "a", 100);
        put(&store, "r2", "anthropic", "b", "b", 300);
        put(&store, "r3", "openai", "c", "c", 200);
        let by_provider = store
            .model_usage(today(), today(), UsageBy::Provider)
            .unwrap();
        let names: Vec<_> = by_provider
            .rows
            .iter()
            .map(|r| r.provider.as_str())
            .collect();
        assert_eq!(names, ["anthropic", "openai"]);
        assert_eq!(by_provider.rows[0].cost_micro, 400);
        assert!(by_provider.rows[0].model.is_empty());
        let by_model = store.model_usage(today(), today(), UsageBy::Model).unwrap();
        let models: Vec<_> = by_model.rows.iter().map(|r| r.model.as_str()).collect();
        assert_eq!(models, ["b", "c", "a"]);
    }

    #[test]
    fn usage_counts_the_utc_day_of_the_first_call() {
        let store = store();
        put(&store, "r1", "p", "a", "a", 100);
        let yesterday = today() - Duration::days(1);
        let none = store
            .model_usage(yesterday - Duration::days(5), yesterday, UsageBy::Provider)
            .unwrap();
        assert!(none.rows.is_empty());
        let tomorrow = today() + Duration::days(1);
        let some = store
            .model_usage(yesterday, tomorrow, UsageBy::Provider)
            .unwrap();
        assert_eq!(some.totals.calls, 1);
    }

    #[test]
    fn the_query_defaults_and_refuses_bad_values() {
        let t = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();
        let (from, to, by) = parse_query(None, None, None, t).unwrap();
        assert_eq!(
            (from.to_string(), to, by),
            ("2026-11-08".into(), t, UsageBy::Provider)
        );
        let message = |r: Result<_, OrchestratorError>| match r {
            Err(e) => e.to_string(),
            Ok(_) => String::new(),
        };
        assert!(message(parse_query(Some("2026-13-01"), None, None, t)).contains("from"));
        assert!(message(parse_query(None, Some("12/01/2026"), None, t)).contains("to"));
        assert!(
            message(parse_query(Some("2026-12-05"), Some("2026-12-01"), None, t)).contains("from")
        );
        assert!(
            message(parse_query(Some("2025-01-01"), Some("2026-12-01"), None, t)).contains("366")
        );
        assert!(message(parse_query(None, None, Some("user"), t)).contains("by"));
        assert!(parse_query(Some("2026-01-01"), Some("2026-12-02"), Some("model"), t).is_ok());
    }
}
