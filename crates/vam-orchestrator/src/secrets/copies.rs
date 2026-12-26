//! The secrets named `copies/...`: the storage password and the check codes of the copies of app
//! data (DS-R604, R609, R610). Every other way in and out of the vault refuses these names. Only
//! the operator's routes and the sender come through here.

use rusqlite::{params, OptionalExtension};
use secrecy::{ExposeSecret, SecretString};
use vam_storage::copy_format::{CheckCode, LockKey};

use super::{
    decrypt_value, destinations_name_host, is_copies_name, parse_metadata_row, secret_missing,
    secret_not_found, vault_owner_user_id, write_host_secret_in, HostSecretMetadata, SecretKind,
    SecretScope, SecretsVault, COPIES_PREFIX, ORG_OWNER_USER_ID,
};
use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

/// The start of the names that check codes have.
pub const CHECK_CODE_PREFIX: &str = "copies/check-";

const COLUMNS: &str = "binding_id, kind, fingerprint, allowed_destinations_json,
    created_at, updated_at, last_used_at, owner_user_id, scope, auth";

/// Why a secret of the copies can't be used.
#[derive(Debug)]
pub enum CopiesSecretError {
    Missing,
    /// The password's allowed destinations don't name the storage's host.
    WrongHost,
    /// The check code is of another key, or isn't one.
    WrongKey,
    Vault(OrchestratorError),
}

impl From<OrchestratorError> for CopiesSecretError {
    fn from(e: OrchestratorError) -> Self {
        match e {
            OrchestratorError::NotFound(_) => Self::Missing,
            e => Self::Vault(e),
        }
    }
}

fn only_copies(name: &str) -> Result<(), OrchestratorError> {
    if is_copies_name(name) {
        return Ok(());
    }
    Err(OrchestratorError::InvalidContract(
        "not a secret of the copies".into(),
    ))
}

/// A check code that a set of copies uses can't be changed or deleted (DS-R610). `new` may be the
/// same code again, for one that got lost.
fn refuse_code_in_use(
    connection: &rusqlite::Connection,
    name: &str,
    new: Option<&str>,
) -> Result<(), OrchestratorError> {
    let new = new.and_then(|value| CheckCode::parse(value.split_once(':')?.1));
    let same = new.map(|code| code.checksum()).unwrap_or_default();
    let used: bool = connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM data_copy_sets
                        WHERE check_name = ?1 AND state IN ('current', 'replaced')
                          AND check_sum <> ?2)",
        [name, &same],
        |row| row.get(0),
    )?;
    if used {
        return Err(OrchestratorError::CopiesCheckCodeInUse);
    }
    Ok(())
}

/// Stores a sealed secret of the copies in org scope, in the caller's transaction.
pub(crate) fn write_sealed(
    connection: &rusqlite::Connection,
    name: &str,
    sealed: &super::SealedSecret,
    allowed_destinations: &[String],
) -> Result<HostSecretMetadata, OrchestratorError> {
    only_copies(name)?;
    write_host_secret_in(
        connection,
        name,
        SecretKind::Egress,
        &sealed.nonce,
        &sealed.ciphertext,
        &sealed.fingerprint,
        allowed_destinations,
        None,
        SecretScope::Org,
        ORG_OWNER_USER_ID,
        None,
    )
}

impl SqliteWorkflowStore {
    fn copies_row(
        &self,
        scope: SecretScope,
        owner_user_id: &str,
        name: &str,
    ) -> Result<(HostSecretMetadata, Vec<u8>, Vec<u8>), OrchestratorError> {
        only_copies(name)?;
        let owner = vault_owner_user_id(scope, owner_user_id);
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let sql = format!(
            "SELECT {COLUMNS}, nonce, ciphertext FROM host_secrets
             WHERE scope = ?1 AND owner_user_id = ?2 AND binding_id = ?3"
        );
        connection
            .query_row(&sql, params![scope.as_str(), owner, name], |row| {
                Ok((parse_metadata_row(row)?, row.get(10)?, row.get(11)?))
            })
            .map_err(|e| secret_not_found(e, scope, owner, name))
    }
}

impl SecretsVault {
    /// Stores a secret of the copies, in org scope. For the operator's routes and the restore.
    pub fn put_copies_secret(
        &self,
        name: &str,
        value: &str,
        kind: SecretKind,
        allowed_destinations: &[String],
        idempotency_key: Option<&str>,
    ) -> Result<HostSecretMetadata, OrchestratorError> {
        only_copies(name)?;
        if !name.starts_with(COPIES_PREFIX) || name.len() == COPIES_PREFIX.len() {
            return Err(OrchestratorError::InvalidContract(
                "a secret of the copies is named copies/<name>, in lower case".into(),
            ));
        }
        if value.is_empty() {
            return Err(OrchestratorError::InvalidContract(
                "value is required".into(),
            ));
        }
        let sealed = self.seal(value)?;
        let connection = self
            .store
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let key = idempotency_key.filter(|key| !key.is_empty());
        let sql = format!(
            "SELECT {COLUMNS} FROM host_secrets
             WHERE scope = 'org' AND owner_user_id = ?1 AND idempotency_key = ?2"
        );
        let earlier = connection
            .query_row(&sql, params![ORG_OWNER_USER_ID, key], parse_metadata_row)
            .optional()?;
        if let Some(earlier) = earlier {
            if earlier.binding_id == name {
                return Ok(earlier);
            }
            return Err(OrchestratorError::Conflict(
                "this Idempotency-Key was already used for another secret".into(),
            ));
        }
        refuse_code_in_use(&connection, name, Some(value))?;
        write_host_secret_in(
            &connection,
            name,
            kind,
            &sealed.nonce,
            &sealed.ciphertext,
            &sealed.fingerprint,
            allowed_destinations,
            key,
            SecretScope::Org,
            ORG_OWNER_USER_ID,
            None,
        )
    }

    pub(crate) fn copies_secret_metadata(
        &self,
        scope: SecretScope,
        owner_user_id: &str,
        name: &str,
    ) -> Result<HostSecretMetadata, OrchestratorError> {
        Ok(self.store.copies_row(scope, owner_user_id, name)?.0)
    }

    pub(crate) fn delete_copies_secret(
        &self,
        scope: SecretScope,
        owner_user_id: &str,
        name: &str,
    ) -> Result<HostSecretMetadata, OrchestratorError> {
        let meta = self.copies_secret_metadata(scope, owner_user_id, name)?;
        let owner = vault_owner_user_id(scope, owner_user_id);
        let connection = self
            .store
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        if scope == SecretScope::Org {
            refuse_code_in_use(&connection, name, None)?;
        }
        let gone = connection.execute(
            "DELETE FROM host_secrets
             WHERE scope = ?1 AND owner_user_id = ?2 AND binding_id = ?3",
            params![scope.as_str(), owner, name],
        )?;
        if gone == 0 {
            return Err(secret_missing(scope, owner, name));
        }
        Ok(meta)
    }

    /// The secrets of the copies in org scope and in the vault of `owner_user_id`.
    pub(crate) fn list_copies_secrets(
        &self,
        owner_user_id: &str,
    ) -> Result<Vec<HostSecretMetadata>, OrchestratorError> {
        let owner = crate::owner::resolved_owner(owner_user_id);
        let connection = self
            .store
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let mut stmt = connection.prepare(&format!(
            "SELECT {COLUMNS} FROM host_secrets
             WHERE scope = 'org' OR (scope = 'user' AND owner_user_id = ?1)
             ORDER BY scope, binding_id"
        ))?;
        let rows = stmt.query_map([owner], parse_metadata_row)?;
        let mut rows = rows.collect::<Result<Vec<_>, _>>()?;
        rows.retain(|row| is_copies_name(&row.binding_id));
        Ok(rows)
    }

    /// The storage password, for a request to `host`. Org scope only. The name, the allowed
    /// destinations and the value are of one read.
    pub(crate) fn copies_password(
        &self,
        name: &str,
        host: &str,
    ) -> Result<SecretString, CopiesSecretError> {
        if name.starts_with(CHECK_CODE_PREFIX) {
            return Err(CopiesSecretError::Missing);
        }
        let (meta, nonce, ciphertext) =
            self.store
                .copies_row(SecretScope::Org, ORG_OWNER_USER_ID, name)?;
        if !destinations_name_host(&meta.allowed_destinations, host) {
            return Err(CopiesSecretError::WrongHost);
        }
        self.open(name, &nonce, &ciphertext)
    }

    /// The check code stored for `key`. The secret has to name that key.
    pub(crate) fn copies_check_code(&self, key: &LockKey) -> Result<CheckCode, CopiesSecretError> {
        let name = key.check_code_name();
        let (_, nonce, ciphertext) =
            self.store
                .copies_row(SecretScope::Org, ORG_OWNER_USER_ID, &name)?;
        let value = self.open(&name, &nonce, &ciphertext)?;
        let (named, code) = value
            .expose_secret()
            .split_once(':')
            .ok_or(CopiesSecretError::WrongKey)?;
        if LockKey::parse(named).as_ref() != Some(key) {
            return Err(CopiesSecretError::WrongKey);
        }
        CheckCode::parse(code).ok_or(CopiesSecretError::WrongKey)
    }

    fn open(
        &self,
        name: &str,
        nonce: &[u8],
        ciphertext: &[u8],
    ) -> Result<SecretString, CopiesSecretError> {
        let value = decrypt_value(&self.master_key, nonce, ciphertext)
            .map_err(|_| OrchestratorError::SecretDecryptFailed(name.to_string()))?;
        Ok(SecretString::new(value))
    }
}
