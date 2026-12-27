//! Saving the company's key of a connector (D33), in the body of `PUT /v1/connectors/{id}/node`:
//! `client` for a client id and secret, `companyKey` for a Google key file or an AWS key.
//!
//! Everything is decided from the body, the connector file and the stored row before anything is
//! written, and nothing is looked up on the internet. A refusal names the wrong part and never
//! repeats a value.

use rusqlite::Connection;
use serde::{Deserialize, Deserializer};
use serde_json::{json, Value};
use vam_spec::connector::{Connector, Provider};
use vam_spec::secret_auth::SecretAuth;

use crate::connector_client::ClientRequest;
use crate::connectors::{binding_hosts, connector_id, is_company, NodeConnector, PutNodeRequest};
use crate::error::OrchestratorError;
use crate::secrets::company::{
    clear_company_key_in, company_key_binding_id, entered_name, CompanyKey,
};
use crate::secrets::{SecretScope, SecretsVault, ORG_OWNER_USER_ID};
use crate::workflow::SqliteWorkflowStore;

/// The `companyKey` of `PUT /v1/connectors/{id}/node`. Holds a secret: no `Debug` output of it.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CompanyKeyRequest {
    /// The whole text of a Google key file.
    #[serde(default)]
    pub key_file: Option<String>,
    #[serde(default)]
    pub access_key_id: Option<String>,
    #[serde(default)]
    pub secret_access_key: Option<String>,
}

impl std::fmt::Debug for CompanyKeyRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CompanyKeyRequest { .. }")
    }
}

/// Omitted keeps the stored key; `null` deletes it; an object sets it.
pub(crate) fn company_key_some_or_null<'de, D>(
    d: D,
) -> Result<Option<Option<CompanyKeyRequest>>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::<CompanyKeyRequest>::deserialize(d).map(Some)
}

/// What a save does to the stored key.
#[derive(Clone, PartialEq)]
pub(crate) enum KeyWrite {
    Keep,
    Clear,
    Set { auth: SecretAuth, value: String },
}

impl std::fmt::Debug for KeyWrite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Keep => "Keep",
            Self::Clear => "Clear",
            Self::Set { .. } => "Set { .. }",
        })
    }
}

fn invalid(msg: impl Into<String>) -> OrchestratorError {
    OrchestratorError::InvalidContract(msg.into())
}

/// The words of one kind: what is missing without its key, and the part of the body that gives it.
struct Words {
    what: &'static str,
    part: &'static str,
    secret_part: &'static str,
}

fn words(def: &Connector) -> Words {
    match def.provider {
        Provider::GoogleServiceAccount(_) => Words {
            what: "your company's Google key file",
            part: "companyKey: { keyFile }",
            secret_part: "companyKey.keyFile",
        },
        Provider::Aws(_) => Words {
            what: "your company's AWS access key id and secret access key",
            part: "companyKey: { accessKeyId, secretAccessKey }",
            secret_part: "companyKey.secretAccessKey",
        },
        _ => Words {
            what: "your company's client id and secret",
            part: "client: { clientId, clientSecret }",
            secret_part: "client.clientSecret",
        },
    }
}

/// `companyKey` on a connector without a company key, which is not this module's to save.
pub(crate) fn refuse_company_key(
    def: &Connector,
    req: &PutNodeRequest,
) -> Result<(), OrchestratorError> {
    if req.company_key.is_some() && !is_company(def) {
        return Err(invalid(format!(
            "`{}` takes no `companyKey`: its file doesn't ask for a key of the whole company",
            connector_id(def)
        )));
    }
    Ok(())
}

/// What was entered: the name beside the secret, and the secret if it is there.
struct Entered<'a> {
    name: &'a str,
    secret: Option<&'a str>,
}

/// The part of the body that this kind takes, or the refusal of any other.
fn entered<'a>(
    def: &Connector,
    client: Option<&'a ClientRequest>,
    key: Option<&'a CompanyKeyRequest>,
) -> Result<Option<Entered<'a>>, OrchestratorError> {
    let id = connector_id(def);
    let w = words(def);
    let wrong = || invalid(format!("`{id}` takes its key as `{}`", w.part));
    match (&def.provider, client, key) {
        (_, None, None) => Ok(None),
        (Provider::ClientCredentials(_), Some(c), None) => Ok(Some(Entered {
            name: &c.client_id,
            secret: c.client_secret.as_deref(),
        })),
        (Provider::GoogleServiceAccount(_), None, Some(k)) => {
            if k.access_key_id.is_some() || k.secret_access_key.is_some() {
                return Err(wrong());
            }
            Ok(Some(Entered {
                name: "",
                secret: Some(k.key_file.as_deref().ok_or_else(wrong)?),
            }))
        }
        (Provider::Aws(_), None, Some(k)) => {
            if k.key_file.is_some() {
                return Err(wrong());
            }
            Ok(Some(Entered {
                name: k.access_key_id.as_deref().ok_or_else(wrong)?,
                secret: k.secret_access_key.as_deref(),
            }))
        }
        _ => Err(wrong()),
    }
}

/// Decides what a save does to the company key of `def`, the connector as this save leaves it (the
/// company address filled in). `stored` is the row there is now, `usable` that row if it fits
/// `def`.
pub(crate) fn plan(
    def: &Connector,
    stored: bool,
    usable: Option<&CompanyKey>,
    moved: bool,
    req: &PutNodeRequest,
) -> Result<KeyWrite, OrchestratorError> {
    let id = connector_id(def);
    let w = words(def);
    let client = req.client.as_ref().and_then(Option::as_ref);
    let key = req.company_key.as_ref().and_then(Option::as_ref);
    let deletes = matches!(req.client, Some(None)) || matches!(req.company_key, Some(None));
    let given = entered(def, client, key)?;
    if deletes {
        if given.is_some() {
            return Err(invalid(format!("`{id}` takes its key as `{}`", w.part)));
        }
        if req.enabled {
            return Err(invalid(
                "the company's key is deleted only when disabling: send `enabled: false` with `client: null` or `companyKey: null`",
            ));
        }
        return Ok(KeyWrite::Clear);
    }
    let again = || {
        OrchestratorError::Conflict(format!(
            "`{id}` has a key for the previous company address, and the address decides where it goes: send `{}` again with the new address",
            w.part
        ))
    };
    let Some(given) = given else {
        if stored && moved {
            return Err(again());
        }
        if req.enabled && usable.is_none() {
            return Err(OrchestratorError::Conflict(format!(
                "`{id}` needs {} before it can be enabled: send `{}`",
                w.what, w.part
            )));
        }
        return Ok(KeyWrite::Keep);
    };
    let object = w.part.split(':').next().unwrap_or_default();
    let auth = def
        .provider
        .secret_auth(given.name)
        .map_err(|why| invalid(format!("{object}.{why}")))?
        .ok_or_else(|| invalid(format!("`{id}` takes no key of the whole company")))?;
    let Some(value) = given.secret else {
        // The same name again, without its secret, keeps what is stored.
        return match usable {
            _ if stored && moved => Err(again()),
            Some(key) if entered_name(key.auth()) == given.name => Ok(KeyWrite::Keep),
            _ => Err(invalid(format!(
                "{}: is required with a new {}",
                w.secret_part,
                if matches!(def.provider, Provider::Aws(_)) {
                    "access key id"
                } else {
                    "client id"
                }
            ))),
        };
    };
    crate::secrets::check_key_value(&auth, value).map_err(|why| {
        let why = why.strip_prefix("value: ").unwrap_or(&why).to_string();
        invalid(format!("{}: {why}", w.secret_part))
    })?;
    if binding_hosts(def).is_empty() {
        return Err(OrchestratorError::Conflict(format!(
            "`{id}` names no website that its key could go to"
        )));
    }
    Ok(KeyWrite::Set {
        auth,
        value: value.to_string(),
    })
}

/// What a plan was made from. The write looks again.
pub(crate) struct Basis<'a> {
    /// The connector file as published.
    pub(crate) template: &'a Connector,
    pub(crate) address: Option<&'a str>,
    /// The save of the key that was there ([`stored_save`]).
    pub(crate) save: Option<Vec<u8>>,
}

pub(crate) const CHANGED_WHILE_SAVING: &str = "the connector changed while saving; save again";

/// One save of the connector's company key: new at every save.
pub(crate) fn stored_save(
    c: &Connection,
    connector_id: &str,
) -> Result<Option<Vec<u8>>, OrchestratorError> {
    use rusqlite::OptionalExtension;
    Ok(c.query_row(
        "SELECT nonce FROM host_secrets
         WHERE scope = 'org' AND owner_user_id = ?1 AND binding_id = ?2",
        [ORG_OWNER_USER_ID, &company_key_binding_id(connector_id)],
        |row| row.get(0),
    )
    .optional()?)
}

impl SqliteWorkflowStore {
    /// The node row of `id` and which save of its company key is stored, from one read.
    pub(crate) fn node_connector_and_key(
        &self,
        id: &str,
    ) -> Result<(Option<NodeConnector>, Option<Vec<u8>>), OrchestratorError> {
        let c = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        Ok((
            crate::connectors::node_connector_in(&c, id)?,
            stored_save(&c, id)?,
        ))
    }

    /// Writes switch, company address and key in one transaction, if the connector, its address and
    /// its key are still the ones in `basis`. `def` is the connector with the new address.
    pub(crate) fn put_node_with_company_key(
        &self,
        vault: &SecretsVault,
        node: &NodeConnector,
        def: &Connector,
        write: &KeyWrite,
        basis: &Basis<'_>,
    ) -> Result<NodeConnector, OrchestratorError> {
        let id = &node.connector_id;
        let name = company_key_binding_id(id);
        let sealed = match write {
            KeyWrite::Set { value, .. } => Some(vault.seal(value)?),
            _ => None,
        };
        let mut c = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let tx = c.transaction()?;
        let template = crate::connectors::entry_in(&tx, id)?.map(|e| e.template);
        let address =
            crate::connectors::node_connector_in(&tx, id)?.and_then(|n| n.tenant_subdomain);
        if template.as_ref() != Some(basis.template)
            || address.as_deref() != basis.address
            || stored_save(&tx, id)? != basis.save
        {
            return Err(OrchestratorError::Conflict(CHANGED_WHILE_SAVING.into()));
        }
        crate::connectors::put_node_connector_in(&tx, node)?;
        match (write, &sealed) {
            (KeyWrite::Set { auth, .. }, Some(sealed)) => {
                crate::secrets::put_connection_row_in(
                    &tx,
                    &name,
                    sealed,
                    Some(auth),
                    &binding_hosts(def),
                    None,
                    SecretScope::Org,
                    ORG_OWNER_USER_ID,
                )?;
            }
            (KeyWrite::Clear, _) => {
                clear_company_key_in(&tx, id)?;
            }
            _ => {}
        }
        let saved = crate::connectors::node_connector_in(&tx, id)?.unwrap_or_else(|| node.clone());
        tx.commit()?;
        drop(c);
        if *write != KeyWrite::Keep {
            vault.forget_tokens(SecretScope::Org, ORG_OWNER_USER_ID, &name);
        }
        Ok(saved)
    }
}

/// `node.configured` of a company connector: whether its key is stored. Nothing else about the key
/// is ever given out.
pub(crate) fn annotate_company_key(
    entry: &mut Value,
    def: &Connector,
    store: &SqliteWorkflowStore,
) -> Result<(), OrchestratorError> {
    if is_company(def) {
        entry["node"]["configured"] = json!(store.has_company_key(&connector_id(def))?);
    }
    Ok(())
}
