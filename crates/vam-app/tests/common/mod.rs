//! Requests for the tests: a small to-do app with one or more files of its own.

use std::sync::Arc;

use vam_app::Run;
use vam_spec::app_core::{CoreAnswer, CoreAsk, CoreRequest};

pub const TABLES: &str = "\
create table todo (
  id integer primary key,
  title text not null,
  done integer not null default 0 check (done in (0, 1))
);
";
pub const QUERIES: &str = "-- name: todos :many\nselect id, title from todo order by id;\n";
pub const ACTIONS: &str = "\
-- name: add (title: text) :free
insert into todo (title) values (:title);
";

/// The to-do app with these files in place of its own.
pub fn request(files: &[(&str, &str)], ask: CoreAsk) -> CoreRequest {
    let own = [
        ("app.blocks", ""),
        ("queries.sql", QUERIES),
        ("actions.sql", ACTIONS),
        ("tables.sql", TABLES),
    ];
    CoreRequest {
        files: own
            .iter()
            .chain(files)
            .map(|(name, text)| (name.to_string(), text.to_string()))
            .collect(),
        ask,
        limit_ms: 30_000,
    }
}

pub fn answer(request: &CoreRequest) -> CoreAnswer {
    let run = Arc::new(Run::new(vam_app::time_limit(request)));
    vam_app::answer(request, &run)
}

/// The faults of an answer, each as one sentence.
pub fn faults(answer: &CoreAnswer) -> Vec<String> {
    assert!(!answer.ok, "{answer:?}");
    assert_eq!(answer.state, None);
    let error = answer.error.as_ref().unwrap();
    assert_eq!(error.code, "app_faults", "{answer:?}");
    let faults = &answer.core.as_ref().unwrap().faults;
    assert_eq!(error.message, faults[0].to_string());
    faults.iter().map(ToString::to_string).collect()
}
