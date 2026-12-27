//! The company's key of a connector: the one org row `connector/<id>/company-key` that an admin
//! enters for everyone (D33). Only the code that saves it and a session's connections read it.

use std::collections::BTreeSet;
use std::sync::Arc;

use rusqlite::Connection;
use secrecy::SecretString;
use vam_network::SecretToken;
use vam_spec::connector::{Connector, Holder};
use vam_spec::secret_auth::SecretAuth;

use super::tokens::{outcome, NoToken, TokenKey};
use super::{
    delete_connection_secret_in, HostSecretMetadata, SecretKind, SecretScope, SecretsVault,
    StoredRow, ORG_OWNER_USER_ID,
};
use crate::connectors::{binding_hosts, connector_id};
use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

/// `connector/<id>/company-key` (`connection` kind, org scope).
pub fn company_key_binding_id(connector_id: &str) -> String {
    format!("connector/{connector_id}/company-key")
}

/// Removes a connector's company key inside the caller's transaction. Returns whether there was one.
pub(crate) fn clear_company_key_in(
    c: &Connection,
    connector_id: &str,
) -> Result<bool, OrchestratorError> {
    let name = company_key_binding_id(connector_id);
    delete_connection_secret_in(c, SecretScope::Org, ORG_OWNER_USER_ID, &name)
}

/// A company key that fits its connector as the file says it now. Its value is still encrypted.
pub(crate) struct CompanyKey {
    row: StoredRow,
    auth: SecretAuth,
}

impl std::fmt::Debug for CompanyKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CompanyKey")
            .field("name", &self.name())
            .finish_non_exhaustive()
    }
}

impl CompanyKey {
    pub(crate) fn name(&self) -> &str {
        &self.row.meta.binding_id
    }

    pub(crate) fn auth(&self) -> &SecretAuth {
        &self.auth
    }

    /// Whether both are one save of the key.
    pub(crate) fn is_same_save(&self, other: &Self) -> bool {
        TokenKey::of(&self.row) == TokenKey::of(&other.row)
    }
}

/// What was entered beside the secret: the user name, the client id or the access key id.
pub(crate) fn entered_name(auth: &SecretAuth) -> &str {
    match auth {
        SecretAuth::Basic { username } => username,
        SecretAuth::ClientCredentials { client_id, .. } => client_id,
        SecretAuth::Aws { access_key_id, .. } => access_key_id,
        _ => "",
    }
}

/// Whether a stored credential has the settings and the websites that `def`, with the company
/// address filled in, gives it (KT-R413). One that hasn't is never sent.
pub(crate) fn fits(meta: &HostSecretMetadata, def: &Connector) -> bool {
    let auth = match (&meta.auth, &meta.unknown_auth) {
        (auth, None) => auth.as_ref(),
        (_, Some(_)) => return false,
    };
    let wanted = def.provider.secret_auth(auth.map_or("", entered_name));
    let hosts = binding_hosts(def);
    let set = |hosts: &[String]| hosts.iter().cloned().collect::<BTreeSet<_>>();
    meta.kind == SecretKind::Connection
        && !hosts.is_empty()
        && set(&hosts) == set(&meta.allowed_destinations)
        && wanted.is_ok_and(|wanted| wanted.as_ref() == auth)
}

impl SqliteWorkflowStore {
    fn company_row(&self, connector_id: &str) -> Result<Option<StoredRow>, OrchestratorError> {
        let name = company_key_binding_id(connector_id);
        match self.load_host_secret_with_metadata(SecretScope::Org, ORG_OWNER_USER_ID, &name) {
            Ok((meta, nonce, ciphertext)) => Ok(Some(StoredRow {
                meta,
                nonce,
                ciphertext,
            })),
            Err(OrchestratorError::NotFound(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Whether the connector has a company key, usable or not.
    pub(crate) fn has_company_key(&self, connector_id: &str) -> Result<bool, OrchestratorError> {
        Ok(self.company_row(connector_id)?.is_some())
    }

    /// The company key of `def` (filled with the company address), if there is one and it fits.
    pub(crate) fn company_key(
        &self,
        def: &Connector,
    ) -> Result<Option<CompanyKey>, OrchestratorError> {
        if def.provider.holder() != Holder::Org {
            return Ok(None);
        }
        let usable = |row: StoredRow| {
            let auth = row.meta.auth.clone().filter(|_| fits(&row.meta, def))?;
            Some(CompanyKey { row, auth })
        };
        Ok(self.company_row(&connector_id(def))?.and_then(usable))
    }
}

impl SecretsVault {
    pub(crate) fn open_company_key(
        &self,
        key: &CompanyKey,
    ) -> Result<SecretString, OrchestratorError> {
        let value = self.open_row(&key.row)?;
        let _ = self.touch_row(&key.row);
        Ok(value)
    }

    /// The short-lived token of a company key, shared by everyone who works through it. `asked` runs
    /// when this call causes a token request. The error is the text for the agent, with `name` as
    /// the connector's. The caller must look at the key again after the wait.
    pub(crate) async fn company_token(
        self: &Arc<Self>,
        key: &CompanyKey,
        name: &str,
        asked: impl FnOnce(),
    ) -> Result<SecretToken, String> {
        let result = match self.token_of(&key.row, asked) {
            Ok(waiting) => outcome(waiting).await,
            Err(ready) => ready,
        };
        result.map_err(|why| why.company_text(name))
    }

    /// What an agent is told when the key was saved again while it waited.
    pub(crate) fn company_key_changed(name: &str) -> String {
        NoToken::Changed.company_text(name)
    }
}
