//! The one provider table (MEB-R2): where each embedding provider is called, which host the
//! manifest declares as egress, and which vault key vamd resolves for it. Model records fix the
//! endpoint and the key name by provider (model records §9 answer 1), so this table is the only
//! place the broker learns them. Adding a provider is one row here.

/// One embedding provider.
#[derive(Debug, PartialEq, Eq)]
pub struct ProviderInfo {
    pub name: &'static str,
    /// The OpenAI-compatible `/embeddings` URL; `None` for `mock` (in process, no network).
    pub url: Option<&'static str>,
    /// The egress host the manifest declares; `None` for `mock`.
    pub host: Option<&'static str>,
    /// The vault key the `embedding-api-key` binding names.
    pub vault_key: Option<&'static str>,
}

/// Every provider the broker can embed with.
pub const PROVIDERS: &[ProviderInfo] = &[
    ProviderInfo {
        name: "openai",
        url: Some("https://api.openai.com/v1/embeddings"),
        host: Some("api.openai.com"),
        vault_key: Some("openai/api-key"),
    },
    ProviderInfo {
        name: "openrouter",
        url: Some("https://openrouter.ai/api/v1/embeddings"),
        host: Some("openrouter.ai"),
        vault_key: Some("openrouter/api-key"),
    },
    ProviderInfo {
        name: "vercel",
        url: Some("https://ai-gateway.vercel.sh/v1/embeddings"),
        host: Some("ai-gateway.vercel.sh"),
        vault_key: Some("vercel/api-key"),
    },
    // No egress, but the same binding shape: the mock embedder needs a key present and ignores its
    // value, so a test node seeds `mock/api-key` (the catalog's mock key name).
    ProviderInfo {
        name: "mock",
        url: None,
        host: None,
        vault_key: Some("mock/api-key"),
    },
];

/// The row for a provider name, if there is one.
pub fn lookup(name: &str) -> Option<&'static ProviderInfo> {
    PROVIDERS.iter().find(|p| p.name == name)
}

/// The provider names, for messages.
pub fn names() -> Vec<&'static str> {
    PROVIDERS.iter().map(|p| p.name).collect()
}
