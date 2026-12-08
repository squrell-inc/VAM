//! Transport helpers: serve any `HostedBroker` over UDS or TCP.

use std::net::SocketAddr;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::path::Path;

use tokio::net::TcpListener;
#[cfg(unix)]
use tokio::net::UnixListener;
use tokio_stream::wrappers::TcpListenerStream;
#[cfg(unix)]
use tokio_stream::wrappers::UnixListenerStream;
use tonic::transport::Server;
use vam_spec::v1::hosted_broker_server::{HostedBroker, HostedBrokerServer};

/// What a started broker holds: the rules, the embedding config (if any), the state lock (held
/// while this lives) and the bound socket.
#[cfg(unix)]
pub struct Started {
    pub rules: crate::rules::Rules,
    pub embedding: Option<crate::embed::EmbeddingConfig>,
    pub lock: crate::state::StateLock,
    pub listener: UnixListener,
}

/// [`start_with`] with no embedding flags.
#[cfg(unix)]
pub fn start(
    socket: &Path,
    state_dir: &Path,
    rules_path: Option<&Path>,
) -> Result<Started, crate::error::MemoryError> {
    start_with(
        socket,
        state_dir,
        rules_path,
        &crate::cli::EmbeddingArgs::default(),
    )
}

/// Startup order: the embedding flags first (MEB-R3), so a half-set or wrong flag stops the broker
/// before anything else; then the rules (MB-R19), so a bad file stops it before it takes the lock,
/// creates anything or listens; then the state lock; then the socket.
#[cfg(unix)]
pub fn start_with(
    socket: &Path,
    state_dir: &Path,
    rules_path: Option<&Path>,
    embedding: &crate::cli::EmbeddingArgs,
) -> Result<Started, crate::error::MemoryError> {
    let embedding = embedding.config().map_err(|e| {
        // The message names the flag and never holds a value that could be a key.
        tracing::error!(error = %e, "embedding flags rejected");
        crate::error::MemoryError::Embedding(e.to_string())
    })?;
    let rules = crate::rules::Rules::load(rules_path)?;
    let lock = crate::state::StateLock::open(state_dir)?;
    let listener =
        bind_unix_listener(socket).map_err(|e| crate::error::MemoryError::io(socket, e))?;
    Ok(Started {
        rules,
        embedding,
        lock,
        listener,
    })
}

/// Bind a UDS listener, removing a stale socket file and setting mode 0600.
#[cfg(unix)]
pub fn bind_unix_listener(path: &Path) -> std::io::Result<UnixListener> {
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// Serve over a Unix domain socket until the listener closes.
#[cfg(unix)]
pub async fn serve_unix<B: HostedBroker>(
    listener: UnixListener,
    broker: B,
) -> Result<(), tonic::transport::Error> {
    Server::builder()
        .add_service(HostedBrokerServer::new(broker))
        .serve_with_incoming(UnixListenerStream::new(listener))
        .await
}

/// Serve over TCP (tests and debugging).
pub async fn serve_tcp<B: HostedBroker>(
    addr: SocketAddr,
    broker: B,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let listener = TcpListener::bind(addr).await?;
    serve_tcp_listener(listener, broker).await?;
    Ok(())
}

/// Serve on an already bound TCP listener.
pub async fn serve_tcp_listener<B: HostedBroker>(
    listener: TcpListener,
    broker: B,
) -> Result<(), tonic::transport::Error> {
    Server::builder()
        .add_service(HostedBrokerServer::new(broker))
        .serve_with_incoming(TcpListenerStream::new(listener))
        .await
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_bad_rules_file_stops_the_broker_before_it_listens() {
        let t = tempfile::tempdir().unwrap();
        let socket = t.path().join("run/memory.sock");
        let state = t.path().join("state");
        let rules = t.path().join("rules.yaml");
        std::fs::write(&rules, "version: 7\n").unwrap();
        let err = start(&socket, &state, Some(&rules)).err().unwrap();
        let msg = err.to_string();
        assert!(msg.starts_with(&format!("{}:", rules.display())), "{msg}");
        // Nothing listened, nothing was created.
        assert!(!socket.exists());
        assert!(!state.exists());
        // A good file starts and listens.
        std::fs::write(&rules, include_str!("../tests/good-rules.yaml")).unwrap();
        let started = start(&socket, &state, Some(&rules)).unwrap();
        assert!(socket.exists());
        assert_eq!(started.rules.retention_days_unused, 30);
        // And with no file at all the defaults apply.
        drop(started);
        let started = start(&socket, &state, None).unwrap();
        assert_eq!(started.rules.retention_days_unused, 90);
    }

    #[tokio::test]
    async fn bad_embedding_flags_stop_the_broker_before_it_listens() {
        use crate::cli::EmbeddingArgs;
        let full = || EmbeddingArgs {
            embedding_model_id: Some("m1".into()),
            embedding_model: Some("text-embedding-3-small".into()),
            embedding_provider: Some("openai".into()),
            embedding_dims: Some(1536),
        };
        let cases: Vec<(EmbeddingArgs, &str)> = vec![
            (
                EmbeddingArgs {
                    embedding_dims: None,
                    ..full()
                },
                "--embedding-dims",
            ),
            (
                EmbeddingArgs {
                    embedding_model_id: None,
                    ..full()
                },
                "--embedding-model-id",
            ),
            (
                EmbeddingArgs {
                    embedding_provider: Some("anthropic".into()),
                    ..full()
                },
                "--embedding-provider",
            ),
            (
                EmbeddingArgs {
                    embedding_dims: Some(0),
                    ..full()
                },
                "--embedding-dims",
            ),
            (
                EmbeddingArgs {
                    embedding_dims: Some(4097),
                    ..full()
                },
                "--embedding-dims",
            ),
        ];
        for (flags, wrong) in cases {
            let t = tempfile::tempdir().unwrap();
            let socket = t.path().join("run/memory.sock");
            let state = t.path().join("state");
            let err = start_with(&socket, &state, None, &flags).err().unwrap();
            assert!(err.to_string().contains(wrong), "{err} for {wrong}");
            // Nothing listened, no lock, nothing created.
            assert!(!socket.exists() && !state.exists());
        }
        // The full set starts and carries the config; no flag carries none.
        let t = tempfile::tempdir().unwrap();
        let socket = t.path().join("run/memory.sock");
        let state = t.path().join("state");
        let started = start_with(&socket, &state, None, &full()).unwrap();
        assert_eq!(started.embedding.as_ref().unwrap().dims, 1536);
        drop(started);
        let started = start(&socket, &state, None).unwrap();
        assert!(started.embedding.is_none());
    }
}
