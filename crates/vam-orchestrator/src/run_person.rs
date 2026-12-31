//! How an app is told who pressed (team-apps TA-R179), and the run input that gives a test of an
//! app the person of the run (TA-R181). The host alone writes the input, for each task anew.

use prost_types::{value::Kind, Struct, Value};

use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

/// Run-input string with the person of the run (host-owned).
pub(crate) const FIELD: &str = "run_person";

/// `Asha Rao (asha)`, or `asha` for a person without a display name. Display names are not
/// unique, so the login name is always there.
pub(crate) fn name_of(
    store: &SqliteWorkflowStore,
    user_id: &str,
) -> Result<String, OrchestratorError> {
    let user = store.get_user(user_id)?;
    let display = user.display_name.filter(|name| !name.trim().is_empty());
    Ok(match display {
        Some(display) => format!("{display} ({})", user.username),
        None => user.username,
    })
}

/// The inputs of the task about to start: any earlier value dropped, then the owner of the run.
/// A person who can't be read leaves no field.
pub(crate) fn apply(
    store: &SqliteWorkflowStore,
    run_id: &str,
    inputs: Option<Struct>,
) -> Option<Struct> {
    let mut inputs = inputs;
    if let Some(fields) = inputs.as_mut() {
        fields.fields.remove(FIELD);
    }
    let person = store
        .run_owner_user_id(run_id)
        .and_then(|owner| name_of(store, &owner));
    let Ok(person) = person else {
        return inputs;
    };
    let mut merged = inputs.unwrap_or_default();
    let value = Value {
        kind: Some(Kind::StringValue(person)),
    };
    merged.fields.insert(FIELD.to_string(), value);
    Some(merged)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::users::UserRole;

    #[test]
    fn a_person_is_the_display_name_with_the_login_name() {
        let store = SqliteWorkflowStore::open(":memory:").unwrap();
        store
            .create_user_with_role("asha", "asha", UserRole::Publisher)
            .unwrap();
        assert_eq!(name_of(&store, "asha").unwrap(), "asha");
        // Whatever somebody calls themselves is only text, beside their own login name.
        store
            .set_display_name("asha", Some("Robert'); drop table--"))
            .unwrap();
        assert_eq!(
            name_of(&store, "asha").unwrap(),
            "Robert'); drop table-- (asha)"
        );
        assert!(name_of(&store, "nobody").is_err());
    }

    #[test]
    fn a_callers_own_person_of_the_run_is_dropped() {
        let store = SqliteWorkflowStore::open(":memory:").unwrap();
        let mut sent = Struct::default();
        let value = Value {
            kind: Some(Kind::StringValue("Somebody".into())),
        };
        sent.fields.insert(FIELD.into(), value);
        let got = apply(&store, "no-such-run", Some(sent)).unwrap();
        assert!(got.fields.is_empty());
    }
}
