//! Deferred tools on Claude, and what happens when the endpoint refuses them (TS-R19).
//!
//! The Anthropic provider sends held-back tools with `defer_loading`. An endpoint that does not
//! know the field (a gateway, an older model) answers 400 naming it; the request is then sent once
//! rendered the way every other provider gets it, and every later request for that provider and
//! model is rendered that way while vamd runs. The store is its own, apart from the cache and
//! binding downgrades: refusing one never switches off the others.

static DOWNGRADED: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());

/// True when a 400 body names deferred loading: `defer_loading`, `tool_reference`, or tool
/// search as not supported. Any other 400 does not trigger the fallback.
pub fn is_defer_related_error(details: &str) -> bool {
    let d = details.to_ascii_lowercase();
    d.contains("defer_loading")
        || d.contains("tool_reference")
        || (d.contains("tool search") && d.contains("support"))
}

/// Records that `provider`/`model` refused deferred loading. Logged once.
pub fn note_defer_downgrade(provider: &str, model: &str, detail: &str) {
    let mut seen = DOWNGRADED.lock().unwrap_or_else(|e| e.into_inner());
    let entry = (provider.to_string(), model.to_string());
    if !seen.contains(&entry) {
        let brief: String = detail.chars().take(200).collect();
        eprintln!(
            "[inference-broker] deferred tools rejected by {provider}/{model}; retrying with the tools listed as before and sending no deferral from now on: {brief}"
        );
        seen.push(entry);
    }
}

/// True once [`note_defer_downgrade`] was called for this provider and model.
pub fn is_defer_downgraded(provider: &str, model: &str) -> bool {
    let seen = DOWNGRADED.lock().unwrap_or_else(|e| e.into_inner());
    seen.iter().any(|(p, m)| p == provider && m == model)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_deferral_errors_are_recognised() {
        assert!(is_defer_related_error(
            "tools.4.defer_loading: Extra inputs are not permitted"
        ));
        assert!(is_defer_related_error("unknown block type tool_reference"));
        assert!(is_defer_related_error(
            "Tool search is not supported on this model"
        ));
        assert!(!is_defer_related_error("max_tokens: must be positive"));
        assert!(!is_defer_related_error("messages.3.cache_control: invalid"));
        assert!(!is_defer_related_error("tool_use ids must be unique"));
    }

    #[test]
    fn the_store_is_keyed_by_provider_and_model() {
        assert!(!is_defer_downgraded("anthropic", "defer-store-a"));
        note_defer_downgrade("anthropic", "defer-store-a", "defer_loading rejected");
        assert!(is_defer_downgraded("anthropic", "defer-store-a"));
        assert!(!is_defer_downgraded("anthropic", "defer-store-b"));
        assert!(!is_defer_downgraded("openrouter", "defer-store-a"));
        // Apart from the cache downgrade.
        assert!(!crate::cache::is_downgraded("anthropic", "defer-store-a"));
    }
}
