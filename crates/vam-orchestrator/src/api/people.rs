//! `GET /v1/people?q=` (ask-colleague AC-R19 to AC-R21): find a colleague by name to tag.
//!
//! `runs:write`, so an App key never reaches it (the narrowing layer has no row for it). Up to
//! five active users where each word of `q` starts the username or a white-space word of their
//! display name, ignoring letter case; never the caller, a deactivated user, the seeded `operator` and
//! `local` rows or a `marketplace:` row. Labels are read now, never copied.

use std::sync::OnceLock;
use std::time::Instant;

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use rusqlite::params;
use serde::Deserialize;

use crate::api::auth::AuthContext;
use crate::api::error::ApiError;
use crate::api::rate_limit::{self, PerUserLimiter};
use crate::api::{ensure_ready, json_http_response, AppState};
use crate::error::OrchestratorError;
use crate::users::{UserRole, LOCAL_USER_ID, OPERATOR_USER_ID};
use crate::workflow::SqliteWorkflowStore;

pub const ENV_PEOPLE_PER_MINUTE: &str = "VAMD_PEOPLE_PER_MINUTE";
pub const DEFAULT_PEOPLE_PER_MINUTE: u32 = 60;
pub const MIN_Q_CHARS: usize = 2;
pub const MAX_Q_CHARS: usize = 64;
pub const MAX_PEOPLE: usize = 5;

static PER_MINUTE: OnceLock<u32> = OnceLock::new();

/// Read once; vamd calls this at start so an invalid value warns there.
pub fn per_minute() -> u32 {
    *PER_MINUTE.get_or_init(|| {
        crate::mentions::limit_from_env(ENV_PEOPLE_PER_MINUTE, DEFAULT_PEOPLE_PER_MINUTE)
    })
}

static LIMITER: OnceLock<PerUserLimiter> = OnceLock::new();

fn limiter() -> &'static PerUserLimiter {
    LIMITER.get_or_init(PerUserLimiter::new)
}

#[derive(Debug, Deserialize)]
pub struct PeopleQuery {
    q: Option<String>,
}

/// One match, before it is shown.
struct Candidate {
    user_id: String,
    username: String,
    label: String,
    role: String,
}

/// Whether every white-space word of `q_lower` (lower case) starts `username` or some word of
/// `display_name`, ignoring letter case and the order of the words.
fn matches(q_lower: &str, username: &str, display_name: Option<&str>) -> bool {
    let parts: Vec<String> = std::iter::once(username)
        .chain(display_name.unwrap_or_default().split_whitespace())
        .map(str::to_lowercase)
        .collect();
    q_lower
        .split_whitespace()
        .all(|word| parts.iter().any(|part| part.starts_with(word)))
}

/// `%` and `_` in `q` are literal in the SQL prefilter.
fn like_escape(q: &str) -> String {
    let mut out = String::with_capacity(q.len());
    for c in q.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The people `q` finds for `caller`, in label then username order, at most [`MAX_PEOPLE`]. `q`
/// is already trimmed and within bounds.
fn find(
    store: &SqliteWorkflowStore,
    caller: &str,
    q: &str,
) -> Result<Vec<Candidate>, OrchestratorError> {
    let q_lower = q.to_lowercase();
    let connection = store
        .connection
        .lock()
        .map_err(|_| OrchestratorError::StorageUnavailable)?;
    // SQL prefilter on the first word: LIKE is case-insensitive for ASCII only, so a non-ASCII
    // word scans every active user and Rust makes the final decision.
    let first = q.split_whitespace().next().unwrap_or_default();
    let like = if first.is_ascii() {
        format!("%{}%", like_escape(first))
    } else {
        "%".to_string()
    };
    let mut stmt = connection.prepare(
        "SELECT user_id, username, display_name, role FROM users
         WHERE deactivated_at IS NULL
           AND user_id != ?1 AND user_id != ?2 AND user_id != ?3
           AND user_id NOT LIKE 'marketplace:%'
           AND (username LIKE ?4 ESCAPE '\\' OR display_name LIKE ?4 ESCAPE '\\')",
    )?;
    let rows = stmt
        .query_map(
            params![caller, OPERATOR_USER_ID, LOCAL_USER_ID, like],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )?
        .collect::<Result<Vec<_>, _>>()?;
    let mut found: Vec<Candidate> = rows
        .into_iter()
        .filter(|(_, username, name, _)| matches(&q_lower, username, name.as_deref()))
        .map(|(user_id, username, name, role)| Candidate {
            label: name
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| username.clone()),
            user_id,
            username,
            role,
        })
        .collect();
    found.sort_by_key(|c| (c.label.to_lowercase(), c.username.to_lowercase()));
    found.truncate(MAX_PEOPLE);
    Ok(found)
}

/// The answer body for `candidates`: `hasAssistant` is true when the primary agent resolves for
/// the person (PA1), with their own admin flag.
fn answer(store: &SqliteWorkflowStore, candidates: &[Candidate]) -> serde_json::Value {
    let people: Vec<serde_json::Value> = candidates
        .iter()
        .map(|c| {
            let admin = c.role == UserRole::OrgAdmin.as_str();
            let has_assistant = crate::primary_agent::resolve_primary(store, &c.user_id, admin)
                .ok()
                .flatten()
                .is_some();
            serde_json::json!({
                "userId": c.user_id,
                "label": c.label,
                "username": c.username,
                "hasAssistant": has_assistant,
            })
        })
        .collect();
    serde_json::json!({ "people": people })
}

/// Validates `q`: trimmed, 2 to 64 characters.
pub(crate) fn check_q(raw: Option<&str>) -> Result<String, OrchestratorError> {
    let q = raw.unwrap_or("").trim();
    let n = q.chars().count();
    if !(MIN_Q_CHARS..=MAX_Q_CHARS).contains(&n) {
        return Err(OrchestratorError::InvalidContract(format!(
            "q must be {MIN_Q_CHARS} to {MAX_Q_CHARS} characters"
        )));
    }
    Ok(q.to_string())
}

pub async fn list_people(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<PeopleQuery>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "ListPeople", "runs:write")?;
    let caller = auth.owner_user_id().to_string();
    if let Err(refusal) = limiter().try_take(
        &caller,
        per_minute(),
        rate_limit::REASON_PEOPLE,
        Instant::now(),
    ) {
        return Ok(rate_limit::refuse(&refusal));
    }
    let q = check_q(query.q.as_deref())?;
    let found = find(&state.store, &caller, &q)?;
    let body = answer(&state.store, &found);
    Ok(json_http_response(StatusCode::OK, body.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn q_is_trimmed_and_two_to_sixty_four_characters() {
        assert_eq!(check_q(Some("  ra ")).unwrap(), "ra");
        for bad in [
            None,
            Some(""),
            Some("n"),
            Some(" n "),
            Some(&"x".repeat(65)[..]),
        ] {
            assert!(
                matches!(check_q(bad), Err(OrchestratorError::InvalidContract(_))),
                "{bad:?}"
            );
        }
        assert!(check_q(Some(&"x".repeat(64))).is_ok());
    }

    #[test]
    fn a_word_of_the_display_name_or_the_username_prefix_matches_ignoring_case() {
        assert!(matches("ra", "ada", Some("Ada Rao")));
        assert!(matches("ad", "ada", Some("Ada Rao")));
        assert!(matches("ad", "ada", None));
        assert!(matches("bo", "BOB", None));
        assert!(
            !matches("ao", "ada", Some("Ada Rao")),
            "a prefix, not a suffix"
        );
        assert!(!matches("da", "ada", None));
        assert_eq!(like_escape("50%_x\\"), "50\\%\\_x\\\\");
    }

    #[test]
    fn every_word_of_a_full_name_matches_in_any_order() {
        for q in ["ada rao", "rao ada", "ad ra", "ada  rao"] {
            assert!(matches(q, "arao", Some("Ada Rao")), "{q}");
        }
        assert!(matches("arao ada", "arao", Some("Ada Rao")));
        assert!(!matches("ada king", "arao", Some("Ada Rao")));
    }

    #[test]
    fn people_list_is_rate_limited_per_user() {
        let limiter = PerUserLimiter::new();
        let now = Instant::now();
        for _ in 0..60 {
            limiter
                .try_take("usr_a", 60, rate_limit::REASON_PEOPLE, now)
                .unwrap();
        }
        let refusal = limiter
            .try_take("usr_a", 60, rate_limit::REASON_PEOPLE, now)
            .unwrap_err();
        assert_eq!(refusal.reason, "people-rate");
        assert!(refusal.retry_after_secs >= 1);
        // Another user has a bucket of their own, and a minute later the first is served again.
        limiter
            .try_take("usr_b", 60, rate_limit::REASON_PEOPLE, now)
            .unwrap();
        limiter
            .try_take(
                "usr_a",
                60,
                rate_limit::REASON_PEOPLE,
                now + std::time::Duration::from_secs(61),
            )
            .unwrap();
        // The response carries the existing 429 headers.
        let response = rate_limit::refuse(&refusal);
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(response
            .headers()
            .contains_key(axum::http::header::RETRY_AFTER));
        assert_eq!(
            response.headers().get(rate_limit::REASON_HEADER).unwrap(),
            "people-rate"
        );
        // The limit follows the override.
        let small = PerUserLimiter::new();
        small.try_take("u", 2, "r", now).unwrap();
        small.try_take("u", 2, "r", now).unwrap();
        assert!(small.try_take("u", 2, "r", now).is_err());
    }
}
