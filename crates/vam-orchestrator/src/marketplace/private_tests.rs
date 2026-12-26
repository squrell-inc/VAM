use super::*;
use crate::marketplace::fetch::{host_refused, Fetcher, Limits, Remote, Source, TestNet};
use crate::marketplace::guard::{GuardPolicy, GuardProxy};
use crate::marketplace::store::MarketplaceRow;
use crate::marketplace::testutil::{git_bin, TestRepo};
use crate::marketplace::*;
use crate::secrets::SecretsVault;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use vam_e2e::git_server::{header_form, GitServer};

const DOMAIN: &str = "access.community.example";
const URL: &str = "https://github.com/acme-example/vam-agents";
const TAGS: [&str; 3] = [
    "open-notes-v1.0.0",
    "quiet-notes-v1.0.0",
    "kept-notes-v1.0.0",
];
/// The folder of the repository on the stand-in server.
const REPO: &str = "bare.git";
const REFUSED: &str =
    "GitHub refused the access key. It may be wrong, expired, or not allowed to read this repo.";

/// A key of the right kind; made up here, it opens nothing.
fn key(n: u32) -> String {
    format!("github_pat_{n:04}{}", "Ab_9".repeat(20))
}

fn vault(store: &Arc<SqliteWorkflowStore>, master: u8) -> SecretsVault {
    SecretsVault::new(store.clone(), [master; 32])
}

/// A node with the setting on, and a private repo that takes `key(1)`.
struct Lab {
    store: Arc<SqliteWorkflowStore>,
    cfg: MarketplaceConfig,
    repo: TestRepo,
    server: GitServer,
    state: tempfile::TempDir,
}

fn lab() -> Lab {
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let state = tempfile::tempdir().unwrap();
    let git = Some(git_bin().expect("git is installed"));
    let mut fetcher = Fetcher::new(git, state.path().join("marketplaces"), Limits::default());
    fetcher.private = PrivateRepos::new(true, vault(&store, 0).value_lock());
    let cfg = MarketplaceConfig {
        fetcher,
        refresh_every: Some(Duration::from_secs(3600)),
        node_version: "0.1.0".into(),
        squrell_index_ref: None,
    };
    let repo = TestRepo::new("marketplace-access", &TAGS);
    let server = GitServer::start(repo.dir.path().to_path_buf()).unwrap();
    server.take(REPO, Some(&key(1)));
    let lab = Lab {
        store,
        cfg,
        repo,
        server,
        state,
    };
    lab.map(URL);
    lab
}

impl Lab {
    /// `url` is served by the stand-in server.
    fn map(&self, url: &str) {
        let at = format!("{}/{REPO}", self.server.base);
        fetch::TEST_SEAM.with(|m| m.borrow_mut().insert(url.into(), at));
    }

    fn add(&self, key: Option<&str>) -> Result<MarketplaceRow, OrchestratorError> {
        add_blocking(&self.store, &self.cfg, URL, DOMAIN, "olga", key)
    }

    fn put(
        &self,
        id: &str,
        enabled: Option<bool>,
        key: Option<&str>,
    ) -> Result<MarketplaceRow, OrchestratorError> {
        put_blocking(&self.store, &self.cfg, id, enabled, key, "olga")
    }

    fn refresh(&self, id: &str) -> MarketplaceRow {
        refresh_blocking(&self.store, &self.cfg, id).unwrap().row
    }

    fn row(&self, id: &str) -> MarketplaceRow {
        self.store.marketplace(id).unwrap().unwrap()
    }

    /// The saved key, opened as a read does it.
    fn saved(&self, id: &str) -> Option<String> {
        let k = self.store.marketplace_key(id).unwrap()?;
        let lock = vault(&self.store, 0).value_lock();
        Some(lock.open(&k.nonce, &k.ciphertext).unwrap())
    }
}

fn text(e: OrchestratorError) -> String {
    match e {
        OrchestratorError::InvalidContract(m) => format!("400 {m}"),
        OrchestratorError::Conflict(m) => format!("409 {m}"),
        other => format!("{other:?}"),
    }
}

#[test]
fn the_setting_is_on_or_off_and_nothing_else() {
    assert_eq!(allowed_from(Some("on")), Ok(true));
    for off in [None, Some("off"), Some(""), Some("  ")] {
        assert_eq!(allowed_from(off), Ok(false), "{off:?}");
    }
    for bad in ["true", "1", "ON", "yes", "on,off"] {
        let why = allowed_from(Some(bad)).unwrap_err();
        assert_eq!(why, "VAMD_PRIVATE_MARKETPLACES must be `on` or `off`");
    }
    assert!(!PrivateRepos::default().allowed, "off unless it is set");
}

#[test]
fn the_timer_skips_a_paused_marketplace() {
    let mut lab = lab();
    let id = lab.add(Some(&key(1))).unwrap().id;
    let every = lab.cfg.refresh_every.unwrap();
    let later = lab.row(&id).last_checked_at.unwrap() + 2 * 3600;
    let due = |lab: &Lab| -> Vec<String> {
        let rows = lab.store.marketplaces().unwrap();
        let due = rows
            .iter()
            .filter(|r| is_read_now(&lab.cfg, r, later, every));
        due.map(|r| r.id.clone()).collect()
    };
    assert_eq!(due(&lab), ["squrell".to_string(), id.clone()]);
    lab.cfg.fetcher.private.allowed = false;
    assert_eq!(due(&lab), ["squrell".to_string()]);
    // A read that gets there all the same is refused before Git, and records nothing.
    lab.server.take_seen();
    let before = lab.row(&id);
    let e = refresh_blocking(&lab.store, &lab.cfg, &id).err().unwrap();
    assert_eq!(text(e), format!("409 {OFF}"));
    assert_eq!(lab.row(&id), before);
    assert!(lab.server.take_seen().is_empty());
    // On again: the saved key reads it.
    lab.cfg.fetcher.private.allowed = true;
    assert_eq!(lab.refresh(&id).last_error, None);
    // A paused one can still be removed, with its key.
    lab.cfg.fetcher.private.allowed = false;
    delete_blocking(&lab.store, &lab.cfg, &id, "olga").unwrap();
    assert_eq!(lab.saved(&id), None);
}

#[test]
fn a_marketplace_and_its_key_are_saved_together() {
    let lab = lab();
    let one_row = || lab.store.marketplaces().unwrap().len() == 1;
    let caches = || {
        let inside = std::fs::read_dir(lab.state.path().join("marketplaces")).unwrap();
        let names = inside.flatten().map(|e| e.file_name());
        names
            .filter(|n| n.to_string_lossy().starts_with("m-"))
            .count()
    };
    // The key can't be saved: the marketplace isn't either.
    let refuse = "CREATE TRIGGER no_key BEFORE INSERT ON node_marketplace_keys
                  BEGIN SELECT RAISE(ABORT, 'no'); END";
    let sql = |q: &str| {
        lab.store
            .connection
            .lock()
            .unwrap()
            .execute_batch(q)
            .unwrap()
    };
    sql(refuse);
    assert!(lab.add(Some(&key(1))).is_err());
    assert!(one_row());
    assert_eq!(caches(), 0);
    sql("DROP TRIGGER no_key");
    // A check that fails after the read: nothing is saved.
    let e = add_blocking(
        &lab.store,
        &lab.cfg,
        URL,
        "x.example.com",
        "u",
        Some(&key(1)),
    );
    assert!(text(e.unwrap_err()).contains("the index declares publisherDomain"));
    assert!(one_row());
    assert_eq!(caches(), 0);

    let row = lab.add(Some(&format!("  {}\r\n", key(1)))).unwrap();
    assert!(row.is_private());
    assert_eq!(row.access_key_added_at, row.last_checked_at);
    assert_eq!(lab.saved(&row.id), Some(key(1)), "outer spaces are gone");
    let view = marketplace_view(&row);
    assert_eq!(view["private"], true);
    assert_eq!(view["accessKeyAddedAt"], json!(row.access_key_added_at));
    let squrell = marketplace_view(&lab.row("squrell"));
    assert_eq!(squrell["private"], false);
    assert!(squrell.get("accessKeyAddedAt").is_none());
}

#[test]
fn key_rules() {
    let mut lab = lab();
    let id = lab.add(Some(&key(1))).unwrap().id;
    lab.server.take_seen();
    let kind = format!("400 accessKey: {WRONG_KIND}");
    let host = format!("400 accessKey: {WRONG_HOST}");
    let long = format!("github_pat_{}", "a".repeat(245));
    let other = "https://github.com/acme-example/other";
    let add = |url: &str, key: &str| {
        let done = add_blocking(&lab.store, &lab.cfg, url, "x.example.com", "u", Some(key));
        text(done.unwrap_err())
    };
    for bad in [
        " ",
        "\n",
        "ghp_0123456789abcdefghij",
        "github_pat_",
        "github_pat_abc-def",
        "github_pat_abc def",
        "github_pat_é",
        "GITHUB_PAT_abc",
        &long,
    ] {
        assert_eq!(add(other, bad), kind, "{bad:?}");
        assert_eq!(text(lab.put(&id, None, Some(bad)).unwrap_err()), kind);
    }
    assert!(AccessKey::parse(&long[..long.len() - 1]).is_ok());
    assert!(AccessKey::parse("github_pat_a").is_ok());
    // An empty key on an add comes before everything else.
    assert_eq!(add("not a url", ""), "400 accessKey: must not be empty");
    // The host is exactly github.com, and it comes before the kind.
    for url in [
        "https://www.github.com/a/b",
        "https://github.com.example.com/a/b",
        "https://gist.github.com/a/b",
        "https://gitlab.com/a/b",
    ] {
        assert_eq!(add(url, &key(1)), host, "{url}");
        assert_eq!(add(url, "ghp_x"), host, "{url}");
    }
    // Today's address rules come before both.
    assert!(add("http://github.com/a/b", "ghp_x").starts_with("400 marketplace URL"));
    // The Squrell marketplace takes no key, not even an empty one.
    for k in [key(1).as_str(), "", "ghp_x"] {
        let e = lab.put("squrell", None, Some(k)).unwrap_err();
        assert_eq!(text(e), format!("409 {NOT_FOR_SQURELL}"));
    }
    // One that was added for another host.
    let c = lab.store.connection.lock().unwrap();
    let sql = "UPDATE node_marketplaces SET url = 'https://www.github.com/a/b' WHERE id = ?1";
    c.execute(sql, [&id]).unwrap();
    drop(c);
    assert_eq!(text(lab.put(&id, None, Some(&key(2))).unwrap_err()), host);
    assert!(lab.server.take_seen().is_empty(), "GitHub was never asked");
    // With the setting off that is the answer, before the host and the kind.
    lab.cfg.fetcher.private.allowed = false;
    let e = lab.put(&id, None, Some("ghp_x")).unwrap_err();
    assert_eq!(text(e), format!("409 {OFF}"));
    let url = "https://gitlab.com/a/b";
    let e = add_blocking(&lab.store, &lab.cfg, url, DOMAIN, "u", Some("ghp_x"));
    assert_eq!(text(e.unwrap_err()), format!("409 {OFF}"));
    let e = lab.put("squrell", None, Some(&key(1))).unwrap_err();
    assert_eq!(text(e), format!("409 {NOT_FOR_SQURELL}"));
}

#[test]
fn a_new_key_is_tried_before_the_old_one_goes() {
    let lab = lab();
    let id = lab.add(Some(&key(1))).unwrap().id;
    let before = lab.row(&id);
    let e = lab.put(&id, Some(false), Some(&key(2))).unwrap_err();
    assert_eq!(text(e), format!("400 accessKey: {REFUSED}"));
    // GitHub has a bad day: the new key isn't saved untested.
    lab.server.take(REPO, Some(&key(2)));
    lab.server.fail(REPO, Some(503));
    let e = text(lab.put(&id, Some(false), Some(&key(2))).unwrap_err());
    assert!(
        e.starts_with("400 could not read the marketplace: git failed: "),
        "{e}"
    );
    assert_eq!(lab.row(&id), before);
    assert_eq!(lab.saved(&id), Some(key(1)));
    // It works: the key and `enabled` change together.
    lab.server.fail(REPO, None);
    let row = lab.put(&id, Some(false), Some(&key(2))).unwrap();
    assert!(row.is_private() && !row.enabled);
    assert_eq!(lab.saved(&id), Some(key(2)));
    let row = lab.put(&id, Some(true), None).unwrap();
    assert!(row.is_private() && row.enabled, "the key stays");
}

#[test]
fn a_problem_after_the_key_change_is_a_last_error() {
    let mut lab = lab();
    let id = lab.add(Some(&key(1))).unwrap().id;
    // A moved tag is a 409 on refresh; here the key change has worked, and the tag is the error.
    lab.repo.write(&[("listings/note.txt", "x")]);
    lab.repo.tag("open-notes-v1.0.0");
    lab.server.take(REPO, Some(&key(2)));
    let row = lab.put(&id, None, Some(&key(2))).unwrap();
    assert!(row.last_error.unwrap().contains("moved"));
    assert_eq!(lab.saved(&id), Some(key(2)));
    // The same for an index that names another domain.
    let index = lab.repo.work_dir().join("marketplace.json");
    let changed = std::fs::read_to_string(&index)
        .unwrap()
        .replace(DOMAIN, "other.community.example");
    lab.repo.write(&[("marketplace.json", &changed)]);
    let row = lab.put(&id, None, Some(&key(2))).unwrap();
    let why = row.last_error.unwrap();
    assert!(why.contains("declares publisherDomain `other"), "{why}");
    // Removing the key reads at once too.
    let row = lab.put(&id, None, Some("")).unwrap();
    assert!(!row.is_private());
    let hidden = "This repo doesn't exist, or it is private.";
    assert_eq!(row.last_error.as_deref(), Some(hidden));
    assert_eq!(row.listings.len(), 3, "the last good listings stay");
    // Once more: there is no key, so nothing happens.
    let checked = row.last_checked_at;
    lab.server.take_seen();
    let row = lab.put(&id, None, Some("")).unwrap();
    assert_eq!(row.last_error.as_deref(), Some(hidden));
    assert_eq!(row.last_checked_at, checked);
    assert!(lab.server.take_seen().is_empty());
    // A disabled marketplace is only asked for its tags, and its old error goes.
    let row = lab.put(&id, Some(false), Some(&key(2))).unwrap();
    assert_eq!((row.enabled, row.last_error), (false, None));
    assert_eq!(row.last_checked_at, checked);
    lab.store
        .record_marketplace_read(&id, 9, None, Some("old"))
        .unwrap();
    let row = lab.put(&id, None, Some("")).unwrap();
    assert_eq!(row.last_error, None);
}

#[test]
fn the_key_goes_with_its_marketplace() {
    let lab = lab();
    let keys = || -> i64 {
        let c = lab.store.connection.lock().unwrap();
        c.query_row("SELECT COUNT(*) FROM node_marketplace_keys", [], |r| {
            r.get(0)
        })
        .unwrap()
    };
    let id = lab.add(Some(&key(1))).unwrap().id;
    assert_eq!(keys(), 1);
    delete_blocking(&lab.store, &lab.cfg, &id, "olga").unwrap();
    assert_eq!(keys(), 0);
    // An older vamd deletes with these two statements and doesn't know the table of keys.
    let id = lab.add(Some(&key(1))).unwrap().id;
    {
        let c = lab.store.connection.lock().unwrap();
        let one = "DELETE FROM node_marketplaces WHERE id = ?1 AND preconfigured = 0";
        let two = "DELETE FROM node_marketplace_tags WHERE marketplace_id = ?1";
        assert_eq!(c.execute(one, [&id]).unwrap(), 1);
        c.execute(two, [&id]).unwrap();
    }
    assert_eq!(keys(), 0);
}

#[test]
fn git_messages_become_ours() {
    let lab = lab();
    let f = &lab.cfg.fetcher;
    let u = url::check_url(URL).unwrap();
    let remote = Remote::for_url(&u);
    let new = AccessKey::parse(&key(1)).unwrap();
    let with = || Source {
        remote: &remote,
        login: Login::New(&new),
    };
    assert_eq!(f.ls_remote_tags(with()).unwrap().len(), 3);
    assert_eq!(f.ls_remote_tags(&remote), Err(FetchError::Hidden));
    for status in [401, 403, 404] {
        lab.server.fail(REPO, Some(status));
        assert_eq!(
            f.ls_remote_tags(with()),
            Err(FetchError::KeyRefused),
            "{status}"
        );
        assert_eq!(
            f.ls_remote_tags(&remote),
            Err(FetchError::Hidden),
            "{status}"
        );
    }
    for status in [429, 500, 503] {
        lab.server.fail(REPO, Some(status));
        let e = f.ls_remote_tags(with()).unwrap_err().to_string();
        assert!(
            e.starts_with("git failed: ") && e.contains(&status.to_string()),
            "{e}"
        );
    }
    assert_eq!(FetchError::KeyRefused.to_string(), REFUSED);
    // What the server says about itself isn't Git's own message.
    assert!(!host_refused(
        "remote: fatal: repository 'x' not found\nfatal: early EOF"
    ));
    for guard in [
        "fatal: unable to access 'https://github.com/a/b/': CONNECT tunnel failed, response 403",
        "fatal: unable to access 'https://github.com/a/b/': Received HTTP code 403 from proxy after CONNECT",
    ] {
        assert!(!host_refused(guard), "{guard}");
    }
    // The real guard refuses an address: that is no answer of GitHub's.
    let net = Net::start(&lab, &[]);
    let mut f = f.clone();
    f.test_net = Some(net.for_fetcher());
    let https = Remote::Https {
        url: URL.into(),
        host: "github.com".into(),
    };
    for login in [Login::Nobody, Login::New(&new)] {
        let from = Source {
            remote: &https,
            login,
        };
        let e = f.ls_remote_tags(from).unwrap_err().to_string();
        assert!(e.starts_with("git failed: ") && e.contains("403"), "{e}");
    }
}

fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

#[test]
fn only_github_reads_get_the_key() {
    let mut lab = lab();
    let real = git_bin().unwrap();
    // Git, but it writes down each call and whether it was given settings.
    let log = lab.state.path().join("calls");
    let body = format!(
        "echo \"${{GIT_CONFIG_COUNT:-0}} $*\" >> {}\nexec {} \"$@\"",
        log.display(),
        real.display()
    );
    lab.cfg.fetcher.git_bin = Some(script(lab.state.path(), "git", &body));
    let id = lab.add(Some(&key(1))).unwrap().id;
    lab.put(&id, None, Some(&key(1))).unwrap();
    lab.refresh(&id);
    let row = lab.row(&id);
    cached_tag_commit(&lab.store, &lab.cfg, &row, "open-notes-v1.0.0").unwrap();
    let calls = std::fs::read_to_string(&log).unwrap();
    let (mut network, mut local) = (0, 0);
    for call in calls.lines() {
        let (given, args) = call.split_once(' ').unwrap();
        let reads_github = args.contains(" ls-remote ") || args.contains(" fetch ");
        assert_eq!(given == "1", reads_github, "{call}");
        *(if reads_github {
            &mut network
        } else {
            &mut local
        }) += 1;
        assert!(!call.contains("github_pat_"), "no key in the arguments");
        assert!(!call.contains(&header_form(&key(1))));
    }
    assert!(network >= 11 && local > network, "{network} {local}");
    let seen = lab.server.take_seen();
    let want = format!("Basic {}", header_form(&key(1)));
    assert!(seen.iter().all(|s| s.authorization.as_ref() == Some(&want)));

    // The one place checks the setting and the host again, whoever asks.
    let new = AccessKey::parse(&key(1)).unwrap();
    let on = lab.cfg.fetcher.private.clone();
    let off = PrivateRepos {
        allowed: false,
        ..on.clone()
    };
    let version = || Ok("git version 2.43.0".to_string());
    let saved = Login::Saved {
        store: &lab.store,
        id: &id,
    };
    for login in [Login::New(&new), saved] {
        assert!(login
            .key(&on, Some("github.com"), version)
            .unwrap()
            .is_some());
        for host in [None, Some("www.github.com"), Some("evil.example.com")] {
            let e = login.key(&on, host, version).unwrap_err();
            assert_eq!(e, FetchError::Refused(WRONG_HOST.into()));
        }
        let e = login.key(&off, Some("github.com"), version).unwrap_err();
        assert_eq!(e, FetchError::Refused(OFF.into()));
    }
}

/// github.com and evil.example.com over real TLS, behind a guard proxy whose traffic is written down.
struct Net {
    hosts: Vec<(&'static str, GitServer)>,
    ca_file: PathBuf,
    proxy_url: String,
    /// Everything Git said to the guard proxy.
    heard: Arc<Mutex<Vec<u8>>>,
    _lease: guard::ProxyLease,
    _guard: GuardProxy,
}

struct Names(Vec<(String, SocketAddr)>);

impl vam_security::ssrf_guard::HostResolver for Names {
    fn lookup(&self, host: &str, _port: u16) -> std::io::Result<Vec<SocketAddr>> {
        let found = self.0.iter().filter(|(h, _)| h == host).map(|(_, a)| *a);
        Ok(found.collect())
    }
}

impl Net {
    /// The real guard, except that it takes the loopback address of the `open` hosts. With none it
    /// refuses github.com, as it does for a private address.
    fn start(lab: &Lab, open: &[&'static str]) -> Self {
        fn none(_: IpAddr) -> bool {
            false
        }
        let names = ["github.com", "evil.example.com"];
        let own = rcgen::generate_simple_self_signed(names.map(String::from)).unwrap();
        let ca_file = lab.state.path().join("ca.pem");
        std::fs::write(&ca_file, own.cert.pem()).unwrap();
        let key = rustls_pki_types::PrivatePkcs8KeyDer::from(own.key_pair.serialize_der());
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let tls = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![own.cert.der().clone()], key.into())
            .unwrap();
        let tls = Arc::new(tls);
        let (mut hosts, mut addrs) = (Vec::new(), Vec::new());
        for name in names {
            // Its own record of requests, over the same repositories.
            let server = GitServer::start(lab.repo.dir.path().to_path_buf()).unwrap();
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            addrs.push((name.to_string(), listener.local_addr().unwrap()));
            let (serving, tls) = (server.clone(), tls.clone());
            std::thread::spawn(move || {
                for tcp in listener.incoming().flatten() {
                    let (serving, tls) = (serving.clone(), tls.clone());
                    std::thread::spawn(move || {
                        let conn = rustls::ServerConnection::new(tls).unwrap();
                        let mut stream = rustls::StreamOwned::new(conn, tcp);
                        let _ = serving.serve(&mut stream);
                        stream.conn.send_close_notify();
                        let _ = stream.flush();
                    });
                }
            });
            hosts.push((name, server));
        }
        let mut policy = GuardPolicy::production();
        policy.resolver = Arc::new(Names(addrs));
        if !open.is_empty() {
            policy.refuse_ip = none;
        }
        let guard = GuardProxy::start(policy).unwrap();
        let lease = guard.lease();
        let heard: Arc<Mutex<Vec<u8>>> = Arc::default();
        let tap = TcpListener::bind("127.0.0.1:0").unwrap();
        let (real, at) = (guard.addr(), tap.local_addr().unwrap());
        let proxy_url = lease.url().replace(&real.to_string(), &at.to_string());
        let writing = heard.clone();
        std::thread::spawn(move || {
            for client in tap.incoming().flatten() {
                let to = TcpStream::connect(real).unwrap();
                let (mut c, mut t) = (client.try_clone().unwrap(), to.try_clone().unwrap());
                std::thread::spawn(move || {
                    let _ = std::io::copy(&mut t, &mut c);
                    let _ = c.shutdown(std::net::Shutdown::Both);
                });
                let writing = writing.clone();
                std::thread::spawn(move || {
                    let (mut from, mut to) = (client, to);
                    let mut buf = [0u8; 4096];
                    while let Ok(n @ 1..) = from.read(&mut buf) {
                        writing.lock().unwrap().extend_from_slice(&buf[..n]);
                        if to.write_all(&buf[..n]).is_err() {
                            break;
                        }
                    }
                    let _ = to.shutdown(std::net::Shutdown::Write);
                });
            }
        });
        Net {
            hosts,
            ca_file,
            proxy_url,
            heard,
            _lease: lease,
            _guard: guard,
        }
    }

    fn for_fetcher(&self) -> Arc<TestNet> {
        Arc::new(TestNet {
            proxy_url: self.proxy_url.clone(),
            ca_file: self.ca_file.clone(),
        })
    }

    fn host(&self, name: &str) -> &GitServer {
        &self.hosts.iter().find(|(n, _)| *n == name).unwrap().1
    }
}

#[test]
fn git_sends_the_key_to_github_only() {
    let lab = lab();
    let net = Net::start(&lab, &["github.com", "evil.example.com"]);
    let (github, evil) = (net.host("github.com"), net.host("evil.example.com"));
    github.take(REPO, Some(&key(1)));
    let mut f = lab.cfg.fetcher.clone();
    f.test_net = Some(net.for_fetcher());
    let url = format!("https://github.com/{REPO}");
    let remote = Remote::Https {
        url: url.clone(),
        host: "github.com".into(),
    };
    let new = AccessKey::parse(&key(1)).unwrap();
    let from = Source {
        remote: &remote,
        login: Login::New(&new),
    };
    // A read of the tags and a fetch, over TLS, through the guard.
    assert_eq!(f.ls_remote_tags(from).unwrap().len(), 3);
    f.fetch("m-1", from, &["open-notes-v1.0.0".into()]).unwrap();
    let want = Some(format!("Basic {}", header_form(&key(1))));
    let seen = github.take_seen();
    assert!(
        seen.len() >= 4 && seen.iter().all(|s| s.authorization == want),
        "{seen:?}"
    );
    // The guard carried it and saw neither form of the key.
    let heard = String::from_utf8_lossy(&net.heard.lock().unwrap()).into_owned();
    assert!(heard.contains("CONNECT github.com:443 HTTP/1.1"));
    assert!(!heard.contains(&key(1)) && !heard.contains(&header_form(&key(1))));
    // github.com sends Git to another host: Git doesn't go there. That is what protects the key: a Git
    // that follows redirects sends its later requests, with the header, to the new host (2.43).
    github.redirect_to(Some("https://evil.example.com"));
    assert!(f.ls_remote_tags(from).is_err());
    assert!(evil.take_seen().is_empty());
}

#[test]
fn an_old_git_is_named_as_the_reason() {
    for (version, ok) in [
        ("git version 2.31.0", true),
        ("git version 2.43.0", true),
        ("git version 3.0.1", true),
        ("git version 2.39.5 (Apple Git-154)", true),
        ("git version 2.45.1.windows.1", true),
        ("git version 2.30.9", false),
        ("git version 1.99.0", false),
        ("something else", false),
        ("", false),
    ] {
        assert_eq!(reads_settings_from_env(version), ok, "{version}");
    }
    let mut lab = lab();
    let id = lab.add(Some(&key(1))).unwrap().id;
    let body = format!(
        "case \"$*\" in *--version) echo 'git version 2.30.2'; exit 0;; esac\nexec {} \"$@\"",
        git_bin().unwrap().display()
    );
    lab.cfg.fetcher.git_bin = Some(script(lab.state.path(), "git", &body));
    lab.server.take_seen();
    assert_eq!(lab.refresh(&id).last_error.as_deref(), Some(OLD_GIT));
    let e = lab.put(&id, None, Some(&key(1))).unwrap_err();
    assert_eq!(
        text(e),
        format!("400 could not read the marketplace: {OLD_GIT}")
    );
    assert!(lab.server.take_seen().is_empty(), "no read was started");
    // A public one goes on working.
    lab.server.take(REPO, None);
    assert_eq!(lab.put(&id, None, Some("")).unwrap().last_error, None);
}

#[test]
fn a_key_that_cannot_be_opened_asks_for_a_new_one() {
    let mut lab = lab();
    let id = lab.add(Some(&key(1))).unwrap().id;
    let other = vault(&lab.store, 7).value_lock();
    lab.cfg.fetcher.private = PrivateRepos::new(true, other);
    lab.server.take_seen();
    assert_eq!(lab.refresh(&id).last_error.as_deref(), Some(CANT_OPEN));
    let row = lab.row(&id);
    let e = cached_tag_commit(&lab.store, &lab.cfg, &row, "open-notes-v1.0.0").unwrap_err();
    assert_eq!(e.to_string(), CANT_OPEN);
    assert!(lab.server.take_seen().is_empty(), "no read without a login");
    // A new key is locked with this node's master key.
    let row = lab.put(&id, None, Some(&key(1))).unwrap();
    assert_eq!(row.last_error, None);
    // A key that can't even be looked up fails the read too.
    {
        let c = lab.store.connection.lock().unwrap();
        c.execute_batch("ALTER TABLE node_marketplace_keys RENAME TO gone")
            .unwrap();
    }
    let u = url::check_url(URL).unwrap();
    let from = Source {
        remote: &Remote::for_url(&u),
        login: Login::Saved {
            store: &lab.store,
            id: &id,
        },
    };
    lab.server.take_seen();
    let e = lab.cfg.fetcher.ls_remote_tags(from).unwrap_err();
    assert!(matches!(e, FetchError::Refused(_)), "{e:?}");
    assert!(lab.server.take_seen().is_empty());
}

#[test]
fn no_secret_lookup_finds_an_access_key() {
    let lab = lab();
    let id = lab.add(Some(&key(1))).unwrap().id;
    let v = vault(&lab.store, 0);
    assert!(v.list_metadata().unwrap().is_empty());
    for name in [
        id.clone(),
        format!("marketplace/{id}"),
        format!("marketplaces/{id}/access-key"),
        "github.com".to_string(),
        "github/access-key".to_string(),
    ] {
        assert!(v.get_metadata(&name).is_err(), "{name}");
        assert!(v.decrypt_secret(&name).is_err(), "{name}");
    }
    // Only its own table has a trace of it, and there it is locked.
    let c = lab.store.connection.lock().unwrap();
    let mut tables = c
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
        .unwrap();
    let names: Vec<String> = tables
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let locked = {
        let sql = "SELECT ciphertext FROM node_marketplace_keys";
        c.query_row(sql, [], |r| r.get::<_, Vec<u8>>(0)).unwrap()
    };
    let has = |cell: &[u8], what: &[u8]| cell.windows(what.len()).any(|w| w == what);
    for name in names {
        let mut stmt = c.prepare(&format!("SELECT * FROM \"{name}\"")).unwrap();
        let columns = stmt.column_count();
        let mut rows = stmt.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            for i in 0..columns {
                use rusqlite::types::ValueRef::{Blob, Text};
                let (Text(cell) | Blob(cell)) = row.get_ref(i).unwrap() else {
                    continue;
                };
                assert!(!has(cell, key(1).as_bytes()), "{name}");
                assert!(!has(cell, header_form(&key(1)).as_bytes()), "{name}");
                assert!(
                    name == "node_marketplace_keys" || !has(cell, &locked),
                    "{name}"
                );
            }
        }
    }
}

#[test]
fn git_output_loses_both_forms_of_the_key() {
    let k = AccessKey::parse(&key(1)).unwrap();
    let (raw, header) = (key(1), header_form(&key(1)));
    let said = format!("a {raw} b {header} c");
    assert_eq!(k.remove_from(&said, false), "a *** b *** c");
    for form in [&raw, &header] {
        for n in [1, 12, 40, form.len() - 1] {
            let said = format!("fatal: ^{}", &form[..n]);
            assert_eq!(k.remove_from(&said, true), "fatal: ^***", "{n}");
            assert_eq!(
                k.remove_from(&said, false),
                said,
                "a whole text is left as it is"
            );
        }
    }
    assert_eq!(k.remove_from("fatal: nothing.", true), "fatal: nothing.");
    assert_eq!(format!("{k:?}").matches("github_pat").count(), 0);

    // Through a real call: a Git that prints its environment, whole, long, and cut at the cap.
    let mut lab = lab();
    let u = url::check_url(URL).unwrap();
    let remote = Remote::for_url(&u);
    let from = Source {
        remote: &remote,
        login: Login::New(&k),
    };
    let last_part = "x".repeat(16 * 1024 - 60);
    for print in [
        "echo \"fatal: $GIT_CONFIG_VALUE_0\" >&2; echo $GIT_CONFIG_VALUE_0".to_string(),
        // The text that is kept ends in the middle of the header.
        format!("printf 'fatal: ' >&2; printf '%s' '{last_part}' | tr x ' ' >&2; echo \"$GIT_CONFIG_VALUE_0\" >&2"),
    ] {
        let body = format!(
            "case \"$*\" in *--version) echo 'git version 2.43.0'; exit 0;; esac\n{print}\nexit 1"
        );
        lab.cfg.fetcher.git_bin = Some(script(lab.state.path(), "git", &body));
        let e = lab.cfg.fetcher.ls_remote_tags(from).unwrap_err().to_string();
        assert!(e.contains("***"), "{e}");
        for n in [12, header.len()] {
            assert!(!e.contains(&header[..n]), "{e}");
        }
    }
}

#[test]
fn key_changes_are_in_the_audit_log() {
    let lab = lab();
    let ledger = std::sync::Arc::new(vam_telemetry::PartitionedAuditLedger::new());
    lab.store.set_audit_ledger(ledger.clone());
    let id = lab.add(Some(&key(1))).unwrap().id;
    assert!(lab.put(&id, None, Some(&key(3))).is_err());
    lab.put(&id, None, Some(&key(1))).unwrap();
    lab.put(&id, None, Some("")).unwrap();
    lab.put(&id, None, Some("")).unwrap();
    lab.put(&id, Some(false), Some(&key(1))).unwrap();
    delete_blocking(&lab.store, &lab.cfg, &id, "olga").unwrap();
    let put = |replaced: bool| {
        let facts = json!({ "id": id, "url": URL, "replaced": replaced });
        ("vam.v1.marketplace.key.put", facts)
    };
    let gone = || {
        let facts = json!({ "id": id, "url": URL });
        ("vam.v1.marketplace.key.deleted", facts)
    };
    let want = [put(false), put(true), gone(), put(false), gone()];
    let partition = vam_telemetry::tenant::TenantContext::partition_key(
        vam_telemetry::current_tenant_id().as_str(),
        crate::workflow::IDENTITY_AUDIT_PARTITION,
    );
    let records = ledger.read_partition(&partition);
    assert_eq!(records.len(), want.len(), "a refused key records nothing");
    for (r, (event, facts)) in records.iter().zip(want) {
        assert_eq!(r.event_type, event);
        // The log keeps a digest of the facts, which have no key in them.
        use sha2::{Digest, Sha256};
        let digest = format!("{:x}", Sha256::digest(facts.to_string().as_bytes()));
        assert_eq!(r.payload_digest, digest);
        assert_eq!(r.user_id.as_deref(), Some("olga"));
    }
}
