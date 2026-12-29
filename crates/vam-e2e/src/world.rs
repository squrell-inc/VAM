//! The world-piece format (`e2e/world/<piece>.yaml`).

use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PieceKind {
    Org,
    Agent,
    Playbook,
    /// An org secret with a runner-made random value, never printed.
    Secret,
    /// An org-scope OAuth MCP connection made through the public API: `body` is the
    /// `PUT /v1/mcp/connections` request (`connectionId`, `url`, `authMode: oauth`, `oauth`), then
    /// runner-made random access and refresh tokens are upserted. The values are never printed and
    /// the connection is removed at cleanup. `secret-absent` can name the piece (the access token).
    #[serde(rename = "mcp-connection")]
    McpConnection,
    /// A skill package built from `body.spec` (the manifest), published and released.
    Skill,
    /// A test broker process: started on a short socket path and registered with vamd
    /// (`PUT /v1/hosted/brokers`). `body` is the request, with `{{socket}}` for the path.
    Broker,
    /// A workspace that an earlier vamd wrote, copied into the node's Drive9 store before the
    /// scenario starts (`fixture` names the directory under `e2e/world/fixtures`).
    #[serde(rename = "workspace-seed")]
    WorkspaceSeed,
    /// A runner-hosted loopback provider (`provider`: `microsoft-login`, `microsoft-graph`, `linear-server`, `filebox`, `ticketdesk` or `declared`).
    /// The runner makes its tokens in memory and never prints them.
    #[serde(rename = "mock-provider")]
    MockProvider,
    /// A marketplace repository the runner makes from a fixture directory: commits it, tags it
    /// and serves the result as a bare repo (`file://`), standing in for `url`.
    #[serde(rename = "git-marketplace")]
    GitMarketplace,
    /// A runner-hosted loopback release server: a GitHub-like `releases` API and the assets of
    /// one release made from a fixture directory. It counts the requests it answers.
    #[serde(rename = "release-server")]
    ReleaseServer,
    /// A shared App made through the public API (`POST /v1/apps`) as the first `requires` org
    /// identity, with one App key minted for it (`POST /v1/apps/{id}/keys`). `agent` names the
    /// `agent` piece it is pinned to, `version` the released version (default: the node's latest
    /// released), `body.name` its name. The key and the App id stay in memory (`{{app:<alias>}}`
    /// is the id; `identity-request` with `credential: app-key` presents the key), and the key is
    /// revoked at cleanup. A refusal of either call is class `product`, at `given`.
    App,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorldPiece {
    /// Equals the file stem.
    pub piece: String,
    pub kind: PieceKind,
    #[serde(default)]
    pub requires: Vec<String>,
    /// `org` only: the role the signed-in profile has.
    pub role: Option<String>,
    /// `org` only: the scope list sent to `POST /v1/users/{id}/keys` when the identity's key is
    /// minted. Absent: the role's default scopes.
    pub scopes: Option<Vec<String>>,
    /// `org` of a member role only: the login name to create the user under, instead of the
    /// run-unique default. `{tag}` is replaced by a short token unique to the piece, scenario and
    /// run (eight lowercase hex digits), so two scenarios on one node never clash.
    pub username: Option<String>,
    /// `agent` and `playbook`: release it after the put.
    #[serde(default)]
    pub release: bool,
    /// `agent` and `playbook`: the PUT body. The URN carries the `{{name}}` placeholder, which
    /// the engine replaces with `<piece>-<scenario>-<runTag>`.
    pub body: Option<serde_json::Value>,
    /// `secret` only: make it an egress secret (kind `egress`) instead of the default
    /// inference one. The proxy swaps the placeholder for the value on requests to the
    /// destinations.
    pub egress: Option<EgressSpec>,
    /// `secret` only: text appended to the piece's run-unique name to make the vault binding id
    /// (the HTTP host adapter reads names ending in `auth-header` or `base-url`). `{{name:<piece>}}`
    /// in a skill is still the name without it.
    pub binding_suffix: Option<String>,
    /// `secret` only: a fixed vault binding id, used as written, for an inference secret (the
    /// `egress` spelling has a fixed id too, but pins the row to hosts). A broker's manifest names
    /// such a key, and a row pinned to a host the broker has no egress for is refused to it.
    pub binding_id: Option<String>,
    /// `secret` only: `egress` stores the value as an egress secret (default: inference).
    pub secret_kind: Option<String>,
    /// `secret` only: `user` stores it in the vault scope of the `owner` identity (default: `org`).
    pub scope: Option<String>,
    /// `secret` only: alias of the `org` piece whose key writes the secret (default: the bootstrap
    /// key). A user-scoped secret belongs to this identity's user.
    pub owner: Option<String>,
    /// `secret` only: the key type it is saved with (`auth` on the secrets routes). With `basic`,
    /// `secret-absent` also looks for the encoded pair of user name and value.
    pub auth: Option<serde_json::Value>,
    /// `secret` only: the hosts an egress secret is pinned to.
    #[serde(default)]
    pub allowed_destinations: Vec<String>,
    /// `agent` only: make `n` agents, `<name>-1` to `<name>-<n>`, each from this body (`{{name}}`
    /// becomes the copy's name), released like the piece. `{{urn:<piece>}}` is the first copy's.
    /// For worlds that need many usable agents beside the ones a scenario names.
    pub copies: Option<u32>,
    /// `agent` only: the urn is fixed (no `{{name}}`), because a seeded workspace is named after
    /// the agent that wrote it. The urn must be unique in the world.
    #[serde(default)]
    pub fixed_urn: bool,
    /// `workspace-seed` only: the fixture directory under `e2e/world/fixtures`.
    pub fixture: Option<String>,
    /// `workspace-seed` only: the id of the seeded workspace, as the node that wrote it named it.
    pub workspace_id: Option<String>,
    /// `workspace-seed` only: the seeded thread's name, as the node that wrote it named it.
    pub thread: Option<String>,
    /// `broker` only: the env var that names the binary (default `VAM_E2E_TEST_BROKER`).
    pub bin: Option<String>,
    /// `broker` only: the process arguments, with `{{socket}}` and `{{dir}}` (default
    /// `--triggers --socket {{socket}}`).
    pub args: Option<Vec<String>>,
    /// `broker` only: after registering, start the process again with `--gateway-socket <path>`
    /// (vamd reports the path only once the broker is registered).
    #[serde(default)]
    pub restart_with_gateway: bool,
    /// `mock-provider` only: `microsoft-login`, `microsoft-graph`, `linear-server`, `filebox`,
    /// `ticketdesk` or `declared` (a mock built from a publisher's `tests/connector-test.json` in
    /// the piece's `fixture`, a listing directory).
    pub provider: Option<String>,
    /// `skill` only: extra files packed into the package, `{ "path in the package": "path under
    /// e2e/world/fixtures" }` (a script a `localExec` tool runs).
    #[serde(default)]
    pub files: std::collections::BTreeMap<String, String>,
    /// `skill` only: arrange the piece's name and URN but do not publish it; a `publish-skill`
    /// step does, so a refusal is a step result (product) and not a harness failure. A `playbook`
    /// piece with `deferred` is not written at `given` either, nor is an `agent` piece with
    /// `deferred` and no `release` (a `put-draft` step writes it). A `secret` piece with `deferred`
    /// only makes a value, which an `identity-request` body names as `{{value:<alias>}}`.
    #[serde(default)]
    pub deferred: bool,
    /// `git-marketplace` only: the https URL the node is told about (the seam maps it to the repo).
    pub url: Option<String>,
    /// `git-marketplace` only: tags created on the first commit.
    #[serde(default)]
    pub tags: Vec<String>,
    /// `git-marketplace` only: the node lists it from the start (id `squrell`); nobody adds it.
    #[serde(default)]
    pub preconfigured: bool,
    /// `git-marketplace` only: the `publisherDomain` the admin confirms when adding it.
    pub publisher_domain: Option<String>,
    /// `git-marketplace` only: the repository asks for an access key, as a private repo on
    /// github.com does. The runner makes the key and serves the repository over loopback http.
    #[serde(default)]
    pub needs_key: bool,
    /// `app` only: the `agent` piece the App is pinned to (it must be in `requires`).
    pub agent: Option<String>,
    /// `app` only: the agent version to pin (`agentVersion`); omitted, the latest released.
    pub version: Option<String>,
    /// `app` only: the capabilities the App key is minted with (`capabilities` of the mint
    /// request); omitted, the key gets all of them.
    pub capabilities: Option<Vec<String>>,
    /// `release-server` only: the release's tag (default `v9.9.9`).
    pub release_tag: Option<String>,
    /// `release-server` only: the release is a pre-release (`releases/latest` then answers 404).
    #[serde(default)]
    pub prerelease: bool,
    /// `release-server` only: `sum` writes one wrong hash line into `SHA256SUMS`.
    pub tamper: Option<String>,
    /// Set by the loader: the fixture directory of a `workspace-seed`, `git-marketplace` or
    /// `declared` mock-provider piece.
    #[serde(skip)]
    pub fixture_dir: Option<std::path::PathBuf>,
}

/// How an egress `secret` piece is bound. The binding id is fixed, not run-unique, because the
/// guest's placeholder (`vamsec_` plus the id with `/` and `-` as `_`) must be written in a mock
/// script, which cannot name a run-unique id. A runner starts a fresh state directory, so the id
/// does not collide.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EgressSpec {
    pub binding_id: String,
    pub allowed_destinations: Vec<String>,
}

impl WorldPiece {
    /// True when `given` does not write the piece: a `put-draft` (or inline `chat`) step does.
    /// A `playbook` with `deferred`, and an `agent` with `deferred` and no `release`. A deferred
    /// agent with `release: true` is written at `given` and only left unreleased.
    pub fn written_by_step(&self) -> bool {
        self.deferred
            && (self.kind == PieceKind::Playbook
                || (self.kind == PieceKind::Agent && !self.release))
    }

    /// The URN in `body.spec.resourceId.urn`, when present.
    pub fn urn(&self) -> Option<&str> {
        self.body
            .as_ref()?
            .pointer("/spec/resourceId/urn")?
            .as_str()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(yaml: &str) -> WorldPiece {
        serde_yaml::from_str(yaml).unwrap()
    }

    #[test]
    fn copies_is_read_on_an_agent_piece() {
        assert_eq!(
            piece("{ piece: a, kind: agent, copies: 21 }").copies,
            Some(21)
        );
        assert_eq!(piece("{ piece: a, kind: agent }").copies, None);
    }

    #[test]
    fn a_deferred_agent_is_written_by_a_step_only_when_it_is_not_released() {
        assert!(piece("{ piece: a, kind: agent, deferred: true }").written_by_step());
        assert!(
            !piece("{ piece: a, kind: agent, deferred: true, release: true }").written_by_step()
        );
        assert!(!piece("{ piece: a, kind: agent }").written_by_step());
        assert!(piece("{ piece: p, kind: playbook, deferred: true }").written_by_step());
        assert!(!piece("{ piece: p, kind: playbook }").written_by_step());
        assert!(!piece("{ piece: s, kind: skill, deferred: true }").written_by_step());
    }
}
