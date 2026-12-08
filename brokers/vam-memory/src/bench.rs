//! `vam-memory-broker bench-embed` (bench builds only, MEB-R19): embed every pending text of a
//! bench tenant in batches, so a benchmark can run `recall` over vectors without a broker process.
//!
//! Operator tooling for a test node, never part of a release: without cargo feature `bench` this
//! module holds no function and `cli::Command` has no `BenchEmbed`. Order of
//! [`bench_embed_with`], so that every refusal comes before the first write:
//!
//! 1. the tenant id and the key (an empty key is refused: the run would only fail);
//! 2. the state lock (a running broker holds it);
//! 3. the tenant database exists and every live row has source `import` (M7's importer wrote
//!    it, MBM-R2): a tenant with a person's own memory is refused;
//! 4. batches of pending texts, one request each, scope key by scope key.
//!
//! No usage is recorded (there is no run) and no text is ever printed: the output is counts.

#[cfg(feature = "bench")]
pub use imp::*;

#[cfg(feature = "bench")]
mod imp {
    use std::fmt;
    use std::path::Path;
    use std::sync::Arc;

    use rusqlite::{Connection, OpenFlags};

    use crate::clock::SystemClock;
    use crate::embed::{
        embedder_for, store_vectors, Embedder, Embedding, EmbeddingConfig, Reason, PENDING_BATCH,
    };
    use crate::error::MemoryError;
    use crate::state::StateLock;
    use crate::store::{tenant_db_path, valid_tenant, Store, SOURCE_IMPORT};

    /// The default batch: the same size a call's request carries (MEB-R9).
    pub const DEFAULT_BATCH: usize = PENDING_BATCH;
    /// The most texts one request may carry in a bench run.
    pub const MAX_BATCH: usize = 512;

    /// Why `bench-embed` refused or stopped. Messages hold no text of the tenant.
    #[derive(Debug, thiserror::Error)]
    pub enum BenchError {
        #[error("the embedding key is empty")]
        NoKey,
        #[error("the batch size must be 1 to {MAX_BATCH}")]
        BadBatch,
        #[error("tenant `{tenant}` has no database; import the turns first")]
        NoTenant { tenant: String },
        #[error(
            "tenant `{tenant}` holds memory that is not a bench import; bench-embed refuses it"
        )]
        NotABenchTenant { tenant: String },
        #[error("an embedding request failed ({}) after {done} requests", .reason.word())]
        Request { reason: Reason, done: usize },
        #[error(transparent)]
        Memory(#[from] MemoryError),
    }

    /// What a run did.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct EmbedCounts {
        pub requests: usize,
        pub texts: usize,
        pub input_tokens: u64,
    }

    impl fmt::Display for EmbedCounts {
        /// The only output: counts, never text.
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(
                f,
                "embedded {} texts in {} requests, {} input tokens",
                self.texts, self.requests, self.input_tokens
            )
        }
    }

    /// Every live row of the tenant has source `import`; false when any other row is live.
    fn only_imports(state_dir: &Path, tenant: &str) -> Result<bool, BenchError> {
        let path = tenant_db_path(state_dir, tenant);
        if !path.exists() {
            return Err(BenchError::NoTenant {
                tenant: tenant.to_string(),
            });
        }
        let conn = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(MemoryError::from)?;
        let other: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM facts WHERE retired_at IS NULL AND source <> ?1)",
                [SOURCE_IMPORT],
                |r| r.get(0),
            )
            .map_err(MemoryError::from)?;
        Ok(!other)
    }

    /// Embed every pending text of `tenant` with the embedder for `config` (MEB-R19). `batch` is
    /// the most texts per request.
    pub fn bench_embed(
        state_dir: &Path,
        tenant: &str,
        config: &EmbeddingConfig,
        key: &str,
        batch: usize,
    ) -> Result<EmbedCounts, BenchError> {
        let embedder = embedder_for(config).map_err(MemoryError::Embedding)?;
        bench_embed_with(state_dir, tenant, config, embedder.as_ref(), key, batch)
    }

    /// [`bench_embed`] with the embedder given (a test passes a fake).
    pub fn bench_embed_with(
        state_dir: &Path,
        tenant: &str,
        config: &EmbeddingConfig,
        embedder: &dyn Embedder,
        key: &str,
        batch: usize,
    ) -> Result<EmbedCounts, BenchError> {
        if !valid_tenant(tenant) {
            return Err(MemoryError::BadTenant.into());
        }
        if key.is_empty() {
            return Err(BenchError::NoKey);
        }
        if !(1..=MAX_BATCH).contains(&batch) {
            return Err(BenchError::BadBatch);
        }
        // Held to the end: a running broker on this directory makes this fail with `Locked`.
        let lock = StateLock::open(state_dir)?;
        if !only_imports(lock.dir(), tenant)? {
            return Err(BenchError::NotABenchTenant {
                tenant: tenant.to_string(),
            });
        }
        let store = Store::open(lock.dir(), Arc::new(SystemClock), 90)?;
        let scope_keys: Vec<String> = store.with_conn(tenant, |c| {
            let mut st = c.prepare(
                "SELECT DISTINCT scope_key FROM facts WHERE retired_at IS NULL ORDER BY scope_key",
            )?;
            let rows = st.query_map([], |r| r.get(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        let embedding = Embedding::new(config, embedder, Some(key));
        let mut counts = EmbedCounts {
            requests: 0,
            texts: 0,
            input_tokens: 0,
        };
        for scope_key in &scope_keys {
            loop {
                let pending =
                    store.pending(tenant, scope_key, &config.record_id, config.dims, batch)?;
                if pending.is_empty() {
                    break;
                }
                let (ids, texts): (Vec<String>, Vec<String>) =
                    pending.into_iter().map(|p| (p.fact_id, p.text)).unzip();
                let sent = embedding.usage().len();
                let vectors = embedding
                    .embed(&texts)
                    .map_err(|reason| BenchError::Request {
                        reason,
                        done: counts.requests,
                    })?;
                counts.requests += embedding.usage().len() - sent;
                counts.texts += texts.len();
                store_vectors(&store, tenant, scope_key, config, &ids, &texts, vectors);
            }
        }
        counts.input_tokens = embedding.usage().iter().sum();
        Ok(counts)
    }
}

#[cfg(test)]
mod tests {
    #[cfg(not(feature = "bench"))]
    #[test]
    fn absent_from_normal_builds() {
        use clap::CommandFactory;
        let cmd = crate::cli::Args::command();
        assert!(cmd.find_subcommand("bench-embed").is_none());
        use clap::Parser;
        let err = crate::cli::Args::try_parse_from(["vam-memory-broker", "bench-embed"]);
        assert!(err.is_err());
    }

    #[cfg(feature = "bench")]
    mod with_bench {
        use std::path::{Path, PathBuf};

        use serde_json::json;

        use super::super::*;
        use crate::embed::testing::{Fake, Mode};
        use crate::embed::EmbeddingConfig;
        use crate::error::MemoryError;
        use crate::rules::Rules;

        fn config() -> EmbeddingConfig {
            EmbeddingConfig::from_flags(
                Some("mock-embed"),
                Some("mock-embed"),
                Some("mock"),
                Some(64),
            )
            .unwrap()
            .unwrap()
        }

        fn turns(dir: &Path, n: usize) -> PathBuf {
            let lines: Vec<String> = (0..n)
                .map(|i| {
                    json!({
                        "user": if i % 2 == 0 { "u1" } else { "u2" },
                        "agent": "urn:vam:bench:memory",
                        "text": format!("turn number {i} about a red car"),
                        "said_at": "2024-01-02T08:00:00Z",
                    })
                    .to_string()
                })
                .collect();
            let p = dir.join("turns.jsonl");
            std::fs::write(&p, lines.join("\n") + "\n").unwrap();
            p
        }

        fn imported(n: usize) -> (tempfile::TempDir, tempfile::TempDir) {
            let work = tempfile::tempdir().unwrap();
            let state = tempfile::tempdir().unwrap();
            let file = turns(work.path(), n);
            crate::import::import_turns(
                state.path(),
                "bench",
                &file,
                &Rules::default(),
                chrono::Utc::now(),
            )
            .unwrap();
            (work, state)
        }

        #[test]
        fn bench_embed_fills_a_bench_tenant() {
            let (_work, state) = imported(5);
            let fake = Fake::new(64);
            let counts = bench_embed_with(state.path(), "bench", &config(), &fake, "k", 2).unwrap();
            // u1 has 3 texts, u2 has 2: batches of 2 are 2 + 1 and 2.
            assert_eq!(counts.texts, 5);
            assert_eq!(counts.requests, 3);
            assert!(counts.input_tokens > 0);
            assert_eq!(fake.request_count(), 3);
            // Nothing is pending afterwards, so a second run sends nothing.
            let again = bench_embed_with(state.path(), "bench", &config(), &fake, "k", 2).unwrap();
            assert_eq!(again.requests, 0);
            assert!(counts.to_string().contains("5 texts"));
        }

        #[test]
        fn refuses_a_non_bench_tenant() {
            let state = tempfile::tempdir().unwrap();
            {
                let store = crate::store::Store::open(
                    state.path(),
                    std::sync::Arc::new(crate::clock::SystemClock),
                    90,
                )
                .unwrap();
                store
                    .save_fact(
                        "bench",
                        &crate::store::NewFact {
                            scope: crate::store::Scope::Personal {
                                user_id: "u1".into(),
                                agent_urn: "urn:vam:bench:memory".into(),
                            },
                            text: "I like tea".into(),
                            category: "preference".into(),
                            lobe: "semantic".into(),
                            run_id: None,
                            thread_id: None,
                            pin: false,
                        },
                    )
                    .unwrap();
            }
            let fake = Fake::new(64);
            let err =
                bench_embed_with(state.path(), "bench", &config(), &fake, "k", 8).unwrap_err();
            assert!(matches!(err, BenchError::NotABenchTenant { .. }), "{err}");
            assert_eq!(fake.request_count(), 0);
            // A missing tenant, an empty key and a held lock are refused too.
            let (_w, st) = imported(1);
            assert!(matches!(
                bench_embed_with(st.path(), "other", &config(), &fake, "k", 8),
                Err(BenchError::NoTenant { .. })
            ));
            assert!(matches!(
                bench_embed_with(st.path(), "bench", &config(), &fake, "", 8),
                Err(BenchError::NoKey)
            ));
            let _held = crate::state::StateLock::open(st.path()).unwrap();
            assert!(matches!(
                bench_embed_with(st.path(), "bench", &config(), &fake, "k", 8),
                Err(BenchError::Memory(MemoryError::Locked { .. }))
            ));
        }

        #[test]
        fn a_failed_request_stops_the_run() {
            let (_w, state) = imported(3);
            let fake = Fake::new(64);
            fake.set(Mode::Fail);
            let err =
                bench_embed_with(state.path(), "bench", &config(), &fake, "k", 8).unwrap_err();
            assert!(matches!(err, BenchError::Request { .. }), "{err}");
        }
    }
}
