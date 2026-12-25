//! A node with copies and a pretend storage, for tests.
use url::Url;
pub(crate) fn stand_in(endpoint: &str) -> Option<Url> {
    let rest = endpoint.strip_prefix("https://127.0.0.1:")?;
    Url::parse(&format!("http://127.0.0.1:{rest}")).ok()
}
