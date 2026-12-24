//! The node's voice setting: on or off, the model that hears, how it listens and the model that
//! fixes the words (VI-R6), and why voice is not ready for a caller (VI-R7). One row in
//! `node_voice`; no row is voice off.

use rusqlite::{params, Connection, OptionalExtension};

use crate::error::OrchestratorError;
use crate::model_records::{valid_model_id, ModelRow};
use crate::workflow::SqliteWorkflowStore;

/// The one way of listening this version has: the whole recording, after Stop.
pub const HEAR_AS_RECORDING: &str = "recording";
/// Ways of listening that later versions add.
const HEAR_AS_LATER: [&str; 2] = ["live", "chat"];

const VOICE_OFF: &str = "Voice is off.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceSetting {
    pub enabled: bool,
    /// Record id of the model that hears; empty for none.
    pub hear_model: String,
    pub hear_as: String,
    /// Record id of the model that fixes the words; empty for no fixing.
    pub fix_model: String,
}

impl Default for VoiceSetting {
    fn default() -> Self {
        Self {
            enabled: false,
            hear_model: String::new(),
            hear_as: HEAR_AS_RECORDING.to_string(),
            fix_model: String::new(),
        }
    }
}

impl VoiceSetting {
    fn changed_fields(&self, before: &VoiceSetting) -> Vec<&'static str> {
        [
            ("enabled", self.enabled != before.enabled),
            ("hearModel", self.hear_model != before.hear_model),
            ("hearAs", self.hear_as != before.hear_as),
            ("fixModel", self.fix_model != before.fix_model),
        ]
        .into_iter()
        .filter_map(|(name, changed)| changed.then_some(name))
        .collect()
    }

    /// Refuses a setting that can't work, naming the field (VI-R6). A missing key is no reason:
    /// keys differ per person. With voice off the records are not checked, so it can always be
    /// turned off.
    pub fn validate(
        &self,
        records: &[ModelRow],
        scripted_mocks: bool,
    ) -> Result<(), OrchestratorError> {
        let refuse = |message: String| Err(OrchestratorError::InvalidContract(message));
        if HEAR_AS_LATER.contains(&self.hear_as.as_str()) {
            return refuse(format!(
                "hearAs '{}' is not available yet: use recording",
                self.hear_as
            ));
        }
        if self.hear_as != HEAR_AS_RECORDING {
            return refuse("hearAs must be recording".to_string());
        }
        for (field, id) in [
            ("hearModel", &self.hear_model),
            ("fixModel", &self.fix_model),
        ] {
            if !id.is_empty() && !valid_model_id(id) {
                return refuse(format!("{field} must be the id of a model record"));
            }
        }
        if !self.enabled {
            return Ok(());
        }
        let find = |id: &str| records.iter().find(|r| r.id == id);
        if let Some(problem) = self.problem(find(&self.hear_model), scripted_mocks, true) {
            return refuse(problem);
        }
        if !self.fix_model.is_empty() {
            if let Some(problem) = self.fix_problem(find(&self.fix_model), scripted_mocks, true) {
                return refuse(problem);
            }
        }
        Ok(())
    }

    /// Why words can't be fixed now, as [`Self::problem`] says it for hearing: the first that
    /// holds, `None` when they can (VI-R201). `record` is the effective record of `fix_model`. The
    /// model that hears plays no part.
    pub fn fix_problem(
        &self,
        record: Option<&ModelRow>,
        scripted_mocks: bool,
        has_key: bool,
    ) -> Option<String> {
        let id = &self.fix_model;
        if !self.enabled {
            return Some(VOICE_OFF.to_string());
        }
        if id.is_empty() {
            return Some("No fixing model is chosen.".to_string());
        }
        let Some(record) = record else {
            return Some(format!(
                "The fixing model '{id}' is no longer in the model list."
            ));
        };
        if !record.enabled {
            return Some(format!("The fixing model '{id}' is turned off."));
        }
        if !record.can_chat() {
            return Some(format!("The model '{id}' can't fix text."));
        }
        let provider = record.provider.as_str();
        let mock = is_mock(record) && scripted_mocks;
        if !mock && !vam_inference::voice::fix::fixes_words(provider) {
            return Some(format!("Fixing does not work with {provider} yet."));
        }
        if !mock && !has_key {
            return Some(missing_key(provider));
        }
        None
    }

    /// Why voice does not work now, in a sentence a person can read: the first that holds, `None`
    /// when voice is ready. `record` is the effective record of `hear_model`; `has_key` says that
    /// the caller or the organization has the provider's key.
    pub fn problem(
        &self,
        record: Option<&ModelRow>,
        scripted_mocks: bool,
        has_key: bool,
    ) -> Option<String> {
        let id = &self.hear_model;
        if !self.enabled {
            return Some(VOICE_OFF.to_string());
        }
        if id.is_empty() {
            return Some("No voice model is chosen.".to_string());
        }
        let Some(record) = record else {
            return Some(format!(
                "The voice model '{id}' is no longer in the model list."
            ));
        };
        if !record.enabled {
            return Some(format!("The voice model '{id}' is turned off."));
        }
        if !record.reads("audio") || !record.makes("text") {
            return Some(format!("The model '{id}' can't turn sound into text."));
        }
        let provider = record.provider.as_str();
        let mock = is_mock(record) && scripted_mocks;
        if !mock && !vam_inference::voice::hears_recordings(provider) {
            return Some(format!("Voice does not work with {provider} yet."));
        }
        if !mock && !has_key {
            return Some(missing_key(provider));
        }
        None
    }
}

/// The scripted provider, which needs no key.
pub fn is_mock(record: &ModelRow) -> bool {
    record.provider == vam_inference::voice::MOCK_PROVIDER
}

pub fn missing_key(provider: &str) -> String {
    format!("There is no key for {provider}.")
}

fn read(connection: &Connection) -> Result<VoiceSetting, OrchestratorError> {
    Ok(connection
        .query_row(
            "SELECT enabled, hear_model, hear_as, fix_model FROM node_voice WHERE id = 1",
            [],
            |row| {
                Ok(VoiceSetting {
                    enabled: row.get::<_, i64>(0)? != 0,
                    hear_model: row.get(1)?,
                    hear_as: row.get(2)?,
                    fix_model: row.get(3)?,
                })
            },
        )
        .optional()?
        .unwrap_or_default())
}

impl SqliteWorkflowStore {
    /// The voice setting; voice off when it was never set.
    pub fn node_voice(&self) -> Result<VoiceSetting, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        read(&connection)
    }

    /// Replaces the whole setting and writes the audit event with the names of the fields that
    /// changed. The caller has validated it.
    pub fn put_node_voice(
        &self,
        by: &str,
        setting: &VoiceSetting,
        now: i64,
    ) -> Result<(), OrchestratorError> {
        let changed = {
            let connection = self
                .connection
                .lock()
                .map_err(|_| OrchestratorError::StorageUnavailable)?;
            let before = read(&connection)?;
            connection.execute(
                "INSERT INTO node_voice
                    (id, enabled, hear_model, hear_as, fix_model, updated_at, updated_by)
                 VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(id) DO UPDATE SET
                    enabled = excluded.enabled, hear_model = excluded.hear_model,
                    hear_as = excluded.hear_as, fix_model = excluded.fix_model,
                    updated_at = excluded.updated_at, updated_by = excluded.updated_by",
                params![
                    setting.enabled as i64,
                    setting.hear_model,
                    setting.hear_as,
                    setting.fix_model,
                    now,
                    by
                ],
            )?;
            setting.changed_fields(&before)
        };
        let payload = serde_json::json!({ "action": "put", "changedFields": changed });
        self.record_identity_audit_event(by, "vam.v1.voice.put", payload.to_string().as_bytes())
    }

    /// Where recordings are sent. Only tests set another place (VI1, notes for the build).
    pub fn voice_target(&self) -> vam_inference::voice::VoiceTarget {
        self.voice_target
            .read()
            .map(|t| t.clone())
            .unwrap_or_default()
    }

    /// Sends recordings to a stand-in provider, or gives a call less time. For tests only: no
    /// route, setting or environment variable reaches it.
    #[doc(hidden)]
    pub fn set_voice_target_for_tests(&self, target: vam_inference::voice::VoiceTarget) {
        if let Ok(mut held) = self.voice_target.write() {
            *held = target;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ears(provider: &str) -> ModelRow {
        let mut row = ModelRow::from_builtin(&vam_inference::ModelCatalogEntry::default());
        row.id = "ears".into();
        row.model_name = "acme/ears".into();
        row.provider = provider.into();
        row.input_modalities = vec!["audio".into()];
        row
    }

    fn on(hear: &str) -> VoiceSetting {
        VoiceSetting {
            enabled: true,
            hear_model: hear.into(),
            ..Default::default()
        }
    }

    #[test]
    fn the_first_problem_wins() {
        // Everything is wrong at first; each step puts one thing right, from the top.
        let mut setting = VoiceSetting::default();
        let mut record = ears("anthropic");
        record.enabled = false;
        record.input_modalities = vec!["text".into()];
        let mut held = false;
        let say = |s: &VoiceSetting, r: Option<&ModelRow>, key| {
            s.problem(r, false, key).unwrap_or_default()
        };
        assert_eq!(say(&setting, None, held), "Voice is off.");
        setting.enabled = true;
        assert_eq!(say(&setting, None, held), "No voice model is chosen.");
        setting.hear_model = "ears".into();
        assert_eq!(
            say(&setting, None, held),
            "The voice model 'ears' is no longer in the model list."
        );
        assert_eq!(
            say(&setting, Some(&record), held),
            "The voice model 'ears' is turned off."
        );
        record.enabled = true;
        let deaf = "The model 'ears' can't turn sound into text.";
        assert_eq!(say(&setting, Some(&record), held), deaf);
        record.input_modalities = vec!["audio".into()];
        record.output_modalities = vec!["audio".into()];
        assert_eq!(say(&setting, Some(&record), held), deaf);
        record.output_modalities = vec!["text".into()];
        assert_eq!(
            say(&setting, Some(&record), held),
            "Voice does not work with anthropic yet."
        );
        for provider in ["vercel", "openai", "openrouter"] {
            record.provider = provider.into();
            assert_eq!(
                say(&setting, Some(&record), held),
                format!("There is no key for {provider}.")
            );
        }
        held = true;
        assert_eq!(setting.problem(Some(&record), false, held), None);
        // The mock works on a scripted node only, and needs no key.
        record.provider = "mock".into();
        assert_eq!(
            say(&setting, Some(&record), true),
            "Voice does not work with mock yet."
        );
        assert_eq!(setting.problem(Some(&record), true, false), None);
    }

    #[test]
    fn the_first_reason_not_to_fix_wins() {
        let mut setting = VoiceSetting::default();
        let mut record = ears("zai");
        record.id = "pen".into();
        record.enabled = false;
        let say = |s: &VoiceSetting, r: Option<&ModelRow>, key| {
            s.fix_problem(r, false, key).unwrap_or_default()
        };
        assert_eq!(say(&setting, None, false), "Voice is off.");
        setting.enabled = true;
        assert_eq!(say(&setting, None, false), "No fixing model is chosen.");
        setting.fix_model = "pen".into();
        assert_eq!(
            say(&setting, None, false),
            "The fixing model 'pen' is no longer in the model list."
        );
        assert_eq!(
            say(&setting, Some(&record), false),
            "The fixing model 'pen' is turned off."
        );
        record.enabled = true;
        // It only reads sound.
        assert_eq!(
            say(&setting, Some(&record), false),
            "The model 'pen' can't fix text."
        );
        record.input_modalities = vec!["text".into()];
        assert_eq!(
            say(&setting, Some(&record), false),
            "Fixing does not work with zai yet."
        );
        for provider in ["vercel", "openai", "openrouter", "anthropic"] {
            record.provider = provider.into();
            assert_eq!(
                say(&setting, Some(&record), false),
                format!("There is no key for {provider}.")
            );
            assert_eq!(setting.fix_problem(Some(&record), false, true), None);
        }
        record.provider = "mock".into();
        assert_eq!(
            say(&setting, Some(&record), true),
            "Fixing does not work with mock yet."
        );
        assert_eq!(setting.fix_problem(Some(&record), true, false), None);
    }

    #[test]
    fn a_missing_key_does_not_stop_a_save_and_off_is_not_checked() {
        let records = [ears("openai")];
        on("ears").validate(&records, false).unwrap();
        on("gone").validate(&records, false).unwrap_err();
        let mut off = on("gone");
        off.enabled = false;
        off.fix_model = "gone-too".into();
        off.validate(&records, false).unwrap();
        // The form of an id is checked even then.
        off.fix_model = "Not An Id".into();
        off.validate(&records, false).unwrap_err();
    }
}
