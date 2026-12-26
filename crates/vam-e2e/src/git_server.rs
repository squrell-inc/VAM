//! A Git host on loopback for private marketplaces (PM1): it serves the bare repositories under
//! one folder with Git's own `http-backend` and can ask for an access key, as github.com does.
//!
//! `vam-orchestrator`'s unit tests use it too, over TLS: [`GitServer::serve`] takes any stream.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use base64::Engine;

/// A request's head and body are never larger than this here.
const MAX_BODY: usize = 8 * 1024 * 1024;

/// One request as it came in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    pub path: String,
    /// The `Authorization` header, as sent.
    pub authorization: Option<String>,
}

#[derive(Default)]
struct State {
    /// By the first folder of the path: the key that repository takes. None: it asks for no key.
    keys: BTreeMap<String, String>,
    /// By the first folder of the path: answer this status to everything.
    faults: BTreeMap<String, u16>,
    /// Answer every request with a redirect to this address plus the path.
    redirect: Option<String>,
    seen: Vec<Seen>,
}

#[derive(Clone)]
pub struct GitServer {
    /// `http://127.0.0.1:<port>`.
    pub base: String,
    root: PathBuf,
    state: Arc<Mutex<State>>,
}

impl std::fmt::Debug for GitServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitServer")
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

/// What Git sends for `key`: the form GitHub reads an access key in.
pub fn header_form(key: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{key}"))
}

impl GitServer {
    /// Serves the repositories under `root` on a free port until the process ends.
    pub fn start(root: PathBuf) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let server = Self {
            base: format!("http://127.0.0.1:{}", listener.local_addr()?.port()),
            root,
            state: Arc::default(),
        };
        let serving = server.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let serving = serving.clone();
                std::thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(20)));
                    let _: std::io::Result<()> = serving.serve::<TcpStream>(stream);
                });
            }
        });
        Ok(server)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// From now on `repo` (the first folder of its path) takes only `key`; `None`: no key at all.
    pub fn take(&self, repo: &str, key: Option<&str>) {
        let mut s = self.state();
        match key {
            Some(k) => s.keys.insert(repo.to_string(), k.to_string()),
            None => s.keys.remove(repo),
        };
    }

    /// Answers `status` to every request for `repo`, or stops doing so.
    pub fn fail(&self, repo: &str, status: Option<u16>) {
        let mut s = self.state();
        match status {
            Some(n) => s.faults.insert(repo.to_string(), n),
            None => s.faults.remove(repo),
        };
    }

    /// Sends every request on to `base` plus its path.
    pub fn redirect_to(&self, base: Option<&str>) {
        self.state().redirect = base.map(str::to_string);
    }

    /// The requests so far; they are forgotten.
    pub fn take_seen(&self) -> Vec<Seen> {
        std::mem::take(&mut self.state().seen)
    }

    /// Answers one request on `stream` and ends the connection.
    pub fn serve<S: Read + Write>(&self, stream: S) -> std::io::Result<()> {
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let mut parts = line.split_whitespace();
        let (method, target) = match (parts.next(), parts.next()) {
            (Some(m), Some(t)) => (m.to_string(), t.to_string()),
            _ => return Ok(()),
        };
        let mut headers: BTreeMap<String, String> = BTreeMap::new();
        loop {
            let mut h = String::new();
            if reader.read_line(&mut h)? == 0 || h.trim().is_empty() {
                break;
            }
            if let Some((k, v)) = h.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
        let length: usize = headers
            .get("content-length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let mut body = vec![0u8; length.min(MAX_BODY)];
        reader.read_exact(&mut body)?;
        let (path, query) = target.split_once('?').unwrap_or((&target, ""));
        let repo = path.trim_start_matches('/').split('/').next().unwrap_or("");
        let authorization = headers.get("authorization").cloned();
        let (key, fault, redirect) = {
            let mut s = self.state();
            s.seen.push(Seen {
                path: path.to_string(),
                authorization: authorization.clone(),
            });
            (
                s.keys.get(repo).cloned(),
                s.faults.get(repo).copied(),
                s.redirect.clone(),
            )
        };
        let out = reader.get_mut();
        if let Some(to) = redirect {
            return answer(out, "302 Found", &[("Location", format!("{to}{target}"))]);
        }
        if let Some(status) = fault {
            return answer(out, &format!("{status} No"), &[]);
        }
        let allowed = key.is_none_or(|k| {
            authorization.as_deref() == Some(&format!("Basic {}", header_form(&k)))
        });
        if !allowed {
            let ask = ("WWW-Authenticate", "Basic realm=\"GitHub\"".to_string());
            return answer(out, "401 Unauthorized", &[ask]);
        }
        let done = self.backend(&method, path, query, &headers, &body)?;
        out.write_all(&done)?;
        out.flush()
    }

    /// Runs `git http-backend` (a CGI program) and turns its output into an HTTP answer.
    fn backend(
        &self,
        method: &str,
        path: &str,
        query: &str,
        headers: &BTreeMap<String, String>,
        body: &[u8],
    ) -> std::io::Result<Vec<u8>> {
        let header = |k: &str| headers.get(k).cloned().unwrap_or_default();
        let mut child = Command::new("git")
            .arg("http-backend")
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", &self.root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_PROJECT_ROOT", &self.root)
            .env("GIT_HTTP_EXPORT_ALL", "1")
            .env("REQUEST_METHOD", method)
            .env("PATH_INFO", path)
            .env("QUERY_STRING", query)
            .env("CONTENT_TYPE", header("content-type"))
            .env("CONTENT_LENGTH", body.len().to_string())
            .env("HTTP_CONTENT_ENCODING", header("content-encoding"))
            .env("GIT_PROTOCOL", header("git-protocol"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(body);
        }
        let out = child.wait_with_output()?.stdout;
        let end = out.windows(4).position(|w| w == b"\r\n\r\n");
        let (head, rest) = match end {
            Some(i) => (&out[..i], &out[i + 4..]),
            None => (&out[..0], &out[..]),
        };
        let mut status = "200 OK".to_string();
        let mut lines = String::new();
        for l in String::from_utf8_lossy(head).lines() {
            match l.strip_prefix("Status: ") {
                Some(s) => status = s.to_string(),
                None => lines.push_str(&format!("{l}\r\n")),
            }
        }
        let mut answer = format!(
            "HTTP/1.1 {status}\r\n{lines}Content-Length: {}\r\nConnection: close\r\n\r\n",
            rest.len()
        )
        .into_bytes();
        answer.extend_from_slice(rest);
        Ok(answer)
    }
}

fn answer(out: &mut impl Write, status: &str, headers: &[(&str, String)]) -> std::io::Result<()> {
    write!(out, "HTTP/1.1 {status}\r\n")?;
    for (k, v) in headers {
        write!(out, "{k}: {v}\r\n")?;
    }
    write!(out, "Content-Length: 0\r\nConnection: close\r\n\r\n")?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ls_remote(url: &str, header: Option<&str>) -> (bool, String) {
        let mut cmd = Command::new("git");
        cmd.env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env_remove("HTTP_PROXY")
            .env_remove("http_proxy")
            .args(["-c", "credential.helper=", "-c", "core.askPass="]);
        if let Some(h) = header {
            cmd.arg("-c")
                .arg(format!("http.extraHeader=Authorization: Basic {h}"));
        }
        let out = cmd.args(["ls-remote", url]).output().unwrap();
        let text = [out.stdout, out.stderr].concat();
        (
            out.status.success(),
            String::from_utf8_lossy(&text).to_string(),
        )
    }

    #[test]
    fn a_repo_with_a_key_is_read_only_with_that_key() {
        let root = std::env::temp_dir().join(format!("vam-e2e-git-server-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let fx = root.join("fx");
        std::fs::create_dir_all(&fx).unwrap();
        std::fs::write(fx.join("a.txt"), "a").unwrap();
        crate::engine::marketplace::build_repo(&root, "p", &fx, "main", &["v1".into()]).unwrap();
        let server = GitServer::start(root.clone()).unwrap();
        let url = format!("{}/p/bare.git", server.base);

        let (ok, text) = ls_remote(&url, None);
        assert!(ok && text.contains("refs/tags/v1"), "no key asked: {text}");
        server.take("p", Some("k1"));
        assert!(!ls_remote(&url, None).0);
        assert!(!ls_remote(&url, Some(&header_form("k2"))).0);
        let (ok, text) = ls_remote(&url, Some(&header_form("k1")));
        assert!(ok && text.contains("refs/tags/v1"), "{text}");
        assert!(server
            .take_seen()
            .iter()
            .any(|s| s.authorization == Some(format!("Basic {}", header_form("k1")))));

        server.fail("p", Some(429));
        let (ok, text) = ls_remote(&url, Some(&header_form("k1")));
        assert!(!ok && text.contains("429"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
