//! Helpers shared by the unit tests.

use crate::gate::Caller;
use crate::remember::RememberCall;

/// A caller in tenant `acme`.
pub(crate) fn person(user: &str, agent: &str, space: &str) -> Caller {
    Caller {
        tenant: "acme".into(),
        user: user.into(),
        agent: agent.into(),
        space: space.into(),
        thread: "th1".into(),
        ..Caller::default()
    }
}

pub(crate) fn call<'a>(
    caller: &'a Caller,
    args: &'a serde_json::Value,
    run_id: &'a str,
    key: &'a str,
) -> RememberCall<'a> {
    RememberCall {
        caller,
        args,
        run_id,
        idempotency_key: key,
    }
}

/// Run `f` and return its result with everything it logged (all levels).
pub(crate) fn capture_logs<T>(f: impl FnOnce() -> T) -> (T, String) {
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Buf(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for Buf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Buf {
        type Writer = Buf;
        fn make_writer(&'a self) -> Buf {
            self.clone()
        }
    }
    // With one dispatcher only, a thread without it can mark a new log line as never wanted, and
    // the capture misses it. A second one that stays alive prevents that.
    static SECOND: std::sync::OnceLock<tracing::Dispatch> = std::sync::OnceLock::new();
    SECOND.get_or_init(|| tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default()));
    let buf = Buf::default();
    let sub = tracing_subscriber::fmt()
        .with_writer(buf.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .finish();
    let out = tracing::subscriber::with_default(sub, f);
    let log = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
    (out, log)
}
