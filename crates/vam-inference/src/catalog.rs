use crate::cache::{default_cache_mode, CacheMode, CacheRetention};
use crate::error::VamInferenceError;
use std::collections::HashMap;
use std::sync::OnceLock;
use vam_spec::v1::{ModelPreference, ModelRequirements};

/// The Vercel AI Gateway (OpenAI-compatible) endpoint and its credential binding.
pub const GATEWAY_ENDPOINT: &str = "https://ai-gateway.vercel.sh/v1/chat/completions";
pub const GATEWAY_SECRET_REF: &str = "vercel/api-key";

/// How an open-weight model behaves at the model boundary (harness question 5).
/// Model-specific handling lives here, never in the loop (locked decision 7).
///
/// The broker reads these per request (`crate::wire::plan_wire`): the reasoning field
/// and thinking mode (`adapter.thinking: catalog` uses `thinking`), the `thinking_off`
/// fragment, `tool_choice` and `effort_field`. The loop never looks at them.
///
/// `thinking` is `strip`, `keep` or `off`. `keep` means the reasoning is sent back
/// with the next request (DeepSeek V4 returns a 400 on a tool round without it): the
/// broker re-attaches it on the host, never through the guest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AdapterSpec {
    /// Name of the reasoning delta on the OpenAI-compatible stream
    /// (`reasoning_content` or `reasoning`).
    pub reasoning_field: String,
    /// Thinking mode the entry asks for: `strip`, `keep` or `off`.
    pub thinking: String,
    /// JSON fragment merged into the request body to turn thinking off; empty when
    /// the model cannot be told.
    pub thinking_off: String,
    /// Whether the API accepts a `tool_choice` other than `auto`.
    pub tool_choice: bool,
    /// Request field that carries effort; empty when the API has none.
    pub effort_field: String,
}

#[derive(Debug, Clone, Default)]
pub struct ModelCatalogEntry {
    pub provider: String,
    pub model_name: String,
    pub endpoint: String,
    pub secret_ref: String,
    /// The five prices come from the model records; the built-in list holds none.
    pub price_prompt_micro: i64, // USD per million tokens in micro-amount (e.g. $3.00 = 3_000_000)
    pub price_completion_micro: i64, // USD per million tokens in micro-amount (e.g. $15.00 = 15_000_000)
    pub context_window: i32,
    pub supports_tools: bool,
    pub supports_structured_output: bool,
    /// Cache read price per million tokens. 0 means "not priced": the input price applies.
    pub price_cache_read_micro: i64,
    /// Cache write price (provider default TTL, 5 minutes). 0 falls back to the input price.
    pub price_cache_write_micro: i64,
    /// Cache write price for the long TTL (1 hour). 0 falls back to `price_cache_write_micro`.
    pub price_cache_write_long_micro: i64,
    /// How the provider takes the host's cache plan.
    pub cache_mode: CacheMode,
    /// How long the static prefix is kept.
    pub cache_retention: CacheRetention,
    /// Model-boundary handling of an open-weight model; `None` for the Claude and
    /// OpenAI entries.
    pub adapter: Option<AdapterSpec>,
    /// Harness profile this model belongs to (a name in `vam_spec::harness::PROFILES`).
    /// It applies only when a run or the benchmark names it; the catalog never
    /// applies a pending profile implicitly.
    pub profile: Option<String>,
    /// Harness-only, code-only output cap in tokens (HB-R8): what the broker sends when the
    /// guest asks for "the model's cap" (`max_completion_tokens` 0). 0 means the provider
    /// default. Never stored in model records or shown on `GET /v1/models`.
    pub max_output_tokens: u32,
    /// Code-only: the model reads images (its record's `input_modalities` holds `image`).
    /// `view_page` is offered and image parts are sent only when true (read-anything RA-R25).
    pub input_image: bool,
}

/// The output cap of the Claude 5.5 entries (design §9 answer 1).
pub const CLAUDE_5_5_MAX_OUTPUT_TOKENS: u32 = 64_000;

impl ModelCatalogEntry {
    /// A record with no input and no output price prices nothing, cache prices or not.
    pub fn is_unpriced(&self) -> bool {
        self.price_prompt_micro == 0 && self.price_completion_micro == 0
    }

    /// Estimated cost in micro-USD of one inference:
    /// `(prompt - cached - written) x input + cached x read + written x write plus
    /// completion x output`, summed first and divided once. Unknown cache
    /// usage is charged at the full input price (open question 17).
    pub fn cost_micro(&self, usage: &vam_spec::v1::TokenUsage) -> i64 {
        if self.is_unpriced() {
            return 0;
        }
        let prompt = usage.prompt_tokens.max(0) as i64;
        let (cached, written) = if usage.cached_tokens_unknown {
            (0, 0)
        } else {
            (
                (usage.cached_tokens.max(0) as i64).min(prompt),
                usage.cache_creation_tokens.max(0) as i64,
            )
        };
        let written = written.min(prompt - cached);
        let uncached = prompt - cached - written;
        let read_price = if self.price_cache_read_micro > 0 {
            self.price_cache_read_micro
        } else {
            self.price_prompt_micro
        };
        let write_price = if self.price_cache_write_micro > 0 {
            self.price_cache_write_micro
        } else {
            self.price_prompt_micro
        };
        let written_long = if usage.cached_tokens_unknown {
            0
        } else {
            (usage.cache_creation_long_tokens.max(0) as i64).min(written)
        };
        let long_price = if self.price_cache_write_long_micro > 0 {
            self.price_cache_write_long_micro
        } else {
            write_price
        };
        (uncached * self.price_prompt_micro
            + cached * read_price
            + (written - written_long) * write_price
            + written_long * long_price
            + usage.completion_tokens.max(0) as i64 * self.price_completion_micro)
            / 1_000_000
    }
}

/// The id of a built-in model's record: its model name with each `/` written as `--`.
pub fn builtin_record_id(model_name: &str) -> String {
    model_name.replace('/', "--")
}

/// Providers that carry requests for a maker rather than being one.
fn is_transport(provider: &str) -> bool {
    matches!(provider, "vercel" | "openrouter" | "mock")
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PriceProvenance {
    pub catalog_version: String,
    pub pricing_effective_date: String,
    pub calculation_status: String,
}

#[derive(Debug, Clone)]
pub struct ModelCatalog {
    entries: HashMap<String, ModelCatalogEntry>,
    /// Record id by model name, for a list built from stored records. A built-in list uses
    /// `builtin_record_id`.
    record_ids: HashMap<String, String>,
    default_model: String,
    catalog_version: String,
    effective_date: String,
}

impl Default for ModelCatalog {
    fn default() -> Self {
        Self::new()
    }
}

impl ModelCatalog {
    pub fn new() -> Self {
        let mut entries = HashMap::new();

        // 1. Anthropic Claude 3.5 Sonnet
        entries.insert(
            "claude-3-5-sonnet-latest".to_string(),
            ModelCatalogEntry {
                provider: "anthropic".to_string(),
                model_name: "claude-3-5-sonnet-latest".to_string(),
                endpoint: "https://api.anthropic.com/v1/messages".to_string(),
                secret_ref: "anthropic/api-key".to_string(),
                context_window: 200_000,
                supports_tools: true,
                supports_structured_output: true,
                cache_mode: CacheMode::ExplicitBreakpoints,
                cache_retention: CacheRetention::Long,
                adapter: None,
                profile: None,
                max_output_tokens: 0,
                input_image: true,
                ..Default::default()
            },
        );

        // Claude 5.5 family.
        entries.insert(
            "claude-sonnet-5-5".to_string(),
            ModelCatalogEntry {
                provider: "anthropic".to_string(),
                model_name: "claude-sonnet-5-5".to_string(),
                endpoint: "https://api.anthropic.com/v1/messages".to_string(),
                secret_ref: "anthropic/api-key".to_string(),
                context_window: 200_000,
                supports_tools: true,
                supports_structured_output: true,
                cache_mode: CacheMode::ExplicitBreakpoints,
                cache_retention: CacheRetention::Long,
                adapter: None,
                profile: None,
                max_output_tokens: CLAUDE_5_5_MAX_OUTPUT_TOKENS,
                input_image: true,
                ..Default::default()
            },
        );
        // Opus 5.5 (Squrell Beast).
        entries.insert(
            "claude-opus-5-5".to_string(),
            ModelCatalogEntry {
                provider: "anthropic".to_string(),
                model_name: "claude-opus-5-5".to_string(),
                endpoint: "https://api.anthropic.com/v1/messages".to_string(),
                secret_ref: "anthropic/api-key".to_string(),
                context_window: 200_000,
                supports_tools: true,
                supports_structured_output: true,
                cache_mode: CacheMode::ExplicitBreakpoints,
                cache_retention: CacheRetention::Long,
                adapter: None,
                profile: None,
                max_output_tokens: CLAUDE_5_5_MAX_OUTPUT_TOKENS,
                input_image: true,
                ..Default::default()
            },
        );
        entries.insert(
            "claude-haiku-5-5".to_string(),
            ModelCatalogEntry {
                provider: "anthropic".to_string(),
                model_name: "claude-haiku-5-5".to_string(),
                endpoint: "https://api.anthropic.com/v1/messages".to_string(),
                secret_ref: "anthropic/api-key".to_string(),
                context_window: 200_000,
                supports_tools: true,
                supports_structured_output: true,
                cache_mode: CacheMode::ExplicitBreakpoints,
                cache_retention: CacheRetention::Long,
                adapter: None,
                profile: None,
                max_output_tokens: CLAUDE_5_5_MAX_OUTPUT_TOKENS,
                input_image: true,
                ..Default::default()
            },
        );

        // 2. OpenAI GPT-4o
        entries.insert(
            "gpt-4o".to_string(),
            ModelCatalogEntry {
                provider: "openai".to_string(),
                model_name: "gpt-4o".to_string(),
                endpoint: "https://api.openai.com/v1/chat/completions".to_string(),
                secret_ref: "openai/api-key".to_string(),
                context_window: 128_000,
                supports_tools: true,
                supports_structured_output: true,
                cache_mode: CacheMode::PromptKey,
                cache_retention: CacheRetention::Short,
                adapter: None,
                profile: None,
                max_output_tokens: 0,
                input_image: false,
                ..Default::default()
            },
        );

        // 3. Mock Model (for local unprivileged developer testing)
        entries.insert(
            "mock-model".to_string(),
            ModelCatalogEntry {
                provider: "mock".to_string(),
                model_name: "mock-model".to_string(),
                endpoint: "http://localhost/mock-infer".to_string(),
                secret_ref: "mock/api-key".to_string(),
                context_window: 64_000,
                supports_tools: true,
                supports_structured_output: true,
                ..Default::default()
            },
        );

        // 4. OpenRouter GPT-4o-mini
        entries.insert(
            "openai/gpt-4o-mini".to_string(),
            ModelCatalogEntry {
                provider: "openrouter".to_string(),
                model_name: "openai/gpt-4o-mini".to_string(),
                endpoint: "https://openrouter.ai/api/v1/chat/completions".to_string(),
                secret_ref: "openrouter/api-key".to_string(),
                context_window: 128_000,
                supports_tools: true,
                supports_structured_output: true,
                ..Default::default()
            },
        );

        // 5. Vercel AI Gateway seed (OpenAI-compatible; distinct key from OpenRouter)
        entries.insert(
            "openai/gpt-4o".to_string(),
            ModelCatalogEntry {
                provider: "vercel".to_string(),
                model_name: "openai/gpt-4o".to_string(),
                endpoint: "https://ai-gateway.vercel.sh/v1/chat/completions".to_string(),
                secret_ref: "vercel/api-key".to_string(),
                context_window: 128_000,
                supports_tools: true,
                supports_structured_output: true,
                ..Default::default()
            },
        );

        // 6. Open-weight models. These are data for the gateway ids `zai/glm-5` and
        // `alibaba/qwen3.6-27b` (`gateway_entry` derives the Vercel entry from them); the broker
        // serves them through the gateway, not through the maker's own API. Both gateway ids are
        // confirmed by one k = 1 call per model on the owner's Mac before any paid run.
        entries.insert(
            "glm-5".to_string(),
            ModelCatalogEntry {
                provider: "zai".to_string(),
                model_name: "glm-5".to_string(),
                endpoint: String::new(),
                secret_ref: "zai/api-key".to_string(),
                context_window: 200_000,
                supports_tools: true,
                adapter: Some(AdapterSpec {
                    reasoning_field: "reasoning_content".to_string(),
                    thinking: "strip".to_string(),
                    thinking_off: r#"{"thinking":{"type":"disabled"}}"#.to_string(),
                    // The API accepts only `auto`.
                    tool_choice: false,
                    effort_field: String::new(),
                }),
                profile: Some("open-strong".to_string()),
                ..Default::default()
            },
        );

        // Open-weight models the benchmark runs on Vercel's Token Pass (BB-R67).
        // GLM 5.3, GLM 5.3 Flash and Kimi K3.1 Pro have no documented way to switch thinking off.
        for (provider, name, context_window, thinking, thinking_off) in [
            (
                "deepseek",
                "deepseek-v4.1-flash-1214",
                1_048_576,
                "keep",
                r#"{"thinking":{"type":"disabled"}}"#,
            ),
            ("zai", "glm-5.3-flash", 1_000_000, "strip", ""),
            ("zai", "glm-5.3", 1_000_000, "strip", ""),
            ("moonshotai", "kimi-k3.1-pro", 1_000_000, "keep", ""),
        ] {
            entries.insert(
                name.to_string(),
                ModelCatalogEntry {
                    provider: provider.to_string(),
                    model_name: name.to_string(),
                    secret_ref: format!("{provider}/api-key"),
                    context_window,
                    supports_tools: true,
                    adapter: Some(AdapterSpec {
                        reasoning_field: "reasoning_content".to_string(),
                        thinking: thinking.to_string(),
                        thinking_off: thinking_off.to_string(),
                        tool_choice: false,
                        effort_field: String::new(),
                    }),
                    profile: Some("open-strong".to_string()),
                    ..Default::default()
                },
            );
        }

        entries.insert(
            "qwen3.6-27b".to_string(),
            ModelCatalogEntry {
                provider: "alibaba".to_string(),
                model_name: "qwen3.6-27b".to_string(),
                endpoint: String::new(),
                secret_ref: "alibaba/api-key".to_string(),
                context_window: 262_144,
                supports_tools: true,
                adapter: Some(AdapterSpec {
                    reasoning_field: "reasoning_content".to_string(),
                    // Qwen can emit tool calls inside its thinking.
                    thinking: "off".to_string(),
                    thinking_off: r#"{"enable_thinking":false}"#.to_string(),
                    // Unverified.
                    tool_choice: false,
                    effort_field: String::new(),
                }),
                profile: Some("open-small".to_string()),
                ..Default::default()
            },
        );

        entries.insert(
            "deepseek-v4-pro".to_string(),
            ModelCatalogEntry {
                provider: "deepseek".to_string(),
                model_name: "deepseek-v4-pro".to_string(),
                endpoint: String::new(),
                secret_ref: "deepseek/api-key".to_string(),
                context_window: 1_000_000,
                supports_tools: true,
                adapter: Some(AdapterSpec {
                    reasoning_field: "reasoning_content".to_string(),
                    // A tool round in thinking mode returns 400 unless the reasoning is
                    // sent back.
                    thinking: "keep".to_string(),
                    thinking_off: r#"{"thinking":{"type":"disabled"}}"#.to_string(),
                    // `required` or a named tool returns 400 in thinking mode.
                    tool_choice: false,
                    effort_field: String::new(),
                }),
                profile: Some("open-strong".to_string()),
                ..Default::default()
            },
        );

        Self {
            record_ids: HashMap::new(),
            entries,
            default_model: "claude-3-5-sonnet-latest".to_string(),
            catalog_version: "2026-v3".to_string(),
            effective_date: "2026-09-01".to_string(),
        }
    }

    /// Every built-in entry, in no fixed order. The seed of the `models` table reads this.
    pub fn entries(&self) -> impl Iterator<Item = &ModelCatalogEntry> {
        self.entries.values()
    }

    /// Builds the list a node serves from its stored model records, as `(id, entry)` pairs.
    /// The entry carries what the record stores (names, endpoint, secret name, prices, window,
    /// support flags). Harness-only fields (adapter, profile, cache mode and retention, the
    /// output cap) come from the built-in entry with the same id, else with the same model name;
    /// a record with no built-in entry gets the provider defaults (no output cap). The default
    /// model and the catalog version stay those of the compiled list.
    pub fn from_records(records: Vec<(String, ModelCatalogEntry)>) -> Self {
        let base = Self::new();
        let builtin: HashMap<String, &ModelCatalogEntry> = base
            .entries
            .values()
            .map(|e| (builtin_record_id(&e.model_name), e))
            .collect();
        let mut entries = HashMap::new();
        let mut record_ids = HashMap::new();
        for (id, mut entry) in records {
            match builtin
                .get(&id)
                .copied()
                .or_else(|| base.entries.get(&entry.model_name))
            {
                Some(b) => {
                    entry.cache_mode = b.cache_mode;
                    entry.cache_retention = b.cache_retention;
                    entry.adapter = b.adapter.clone();
                    entry.profile = b.profile.clone();
                    entry.max_output_tokens = b.max_output_tokens;
                }
                None => {
                    entry.cache_mode = default_cache_mode(&entry.provider, &entry.model_name);
                    entry.cache_retention = CacheRetention::default();
                    entry.adapter = None;
                    entry.profile = None;
                    entry.max_output_tokens = 0;
                }
            }
            record_ids.insert(entry.model_name.clone(), id);
            entries.insert(entry.model_name.clone(), entry);
        }
        Self {
            entries,
            record_ids,
            default_model: base.default_model,
            catalog_version: base.catalog_version,
            effective_date: base.effective_date,
        }
    }

    pub fn catalog_version(&self) -> &str {
        &self.catalog_version
    }

    pub fn effective_date(&self) -> &str {
        &self.effective_date
    }

    pub fn price_provenance(&self) -> PriceProvenance {
        PriceProvenance {
            catalog_version: self.catalog_version.clone(),
            pricing_effective_date: self.effective_date.clone(),
            calculation_status: "estimated".to_string(),
        }
    }

    /// The model a request gets when it names none (the last resort of a run's model choice).
    pub fn default_model(&self) -> &str {
        &self.default_model
    }

    pub fn add_entry(&mut self, entry: ModelCatalogEntry) {
        self.entries.insert(entry.model_name.clone(), entry);
    }

    /// Every provider the catalog can route to, sorted: the providers of its entries plus
    /// the two gateways.
    pub fn provider_names(&self) -> Vec<String> {
        let mut names: std::collections::BTreeSet<String> =
            self.entries.values().map(|e| e.provider.clone()).collect();
        names.insert("vercel".to_string());
        names.insert("openrouter".to_string());
        names.into_iter().collect()
    }

    pub fn knows_provider(&self, provider: &str) -> bool {
        self.provider_names().iter().any(|p| p == provider)
    }

    pub fn get(&self, model_name: &str) -> Option<&ModelCatalogEntry> {
        self.entries.get(model_name)
    }

    /// The record that prices `model`: the one with exactly that model name, else the maker's
    /// record for a gateway id.
    fn pricing_record(&self, model: &str) -> Option<&ModelCatalogEntry> {
        self.get(model)
            .or_else(|| self.direct_entry_for_gateway(model))
    }

    /// The id of the record that prices `model` (MR-R24). `None` when no record prices it.
    pub fn pricing_record_id(&self, model: &str) -> Option<String> {
        let record = self.pricing_record(model).filter(|r| !r.is_unpriced())?;
        Some(
            self.record_ids
                .get(&record.model_name)
                .cloned()
                .unwrap_or_else(|| builtin_record_id(&record.model_name)),
        )
    }

    /// The maker's own catalog entry behind a gateway model id: `anthropic/claude-haiku-5.5`
    /// is `claude-haiku-5-5`. Any maker with a direct entry counts: Anthropic and OpenAI
    /// under any gateway prefix, every other maker (`zai`, `deepseek`, `alibaba`, ...) when
    /// the id's prefix names the entry's provider. Transports (gateway, router, mock) are
    /// not makers. `None` otherwise.
    fn direct_entry_for_gateway(&self, gateway_id: &str) -> Option<&ModelCatalogEntry> {
        let (maker, name) = gateway_id.split_once('/')?;
        let candidates = [name.to_string(), name.replace('.', "-")];
        candidates.iter().find_map(|c| {
            self.entries.get(c).filter(|e| {
                e.provider == "anthropic"
                    || e.provider == "openai"
                    || (e.provider == maker && !is_transport(&e.provider))
            })
        })
    }

    /// The record with this exact name, ready to be called on its own provider: how a role
    /// model (helper, advisor, reader) and a fallback model are looked up.
    pub fn callable_entry(&self, model_name: &str) -> Option<ModelCatalogEntry> {
        let mut entry = self.get(model_name)?.clone();
        self.apply_maker_behaviour(&mut entry);
        Some(entry)
    }

    /// A model sent to Vercel behaves as its maker's model does (thinking, harness profile),
    /// whatever its own record says. The maker's entry is the one in the code when an operator
    /// moved the maker's record to another provider.
    fn apply_maker_behaviour(&self, entry: &mut ModelCatalogEntry) {
        static BUILT_IN: OnceLock<ModelCatalog> = OnceLock::new();
        if entry.provider != "vercel" {
            return;
        }
        if let Some(maker) = self
            .direct_entry_for_gateway(&entry.model_name)
            .or_else(|| {
                BUILT_IN
                    .get_or_init(ModelCatalog::new)
                    .direct_entry_for_gateway(&entry.model_name)
            })
        {
            entry.adapter = maker.adapter.clone();
            entry.profile = maker.profile.clone();
        }
    }

    /// A gateway entry for `gateway_id` with the maker's record: what a gateway id with no
    /// record of its own gets. `None` when no direct entry covers it.
    pub fn gateway_entry(&self, gateway_id: &str) -> Option<ModelCatalogEntry> {
        let d = self.direct_entry_for_gateway(gateway_id)?;
        Some(ModelCatalogEntry {
            provider: "vercel".to_string(),
            model_name: gateway_id.to_string(),
            endpoint: GATEWAY_ENDPOINT.to_string(),
            secret_ref: GATEWAY_SECRET_REF.to_string(),
            price_prompt_micro: d.price_prompt_micro,
            price_completion_micro: d.price_completion_micro,
            context_window: d.context_window,
            supports_tools: d.supports_tools,
            supports_structured_output: d.supports_structured_output,
            price_cache_read_micro: d.price_cache_read_micro,
            price_cache_write_micro: d.price_cache_write_micro,
            price_cache_write_long_micro: d.price_cache_write_long_micro,
            cache_mode: default_cache_mode("vercel", gateway_id),
            cache_retention: CacheRetention::default(),
            adapter: d.adapter.clone(),
            profile: d.profile.clone(),
            max_output_tokens: 0,
            input_image: d.input_image,
        })
    }

    /// The entry that prices a model: its own record, or, for a gateway id
    /// (`anthropic/claude-haiku-5.5`) without one, the gateway entry at the maker's prices.
    pub fn list_price_entry(&self, model: &str) -> Option<ModelCatalogEntry> {
        self.get(model)
            .cloned()
            .or_else(|| self.gateway_entry(model))
    }

    /// The micro-USD price of `prompt` / `completion` tokens, `None` when no record prices the
    /// model. Cache tokens are charged at the input price.
    pub fn estimate_list_micro(&self, model: &str, prompt: i64, completion: i64) -> Option<i64> {
        let e = self.pricing_record(model).filter(|e| !e.is_unpriced())?;
        let micro = (prompt as i128 * e.price_prompt_micro as i128
            + completion as i128 * e.price_completion_micro as i128)
            / 1_000_000;
        Some(micro as i64)
    }

    pub fn resolve(
        &self,
        pref: Option<&ModelPreference>,
        requirements: Option<&ModelRequirements>,
    ) -> Result<ModelCatalogEntry, VamInferenceError> {
        // 1. Identify model name to resolve
        let model_name = if let Some(p) = pref {
            if !p.model_name.is_empty() {
                p.model_name.as_str()
            } else if !p.provider.is_empty() {
                // The provider's first model by name: a fixed pick, whatever the map's order.
                let found = self
                    .entries
                    .values()
                    .filter(|e| e.provider == p.provider)
                    .min_by(|a, b| a.model_name.cmp(&b.model_name));
                if let Some(entry) = found {
                    entry.model_name.as_str()
                } else {
                    return Err(VamInferenceError::ModelNotFound {
                        model_name: format!("No models found for provider '{}'", p.provider),
                    });
                }
            } else {
                self.default_model.as_str()
            }
        } else {
            self.default_model.as_str()
        };

        // Preference provider "vercel" wins before static lookup so slash ids
        // already owned by OpenRouter (e.g. openai/gpt-4o-mini) route to the gateway.
        let mut entry = if pref.map(|p| p.provider.as_str()) == Some("vercel") {
            // The record with this exact name sets price, window, types and support flags; the
            // route is always the gateway's. Else the maker's record, else a free dynamic entry.
            match self.get(model_name) {
                Some(record) => ModelCatalogEntry {
                    provider: "vercel".to_string(),
                    endpoint: GATEWAY_ENDPOINT.to_string(),
                    secret_ref: GATEWAY_SECRET_REF.to_string(),
                    cache_mode: default_cache_mode("vercel", model_name),
                    cache_retention: CacheRetention::default(),
                    max_output_tokens: 0,
                    ..record.clone()
                },
                None => self
                    .gateway_entry(model_name)
                    .unwrap_or_else(|| ModelCatalogEntry {
                        provider: "vercel".to_string(),
                        model_name: model_name.to_string(),
                        endpoint: GATEWAY_ENDPOINT.to_string(),
                        secret_ref: GATEWAY_SECRET_REF.to_string(),
                        context_window: 128_000,
                        supports_tools: true,
                        supports_structured_output: true,
                        cache_mode: default_cache_mode("vercel", model_name),
                        ..Default::default()
                    }),
            }
        } else if let Some(e) = self.get(model_name).cloned() {
            e
        } else if pref.map(|p| p.provider.as_str()) == Some("openrouter") {
            // Dynamic OpenRouter model, only when the host said so. The host always sets the
            // provider; a slash id without one is not guessed (it is not found, below).
            let maker = self
                .direct_entry_for_gateway(model_name)
                .cloned()
                .unwrap_or_default();
            ModelCatalogEntry {
                provider: "openrouter".to_string(),
                model_name: model_name.to_string(),
                endpoint: "https://openrouter.ai/api/v1/chat/completions".to_string(),
                secret_ref: "openrouter/api-key".to_string(),
                price_prompt_micro: maker.price_prompt_micro,
                price_completion_micro: maker.price_completion_micro,
                price_cache_read_micro: maker.price_cache_read_micro,
                price_cache_write_micro: maker.price_cache_write_micro,
                price_cache_write_long_micro: maker.price_cache_write_long_micro,
                context_window: 128_000,
                supports_tools: true,
                supports_structured_output: true,
                cache_mode: default_cache_mode("openrouter", model_name),
                ..Default::default()
            }
        } else {
            let hint = if model_name.contains('/') {
                " (no provider was set for this model; the host sets it at run creation: use \
                 `vercel` or `openrouter`)"
            } else {
                ""
            };
            return Err(VamInferenceError::ModelNotFound {
                model_name: format!("{model_name}{hint}"),
            });
        };

        self.apply_maker_behaviour(&mut entry);

        // 2. Validate against requirements if present
        if let Some(reqs) = requirements {
            if reqs.min_context_tokens > 0 && entry.context_window < reqs.min_context_tokens {
                return Err(VamInferenceError::InvalidRequest {
                    reason: format!(
                        "Model '{}' context window {} is smaller than min required {}",
                        entry.model_name, entry.context_window, reqs.min_context_tokens
                    ),
                });
            }

            if reqs.requires_tool_calling && !entry.supports_tools {
                return Err(VamInferenceError::InvalidRequest {
                    reason: format!("Model '{}' does not support tool calling", entry.model_name),
                });
            }

            if reqs.requires_structured_output && !entry.supports_structured_output {
                return Err(VamInferenceError::InvalidRequest {
                    reason: format!(
                        "Model '{}' does not support structured output",
                        entry.model_name
                    ),
                });
            }

            if let Some(ref max_cost) = reqs.max_cost_per_million_tokens {
                if max_cost.currency == "USD" {
                    // Check prompt cost as simple gating proxy
                    if entry.price_prompt_micro > max_cost.micro_amount {
                        return Err(VamInferenceError::InvalidRequest {
                            reason: format!(
                                "Model '{}' prompt cost ${:.6} exceeds max allowed cost ${:.6}",
                                entry.model_name,
                                entry.price_prompt_micro as f64 / 1_000_000.0,
                                max_cost.micro_amount as f64 / 1_000_000.0
                            ),
                        });
                    }
                }
            }
        }

        Ok(entry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vam_spec::v1::Cost;

    #[test]
    fn no_built_in_entry_has_a_price() {
        let catalog = ModelCatalog::new();
        for e in catalog.entries() {
            assert_eq!(prices(e), [0; 5], "{}", e.model_name);
        }
        // Nothing but the price went.
        let sonnet = catalog.get("claude-sonnet-5-5").unwrap();
        assert_eq!(
            (sonnet.context_window, sonnet.supports_tools),
            (200_000, true)
        );
        assert_eq!(sonnet.max_output_tokens, CLAUDE_5_5_MAX_OUTPUT_TOKENS);
    }

    #[test]
    fn the_exact_record_prices_a_vercel_call() {
        let mut records = priced_builtins();
        let mut own = own_record("vercel", "anthropic/claude-haiku-5.5", OWN);
        own.1.context_window = 90_000;
        own.1.supports_tools = false;
        records.push(own);
        let catalog = ModelCatalog::from_records(records);
        let e = catalog
            .resolve(Some(&pref("vercel", "anthropic/claude-haiku-5.5")), None)
            .unwrap();
        assert_eq!(prices(&e), OWN);
        assert_eq!((e.context_window, e.supports_tools), (90_000, false));
        assert!(!e.input_image);
        assert_eq!(e.provider, "vercel");
        assert_eq!(e.endpoint, GATEWAY_ENDPOINT);
        assert_eq!(e.secret_ref, GATEWAY_SECRET_REF);
        assert_eq!(e.cache_mode, CacheMode::GatewayAuto);
        assert_eq!(
            catalog.estimate_list_micro("anthropic/claude-haiku-5.5", 1_000_000, 1_000_000),
            Some(OWN[0] + OWN[1])
        );
    }

    #[test]
    fn a_name_without_a_record_uses_the_makers_price() {
        let catalog = ModelCatalog::from_records(priced_builtins());
        let e = catalog
            .resolve(Some(&pref("vercel", "anthropic/claude-haiku-5.5")), None)
            .unwrap();
        assert_eq!(e.provider, "vercel");
        assert_eq!(e.endpoint, GATEWAY_ENDPOINT);
        assert_eq!(prices(&e), HAIKU);
        assert_eq!((e.context_window, e.max_output_tokens), (200_000, 0));
        assert!(e.input_image);
        let opus = catalog.gateway_entry("anthropic/claude-opus-5.5").unwrap();
        assert_eq!(prices(&opus), OPUS);
        // A name with no record and no maker stays free.
        let other = catalog
            .resolve(Some(&pref("vercel", "qwen/qwen3-max")), None)
            .unwrap();
        assert_eq!(prices(&other), [0; 5]);
        assert_eq!(other.endpoint, GATEWAY_ENDPOINT);
        assert!(!other.input_image);
        assert!(catalog.gateway_entry("qwen/qwen3-max").is_none());
        assert!(catalog.gateway_entry("claude-haiku-5-5").is_none());
        assert!(catalog.list_price_entry("no-such-model").is_none());
        assert_eq!(catalog.estimate_list_micro("no-such-model", 10, 10), None);
    }

    #[test]
    fn an_openrouter_name_uses_the_makers_price_and_keeps_its_route() {
        let catalog = ModelCatalog::from_records(priced_builtins());
        let e = catalog
            .resolve(
                Some(&pref("openrouter", "anthropic/claude-sonnet-5.5")),
                None,
            )
            .unwrap();
        assert_eq!(prices(&e), SONNET);
        assert_eq!(e.provider, "openrouter");
        assert_eq!(e.endpoint, "https://openrouter.ai/api/v1/chat/completions");
        assert_eq!(e.secret_ref, "openrouter/api-key");
        assert_eq!(e.model_name, "anthropic/claude-sonnet-5.5");
        assert_eq!((e.context_window, e.max_output_tokens), (128_000, 0));
        assert!(e.adapter.is_none() && e.profile.is_none() && !e.input_image);
    }

    #[test]
    fn usage_names_the_record_that_priced_the_call() {
        let mut records = priced_builtins();
        records.push(own_record("vercel", "anthropic/claude-opus-5.5", OWN));
        let catalog = ModelCatalog::from_records(records);
        for (provider, model, id, price) in [
            (
                "anthropic",
                "claude-sonnet-5-5",
                "claude-sonnet-5-5",
                SONNET,
            ),
            (
                "vercel",
                "anthropic/claude-sonnet-5.5",
                "claude-sonnet-5-5",
                SONNET,
            ),
            (
                "openrouter",
                "anthropic/claude-haiku-5.5",
                "claude-haiku-5-5",
                HAIKU,
            ),
            (
                "vercel",
                "anthropic/claude-opus-5.5",
                "own-anthropic--claude-opus-5.5",
                OWN,
            ),
        ] {
            let e = catalog.resolve(Some(&pref(provider, model)), None).unwrap();
            assert_eq!(prices(&e), price, "{model}");
            assert_eq!(catalog.pricing_record_id(model).as_deref(), Some(id));
        }
        assert_eq!(catalog.pricing_record_id("nope/unknown"), None);
    }

    #[test]
    fn an_own_vercel_record_keeps_the_makers_thinking_settings() {
        let mut records = records_of_builtins();
        records.push(own_record("vercel", "zai/glm-5.3", OWN));
        records.push(own_record("vercel", "deepseek/deepseek-v4-pro", OWN));
        let catalog = ModelCatalog::from_records(records);
        let builtin = ModelCatalog::new();
        for (name, maker) in [
            ("zai/glm-5.3", "glm-5.3"),
            ("deepseek/deepseek-v4-pro", "deepseek-v4-pro"),
        ] {
            let maker = builtin.get(maker).unwrap();
            // With the host's provider and with the record's alone.
            for provider in ["vercel", ""] {
                let e = catalog.resolve(Some(&pref(provider, name)), None).unwrap();
                assert_eq!(prices(&e), OWN, "{name}");
                assert!(e.adapter.is_some());
                assert_eq!(e.adapter, maker.adapter, "{name}");
                assert_eq!(e.profile, maker.profile, "{name}");
            }
            // A role or fallback model is looked up by name alone.
            let role = catalog.callable_entry(name).unwrap();
            assert_eq!(prices(&role), OWN, "{name}");
            assert_eq!(role.adapter, maker.adapter, "{name}");
            assert_eq!(role.profile, maker.profile, "{name}");
        }
        assert!(catalog.callable_entry("no-such-model").is_none());
    }

    #[test]
    fn a_makers_record_moved_to_another_provider_keeps_the_thinking_settings() {
        let mut records = records_of_builtins();
        for (_, e) in records.iter_mut() {
            if e.model_name == "deepseek-v4-pro" {
                e.provider = "vercel".to_string();
            }
        }
        let name = "deepseek/deepseek-v4-pro";
        records.push(own_record("vercel", name, OWN));
        let catalog = ModelCatalog::from_records(records);
        let builtin = ModelCatalog::new();
        let e = catalog.resolve(Some(&pref("vercel", name)), None).unwrap();
        assert!(e.adapter.is_some());
        assert_eq!(e.adapter, builtin.get("deepseek-v4-pro").unwrap().adapter);
    }

    #[test]
    fn a_record_of_another_provider_does_not_move_a_vercel_call() {
        let mut records = records_of_builtins();
        let mini = records
            .iter_mut()
            .find(|(id, _)| id == "openai--gpt-4o-mini")
            .unwrap();
        set_prices(&mut mini.1, OWN);
        assert_eq!(mini.1.provider, "openrouter");
        let catalog = ModelCatalog::from_records(records);
        let e = catalog
            .resolve(Some(&pref("vercel", "openai/gpt-4o-mini")), None)
            .unwrap();
        assert_eq!(e.provider, "vercel");
        assert_eq!(e.endpoint, GATEWAY_ENDPOINT);
        assert_eq!(e.secret_ref, GATEWAY_SECRET_REF);
        assert_eq!(
            e.cache_mode,
            default_cache_mode("vercel", "openai/gpt-4o-mini")
        );
        assert_eq!(prices(&e), OWN);
    }

    #[test]
    fn a_record_without_a_price_prices_nothing() {
        let mut records = priced_builtins();
        // Cache prices alone do not price a record, and the priced maker is not asked.
        records.push(own_record(
            "vercel",
            "anthropic/claude-haiku-5.5",
            [0, 0, 10, 20, 30],
        ));
        let catalog = ModelCatalog::from_records(records);
        assert_eq!(prices(catalog.get("gpt-4o").unwrap()), GPT);
        for name in ["anthropic/claude-haiku-5.5", "openai/gpt-4o"] {
            let e = catalog.resolve(Some(&pref("vercel", name)), None).unwrap();
            let mut u = usage(1_000_000, 1_000, 5_000, 700);
            u.cache_creation_long_tokens = 700;
            assert_eq!(e.cost_micro(&u), 0, "{name}");
            assert_eq!(catalog.pricing_record_id(name), None, "{name}");
            assert_eq!(catalog.estimate_list_micro(name, 10, 10), None, "{name}");
        }
        assert_eq!(catalog.pricing_record_id("mock-model"), None);
        // One of the two prices is enough.
        let mut one = own_record("anthropic", "one", [0, 5, 0, 0, 0]);
        one.1.context_window = 1;
        let catalog = ModelCatalog::from_records(vec![one]);
        assert_eq!(catalog.pricing_record_id("one").as_deref(), Some("own-one"));
    }

    #[test]
    fn one_hour_writes_cost_the_records_long_price_or_the_normal_one() {
        let mut u = usage(1_000_000, 0, 0, 1_000_000);
        u.cache_creation_long_tokens = 1_000_000;
        for (write, long, want) in [(2_000, 3_000, 3_000), (2_000, 0, 2_000), (0, 0, 1_000)] {
            // The long price is the record's, on a built-in id too.
            let mut records = records_of_builtins();
            let haiku = records
                .iter_mut()
                .find(|(id, _)| id == "claude-haiku-5-5")
                .unwrap();
            set_prices(&mut haiku.1, [1_000, 0, 0, write, long]);
            let catalog = ModelCatalog::from_records(records);
            assert_eq!(
                catalog.get("claude-haiku-5-5").unwrap().cost_micro(&u),
                want
            );
        }
    }

    /// Test prices, not real ones: input, output, cache read, cache write, long cache write.
    const HAIKU: [i64; 5] = [100_000, 500_000, 10_000, 125_000, 200_000];
    const SONNET: [i64; 5] = [2_000_000, 10_000_000, 200_000, 2_500_000, 4_000_000];
    const OPUS: [i64; 5] = [4_000_000, 20_000_000, 200_000, 5_000_000, 8_000_000];
    const GPT: [i64; 5] = [5_000_000, 15_000_000, 2_500_000, 0, 0];
    const OWN: [i64; 5] = [7_000, 9_000, 11, 13, 17];

    fn prices(e: &ModelCatalogEntry) -> [i64; 5] {
        [
            e.price_prompt_micro,
            e.price_completion_micro,
            e.price_cache_read_micro,
            e.price_cache_write_micro,
            e.price_cache_write_long_micro,
        ]
    }

    fn set_prices(e: &mut ModelCatalogEntry, p: [i64; 5]) {
        e.price_prompt_micro = p[0];
        e.price_completion_micro = p[1];
        e.price_cache_read_micro = p[2];
        e.price_cache_write_micro = p[3];
        e.price_cache_write_long_micro = p[4];
    }

    /// An operator's record, id `own-<name with -- for />`.
    fn own_record(provider: &str, name: &str, p: [i64; 5]) -> (String, ModelCatalogEntry) {
        let mut entry = ModelCatalogEntry {
            provider: provider.to_string(),
            model_name: name.to_string(),
            context_window: 100_000,
            supports_tools: true,
            ..Default::default()
        };
        set_prices(&mut entry, p);
        (format!("own-{}", builtin_record_id(name)), entry)
    }

    /// The builtin records with test prices on the Claude 5.5 entries and `gpt-4o`.
    fn priced_builtins() -> Vec<(String, ModelCatalogEntry)> {
        let mut records = records_of_builtins();
        for (id, entry) in &mut records {
            match id.as_str() {
                "claude-haiku-5-5" => set_prices(entry, HAIKU),
                "claude-sonnet-5-5" => set_prices(entry, SONNET),
                "claude-opus-5-5" => set_prices(entry, OPUS),
                "gpt-4o" => set_prices(entry, GPT),
                _ => {}
            }
        }
        records
    }

    fn priced(name: &str) -> ModelCatalogEntry {
        ModelCatalog::from_records(priced_builtins())
            .get(name)
            .unwrap()
            .clone()
    }

    /// The builtin list as `(id, entry)` records with the harness-only fields cleared, the way
    /// a stored row carries it.
    fn records_of_builtins() -> Vec<(String, ModelCatalogEntry)> {
        ModelCatalog::new()
            .entries()
            .map(|e| {
                (
                    builtin_record_id(&e.model_name),
                    ModelCatalogEntry {
                        adapter: None,
                        profile: None,
                        cache_mode: CacheMode::default(),
                        cache_retention: CacheRetention::default(),
                        // Records store no output cap; it comes back from the built-in entry.
                        max_output_tokens: 0,
                        ..e.clone()
                    },
                )
            })
            .collect()
    }

    #[test]
    fn claude_5_5_entries_carry_a_64k_output_cap() {
        let catalog = ModelCatalog::new();
        for e in catalog.entries() {
            let want = match e.model_name.as_str() {
                "claude-opus-5-5" | "claude-sonnet-5-5" | "claude-haiku-5-5" => 64_000,
                _ => 0,
            };
            assert_eq!(e.max_output_tokens, want, "{}", e.model_name);
        }
    }

    #[test]
    fn operator_records_get_no_output_cap() {
        let mut records = records_of_builtins();
        records.push((
            "team-haiku".to_string(),
            ModelCatalogEntry {
                provider: "anthropic".to_string(),
                model_name: "team-haiku".to_string(),
                max_output_tokens: 99_999,
                ..Default::default()
            },
        ));
        let catalog = ModelCatalog::from_records(records);
        // A record with a built-in id gets the built-in cap, by exact id.
        assert_eq!(
            catalog.get("claude-haiku-5-5").unwrap().max_output_tokens,
            64_000
        );
        assert_eq!(
            catalog.get("claude-sonnet-5-5").unwrap().max_output_tokens,
            64_000
        );
        // Any other record gets none, whatever it carried in.
        assert_eq!(catalog.get("team-haiku").unwrap().max_output_tokens, 0);
        // A gateway entry gets none, even for a Claude model.
        assert_eq!(
            catalog
                .gateway_entry("anthropic/claude-haiku-5.5")
                .unwrap()
                .max_output_tokens,
            0
        );
    }

    #[test]
    fn operator_override_keeps_builtin_harness_fields() {
        let builtin = ModelCatalog::new();
        let mut records = records_of_builtins();
        // The operator overrides the open-weight entry's price and adds a new Anthropic row.
        let deepseek = records
            .iter_mut()
            .find(|(id, _)| id == "deepseek-v4-pro")
            .unwrap();
        deepseek.1.price_prompt_micro = 123_456;
        records.push((
            "team-haiku".to_string(),
            ModelCatalogEntry {
                provider: "anthropic".to_string(),
                model_name: "team-haiku".to_string(),
                endpoint: "https://api.anthropic.com/v1/messages".to_string(),
                secret_ref: "anthropic/api-key".to_string(),
                price_prompt_micro: 800_000,
                ..Default::default()
            },
        ));
        let catalog = ModelCatalog::from_records(records);

        let overridden = catalog.get("deepseek-v4-pro").unwrap();
        let original = builtin.get("deepseek-v4-pro").unwrap();
        assert_eq!(overridden.price_prompt_micro, 123_456);
        assert_eq!(overridden.adapter, original.adapter);
        assert!(overridden.adapter.is_some());
        assert_eq!(overridden.profile, original.profile);
        let sonnet = catalog.get("claude-sonnet-5-5").unwrap();
        let sonnet_builtin = builtin.get("claude-sonnet-5-5").unwrap();
        assert_eq!(sonnet.cache_mode, sonnet_builtin.cache_mode);
        assert_eq!(sonnet.cache_retention, sonnet_builtin.cache_retention);
        // An operator-only row takes the provider defaults.
        let added = catalog.get("team-haiku").unwrap();
        assert_eq!(
            added.cache_mode,
            default_cache_mode("anthropic", "team-haiku")
        );
        assert_eq!(added.price_cache_write_long_micro, 0);
        assert!(added.adapter.is_none() && added.profile.is_none());
        assert_eq!(catalog.default_model(), builtin.default_model());
    }

    #[test]
    fn claude_5_5_models_are_in_the_catalog_and_the_default_is_unchanged() {
        let catalog = ModelCatalog::new();
        let sonnet = catalog.get("claude-sonnet-5-5").expect("sonnet 5.5");
        assert_eq!(sonnet.provider, "anthropic");
        assert_eq!(sonnet.secret_ref, "anthropic/api-key");
        let haiku = catalog.get("claude-haiku-5-5").expect("haiku 5.5");
        assert_eq!(haiku.provider, "anthropic");
        let default = catalog.resolve(None, None).unwrap();
        assert_eq!(default.model_name, "claude-3-5-sonnet-latest");
    }

    #[test]
    fn test_catalog_resolve_default() {
        let catalog = ModelCatalog::new();
        let entry = catalog.resolve(None, None).unwrap();
        assert_eq!(entry.model_name, "claude-3-5-sonnet-latest");
        assert_eq!(entry.provider, "anthropic");
    }

    #[test]
    fn test_catalog_resolve_preference() {
        let catalog = ModelCatalog::new();
        let pref = ModelPreference {
            provider: "openai".to_string(),
            model_name: "gpt-4o".to_string(),
            temperature: 0.0,
            top_p: 0.0,
            max_completion_tokens: 0,
        };
        let entry = catalog.resolve(Some(&pref), None).unwrap();
        assert_eq!(entry.model_name, "gpt-4o");
        assert_eq!(entry.provider, "openai");
    }

    #[test]
    fn test_catalog_resolve_requirements_valid() {
        let catalog = ModelCatalog::new();
        let reqs = ModelRequirements {
            min_context_tokens: 100_000,
            requires_tool_calling: true,
            requires_structured_output: true,
            required_modalities: vec![],
            max_cost_per_million_tokens: Some(Cost {
                currency: "USD".to_string(),
                micro_amount: 10_000_000, // $10.00 max
            }),
        };
        let entry = catalog.resolve(None, Some(&reqs)).unwrap();
        assert_eq!(entry.model_name, "claude-3-5-sonnet-latest");
    }

    #[test]
    fn test_catalog_resolve_requirements_invalid_cost() {
        let mut records = records_of_builtins();
        let default = records
            .iter_mut()
            .find(|(id, _)| id == "claude-3-5-sonnet-latest")
            .unwrap();
        set_prices(&mut default.1, SONNET);
        let catalog = ModelCatalog::from_records(records);
        let reqs = ModelRequirements {
            min_context_tokens: 100_000,
            requires_tool_calling: true,
            requires_structured_output: true,
            required_modalities: vec![],
            max_cost_per_million_tokens: Some(Cost {
                currency: "USD".to_string(),
                micro_amount: 1_000_000, // $1.00 max
            }),
        };
        let res = catalog.resolve(None, Some(&reqs));
        assert!(res.is_err());
        assert!(res
            .unwrap_err()
            .to_string()
            .contains("exceeds max allowed cost"));
    }

    #[test]
    fn test_catalog_resolve_vercel_overrides_openrouter_static() {
        let catalog = ModelCatalog::new();
        // Static catalog owns openai/gpt-4o-mini as OpenRouter; vercel preference must win.
        let static_entry = catalog.get("openai/gpt-4o-mini").unwrap();
        assert_eq!(static_entry.provider, "openrouter");

        let pref = ModelPreference {
            provider: "vercel".to_string(),
            model_name: "openai/gpt-4o-mini".to_string(),
            temperature: 0.0,
            top_p: 0.0,
            max_completion_tokens: 0,
        };
        let entry = catalog.resolve(Some(&pref), None).unwrap();
        assert_eq!(entry.provider, "vercel");
        assert_eq!(entry.model_name, "openai/gpt-4o-mini");
        assert_eq!(
            entry.endpoint,
            "https://ai-gateway.vercel.sh/v1/chat/completions"
        );
        assert_eq!(entry.secret_ref, "vercel/api-key");
    }

    #[test]
    fn test_catalog_resolve_vercel_haiku_uses_gateway() {
        let catalog = ModelCatalog::new();
        let pref = ModelPreference {
            provider: "vercel".to_string(),
            model_name: "anthropic/claude-haiku-5.5".to_string(),
            temperature: 0.0,
            top_p: 0.0,
            max_completion_tokens: 0,
        };
        let entry = catalog.resolve(Some(&pref), None).unwrap();
        assert_eq!(entry.provider, "vercel");
        assert_eq!(entry.model_name, "anthropic/claude-haiku-5.5");
        assert_eq!(
            entry.endpoint,
            "https://ai-gateway.vercel.sh/v1/chat/completions"
        );
        assert_eq!(entry.secret_ref, "vercel/api-key");
    }

    #[test]
    fn test_catalog_resolve_openrouter_preference_still_works() {
        let catalog = ModelCatalog::new();
        let pref = ModelPreference {
            provider: "openrouter".to_string(),
            model_name: "openai/gpt-4o-mini".to_string(),
            temperature: 0.0,
            top_p: 0.0,
            max_completion_tokens: 0,
        };
        let entry = catalog.resolve(Some(&pref), None).unwrap();
        assert_eq!(entry.provider, "openrouter");
        assert_eq!(
            entry.endpoint,
            "https://openrouter.ai/api/v1/chat/completions"
        );
        assert_eq!(entry.secret_ref, "openrouter/api-key");
    }

    #[test]
    fn test_catalog_resolve_bare_slash_without_provider_is_not_found() {
        let catalog = ModelCatalog::new();
        let mut pref = ModelPreference {
            provider: String::new(),
            model_name: "meta-llama/llama-3.1-8b-instruct".to_string(),
            temperature: 0.0,
            top_p: 0.0,
            max_completion_tokens: 0,
        };
        let err = catalog.resolve(Some(&pref), None).unwrap_err();
        let text = err.to_string();
        assert!(text.contains("meta-llama/llama-3.1-8b-instruct"), "{text}");
        assert!(
            text.contains("vercel") && text.contains("openrouter"),
            "{text}"
        );
        // With the host's provider the same id resolves.
        pref.provider = "openrouter".to_string();
        let entry = catalog.resolve(Some(&pref), None).unwrap();
        assert_eq!(entry.provider, "openrouter");
        assert_eq!(entry.secret_ref, "openrouter/api-key");
        pref.provider = "vercel".to_string();
        let entry = catalog.resolve(Some(&pref), None).unwrap();
        assert_eq!(entry.secret_ref, "vercel/api-key");
    }

    #[test]
    fn test_catalog_provider_names_include_gateways() {
        let catalog = ModelCatalog::new();
        assert!(catalog.knows_provider("vercel"));
        assert!(catalog.knows_provider("openrouter"));
        assert!(catalog.knows_provider("anthropic"));
        assert!(!catalog.knows_provider("nokey"));
    }

    fn usage(prompt: i32, completion: i32, cached: i32, written: i32) -> vam_spec::v1::TokenUsage {
        vam_spec::v1::TokenUsage {
            prompt_tokens: prompt,
            completion_tokens: completion,
            cached_tokens: cached,
            total_tokens: prompt + completion,
            cache_creation_tokens: written,
            cached_tokens_unknown: false,
            cache_creation_long_tokens: 0,
        }
    }

    #[test]
    fn cost_charges_cached_and_written_tokens_at_their_prices() {
        let sonnet = priced("claude-sonnet-5-5");
        // 1M prompt tokens: 700k uncached at $2, 200k read at $0.20, 100k
        // written (5 minutes) at $2.50; 100k completion at $10.
        let u = usage(1_000_000, 100_000, 200_000, 100_000);
        let expected = 700_000 * 2_000_000 / 1_000_000
            + 200_000 * 200_000 / 1_000_000
            + 100_000 * 2_500_000 / 1_000_000
            + 100_000 * 10_000_000 / 1_000_000;
        assert_eq!(sonnet.cost_micro(&u), expected);
        // Full price for the same prompt is more.
        assert!(sonnet.cost_micro(&u) < sonnet.cost_micro(&usage(1_000_000, 100_000, 0, 0)));
        // One hour writes cost 2x input.
        let mut long = usage(1_000_000, 0, 0, 100_000);
        long.cache_creation_long_tokens = 100_000;
        assert_eq!(
            sonnet.cost_micro(&long),
            900_000 * 2 + 100_000 * 4_000_000 / 1_000_000
        );
    }

    #[test]
    fn unpriced_cache_falls_back_to_the_input_price_and_unknown_is_full_price() {
        let entry = ModelCatalogEntry {
            price_prompt_micro: 1_000_000,
            price_completion_micro: 2_000_000,
            ..Default::default()
        };
        assert_eq!(
            entry.cost_micro(&usage(1_000_000, 0, 500_000, 100_000)),
            1_000_000
        );
        let priced = priced("claude-haiku-5-5");
        let mut unknown = usage(1_000_000, 0, 0, 0);
        unknown.cached_tokens_unknown = true;
        unknown.cached_tokens = 900_000;
        assert_eq!(priced.cost_micro(&unknown), 100_000);
    }

    #[test]
    fn cost_never_goes_negative_on_inconsistent_usage() {
        let entry = priced("claude-sonnet-5-5");
        let cost = entry.cost_micro(&usage(100, 0, 500, 500));
        assert!(cost >= 0);
    }

    #[test]
    fn catalog_cache_defaults() {
        let catalog = ModelCatalog::new();
        let sonnet = catalog.get("claude-sonnet-5-5").unwrap();
        assert_eq!(sonnet.cache_mode, CacheMode::ExplicitBreakpoints);
        assert_eq!(sonnet.cache_retention, CacheRetention::Long);
        assert_eq!(
            catalog.get("gpt-4o").unwrap().cache_mode,
            CacheMode::PromptKey
        );
        assert_eq!(
            catalog.get("mock-model").unwrap().cache_mode,
            CacheMode::Implicit
        );
        let vercel = pref("vercel", "anthropic/claude-sonnet-5-5");
        let entry = catalog.resolve(Some(&vercel), None).unwrap();
        assert_eq!(entry.cache_mode, CacheMode::GatewayAuto);
        let router = pref("openrouter", "anthropic/claude-sonnet-5-5");
        let entry = catalog.resolve(Some(&router), None).unwrap();
        assert_eq!(entry.cache_mode, CacheMode::ExplicitBreakpoints);
        assert_eq!(entry.cache_retention, CacheRetention::Short);
        let other = pref("openrouter", "meta/llama");
        assert_eq!(
            catalog.resolve(Some(&other), None).unwrap().cache_mode,
            CacheMode::Implicit
        );
    }

    /// A test-only maker entry: not a real model, so it asserts no real price.
    fn fixture_entry(provider: &str, name: &str) -> ModelCatalogEntry {
        ModelCatalogEntry {
            provider: provider.to_string(),
            model_name: name.to_string(),
            price_prompt_micro: 700_000,
            price_completion_micro: 2_800_000,
            price_cache_read_micro: 100_000,
            context_window: 256_000,
            supports_tools: true,
            adapter: Some(AdapterSpec {
                reasoning_field: "reasoning_content".to_string(),
                thinking: "strip".to_string(),
                thinking_off: r#"{"thinking":{"type":"disabled"}}"#.to_string(),
                tool_choice: false,
                effort_field: String::new(),
            }),
            profile: Some("open-strong".to_string()),
            ..Default::default()
        }
    }

    #[test]
    fn any_maker_with_a_direct_entry_prices_its_gateway_id() {
        let mut catalog = ModelCatalog::new();
        catalog.add_entry(fixture_entry("zai", "fixture-glm"));
        catalog.add_entry(fixture_entry("deepseek", "fixture-ds"));
        // Resolved through the gateway: maker price, maker named, adapter and profile carried.
        let e = catalog
            .resolve(Some(&pref("vercel", "zai/fixture-glm")), None)
            .unwrap();
        assert_eq!(e.provider, "vercel");
        assert_eq!(e.endpoint, GATEWAY_ENDPOINT);
        assert_eq!(
            (e.price_prompt_micro, e.price_completion_micro),
            (700_000, 2_800_000)
        );
        assert_eq!(e.price_cache_read_micro, 100_000);
        assert_eq!(e.profile.as_deref(), Some("open-strong"));
        assert_eq!(
            e.adapter.as_ref().unwrap().reasoning_field,
            "reasoning_content"
        );
        // The prefix must name the entry's own maker.
        assert!(catalog.gateway_entry("alibaba/fixture-glm").is_none());
        assert!(catalog.gateway_entry("fixture-glm").is_none());
    }

    #[test]
    fn the_real_open_model_entries_behave_the_same_through_the_gateway() {
        let catalog = ModelCatalog::new();
        for (id, window, thinking, profile) in [
            ("zai/glm-5", 200_000, "strip", "open-strong"),
            ("alibaba/qwen3.6-27b", 262_144, "off", "open-small"),
            ("deepseek/deepseek-v4-pro", 1_000_000, "keep", "open-strong"),
        ] {
            let e = catalog.resolve(Some(&pref("vercel", id)), None).unwrap();
            assert_eq!(e.provider, "vercel");
            assert_eq!((e.context_window, e.supports_tools), (window, true), "{id}");
            let a = e.adapter.as_ref().unwrap();
            assert_eq!((a.thinking.as_str(), a.tool_choice), (thinking, false));
            assert_eq!(e.profile.as_deref(), Some(profile), "{id}");
        }
        // The prefix must name the maker.
        assert!(catalog.gateway_entry("alibaba/glm-5").is_none());
    }

    #[test]
    fn token_pass_models_carry_behaviour_and_no_price() {
        let catalog = ModelCatalog::new();
        let off = r#"{"thinking":{"type":"disabled"}}"#;
        for (id, window, thinking, thinking_off) in [
            ("deepseek/deepseek-v4.1-flash-1214", 1_048_576, "keep", off),
            ("zai/glm-5.3-flash", 1_000_000, "strip", ""),
            ("zai/glm-5.3", 1_000_000, "strip", ""),
            ("moonshotai/kimi-k3.1-pro", 1_000_000, "keep", ""),
        ] {
            let e = catalog.resolve(Some(&pref("vercel", id)), None).unwrap();
            assert_eq!((e.provider.as_str(), e.model_name.as_str()), ("vercel", id));
            assert_eq!((e.context_window, e.supports_tools), (window, true), "{id}");
            assert_eq!(
                [
                    e.price_prompt_micro,
                    e.price_completion_micro,
                    e.price_cache_read_micro,
                    e.price_cache_write_micro,
                    e.price_cache_write_long_micro,
                ],
                [0; 5],
                "{id}"
            );
            assert_eq!(
                e.adapter,
                Some(AdapterSpec {
                    reasoning_field: "reasoning_content".into(),
                    thinking: thinking.into(),
                    thinking_off: thinking_off.into(),
                    tool_choice: false,
                    effort_field: String::new(),
                }),
                "{id}"
            );
            assert_eq!(e.profile.as_deref(), Some("open-strong"), "{id}");
            assert_eq!(catalog.pricing_record_id(id), None, "{id}");
            assert_eq!(catalog.estimate_list_micro(id, 10, 10), None, "{id}");
        }
        assert_eq!(catalog.default_model(), "claude-3-5-sonnet-latest");
    }

    #[test]
    fn provider_only_preference_is_unchanged() {
        // Two entries of one provider: every fresh list (a new map order) picks today's entry.
        for _ in 0..20 {
            let catalog = ModelCatalog::new();
            for (provider, want) in [("deepseek", "deepseek-v4-pro"), ("zai", "glm-5")] {
                let e = catalog.resolve(Some(&pref(provider, "")), None).unwrap();
                assert_eq!(e.model_name, want);
            }
        }
    }

    #[test]
    fn transports_are_not_makers() {
        let mut catalog = ModelCatalog::new();
        catalog.add_entry(fixture_entry("vercel", "fixture-v"));
        catalog.add_entry(fixture_entry("openrouter", "fixture-r"));
        assert!(catalog.gateway_entry("vercel/fixture-v").is_none());
        assert!(catalog.gateway_entry("openrouter/fixture-r").is_none());
        // The seeded gateway and router entries stay unpriced.
        assert!(catalog.gateway_entry("openai/gpt-4o").is_some()); // via the OpenAI direct entry
    }

    #[test]
    fn claude_and_openai_entries_carry_no_adapter_and_gateway_entries_stay_the_same() {
        let catalog = ModelCatalog::new();
        for name in ["claude-haiku-5-5", "claude-sonnet-5-5", "gpt-4o"] {
            let d = catalog.get(name).unwrap();
            assert!(d.adapter.is_none() && d.profile.is_none(), "{name}");
        }
        let g = catalog.gateway_entry("anthropic/claude-haiku-5.5").unwrap();
        assert!(g.adapter.is_none() && g.profile.is_none());
        assert_eq!(g.context_window, 200_000);
    }

    #[test]
    fn every_catalog_profile_names_a_harness_profile_and_a_known_thinking_mode() {
        let catalog = ModelCatalog::new();
        let mut all: Vec<_> = catalog.entries.values().cloned().collect();
        all.push(fixture_entry("zai", "fixture-glm"));
        for e in all {
            if let Some(p) = &e.profile {
                assert!(vam_spec::harness::profile(p).is_some(), "{}", e.model_name);
            }
            if let Some(a) = &e.adapter {
                assert!(["strip", "keep", "off"].contains(&a.thinking.as_str()));
                assert!(!a.reasoning_field.is_empty());
            }
        }
    }

    fn pref(provider: &str, model: &str) -> ModelPreference {
        ModelPreference {
            provider: provider.to_string(),
            model_name: model.to_string(),
            temperature: 0.0,
            top_p: 1.0,
            max_completion_tokens: 0,
        }
    }
}
