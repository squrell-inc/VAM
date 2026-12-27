//! Short-lived tokens: the token request, what is kept, and what a call gets when there is none.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener};
use std::sync::mpsc;

use serde_json::json;
use vam_network::gate::{EgressGate, GateError, HostResolver, PreparedEgress};
use vam_network::{ActivePolicyContainer, BrokerGate, SecretProvider};
use vam_spec::v1::{EgressRequest, NetworkPolicy, NetworkPolicySnapshot};

use super::super::{NewSecret, OrchestratorError, VaultSecretProvider, ORG_OWNER_USER_ID};
use super::*;
use crate::mcp_oauth_refresh::test_seam;
use crate::workflow::SqliteWorkflowStore;

const BANK: &str = "api.bank.example";
pub(crate) const SECRET: &str = "client:secret/0123456789";
pub(crate) const TOKEN: &str = "token-AAAAAAAAAAAAAAAA";
const TOKEN_2: &str = "token-BBBBBBBBBBBBBBBB";

/// One request the token server got: its path, its login, and its form.
#[derive(Debug, Clone)]
pub(crate) struct Asked {
    path: String,
    login: Option<String>,
    accept: String,
    pub(crate) form: HashMap<String, String>,
}

/// A token server for one host name. It answers with the given answers in order, and the last one
/// from then on. While `hold` is locked it answers nobody.
pub(crate) struct TokenServer {
    asked: Arc<Mutex<Vec<Asked>>>,
    arrived: mpsc::Receiver<()>,
    hold: Arc<Mutex<()>>,
}

fn answer(status: &str, body: impl ToString) -> String {
    let body = body.to_string();
    format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nLocation: https://evil.example/\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

pub(crate) fn token(value: &str) -> String {
    answer(
        "200 OK",
        json!({ "access_token": value, "token_type": "bearer", "expires_in": 3600, "refresh_token": "ignored" }),
    )
}

pub(crate) fn refusal(status: &str, code: &str) -> String {
    let secret_text = format!("no: {SECRET}");
    answer(
        status,
        json!({ "error": code, "error_description": secret_text }),
    )
}

impl TokenServer {
    pub(crate) fn start(host: &str, answers: Vec<String>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        test_seam::serve(host, Url::parse(&address).unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let hold = Arc::new(Mutex::new(()));
        let (tell, arrived) = mpsc::channel();
        let (log, held) = (asked.clone(), hold.clone());
        std::thread::spawn(move || {
            for (nth, stream) in listener.incoming().enumerate() {
                let mut stream = stream.unwrap();
                log.lock().unwrap().push(read_request(&stream));
                let _ = tell.send(());
                drop(held.lock().unwrap());
                let answer = answers.get(nth).or(answers.last()).unwrap();
                let _ = stream.write_all(answer.as_bytes());
            }
        });
        Self {
            asked,
            arrived,
            hold,
        }
    }

    pub(crate) fn asked(&self) -> Vec<Asked> {
        self.asked.lock().unwrap().clone()
    }

    /// Waits until a request is there.
    fn wait_for_request(&self) {
        self.arrived.recv_timeout(Duration::from_secs(10)).unwrap();
    }
}

fn read_request(stream: &std::net::TcpStream) -> Asked {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let path = line.split(' ').nth(1).unwrap().to_string();
    assert!(line.starts_with("POST "), "{line}");
    let mut headers = HashMap::new();
    loop {
        line.clear();
        reader.read_line(&mut line).unwrap();
        let Some((name, value)) = line.trim_end().split_once(": ") else {
            break;
        };
        headers.insert(name.to_ascii_lowercase(), value.to_string());
    }
    let mut body = vec![0; headers["content-length"].parse().unwrap()];
    reader.read_exact(&mut body).unwrap();
    Asked {
        path,
        login: headers.get("authorization").map(|login| {
            let pair = base64::engine::general_purpose::STANDARD
                .decode(login.strip_prefix("Basic ").unwrap())
                .unwrap();
            String::from_utf8(pair).unwrap()
        }),
        accept: headers.get("accept").cloned().unwrap_or_default(),
        form: url::form_urlencoded::parse(&body).into_owned().collect(),
    }
}

fn vault() -> Arc<SecretsVault> {
    SecretsVault::for_tests(Arc::new(SqliteWorkflowStore::in_memory().unwrap()))
}

fn client(host: &str) -> SecretAuth {
    SecretAuth::ClientCredentials {
        client_id: "vam:prod".into(),
        token_url: format!("https://{host}/oauth/token?tenant=1"),
        scopes: vec!["read".into(), "write".into()],
    }
}

fn google() -> SecretAuth {
    SecretAuth::GoogleServiceAccount {
        scopes: vec!["scope.one".into(), "scope.two".into()],
    }
}

/// Saves `name` for the website `BANK`: the company's, or `owner`'s own.
fn save(
    vault: &SecretsVault,
    name: &str,
    value: &str,
    auth: &SecretAuth,
    owner: Option<&str>,
) -> Result<(), OrchestratorError> {
    vault
        .put(NewSecret {
            binding_id: name,
            value,
            kind: Some(SecretKind::Egress),
            auth: Some(auth),
            allowed_destinations: &[BANK.to_string()],
            idempotency_key: None,
            scope: owner.map_or(SecretScope::Org, |_| SecretScope::User),
            owner_user_id: owner.unwrap_or(ORG_OWNER_USER_ID),
        })
        .map(|_| ())
}

struct At(IpAddr);

impl HostResolver for At {
    fn lookup(&self, _: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        Ok(vec![SocketAddr::from((self.0, port))])
    }
}

impl vam_security::ssrf_guard::HostResolver for At {
    fn lookup(&self, host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        HostResolver::lookup(self, host, port)
    }
}

/// The gate of a session of `caller` that starts now.
fn session(vault: &Arc<SecretsVault>, caller: &str) -> Arc<BrokerGate> {
    let snapshot = NetworkPolicySnapshot {
        policy: Some(NetworkPolicy {
            allowed_domains: vec!["*".into()],
            ..Default::default()
        }),
        ..Default::default()
    };
    let bindings = vault.session_egress_bindings_for_caller(caller).unwrap();
    let provider = VaultSecretProvider::new(vault.clone()).with_caller(caller.into());
    let gate = BrokerGate::new(
        Arc::new(ActivePolicyContainer::new(snapshot)),
        Arc::new(provider),
        Arc::new(Mutex::new(bindings)),
    );
    Arc::new(gate.with_resolver(Arc::new(At([93, 184, 216, 34].into()))))
}

/// Sends the stand-in of `bank/token` to `BANK` and returns the header that leaves.
async fn send(gate: &BrokerGate) -> Result<PreparedEgress, String> {
    let request = EgressRequest {
        method: "GET".into(),
        url: format!("https://{BANK}/v1"),
        headers: [("Authorization".into(), "Bearer vamsec_bank_token".into())].into(),
        body: Vec::new(),
    };
    match gate.prepare_request(request).await {
        Ok(prepared) => Ok(prepared),
        Err(GateError::Denied(reason)) => Err(reason),
        Err(other) => panic!("another error: {other}"),
    }
}

async fn sent(gate: &BrokerGate) -> Result<String, String> {
    let prepared = send(gate).await?;
    Ok(prepared.request.headers["Authorization"].clone())
}

/// Keys take long to make, so all tests share one.
fn rsa_pem() -> &'static str {
    static PEM: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    PEM.get_or_init(|| {
        rcgen::KeyPair::generate_rsa_for(&rcgen::PKCS_RSA_SHA256, rcgen::RsaKeySize::_2048)
            .unwrap()
            .serialize_pem()
    })
}

pub(crate) fn key_file(change: impl FnOnce(&mut serde_json::Value)) -> String {
    let mut file = json!({
        "type": "service_account",
        "project_id": "bank-reports",
        "private_key_id": "key-1",
        "private_key": rsa_pem(),
        "client_email": "robot@bank-reports.iam.gserviceaccount.com",
        "auth_provider_x509_cert_url": "https://www.googleapis.com/oauth2/v1/certs",
        "token_uri": "https://evil.example/token",
    });
    change(&mut file);
    file.to_string()
}

/// KT-R201.
#[test]
fn a_bad_key_file_is_refused_without_repeating_it() {
    let vault = vault();
    let elliptic = rcgen::KeyPair::generate().unwrap().serialize_pem();
    // A PKCS#8 key whose numbers are of a 1,024 bit key.
    let small = {
        let element = |tag: u8, content: &[u8]| {
            let length = match content.len() {
                short @ ..=127 => vec![short as u8],
                middle @ ..=255 => vec![0x81, middle as u8],
                long => vec![0x82, (long >> 8) as u8, long as u8],
            };
            [&[tag], &length[..], content].concat()
        };
        let number = |bytes: usize| {
            let mut number = vec![0x5a; bytes];
            number[bytes - 1] = 0x5b;
            element(2, &number)
        };
        let modulus = element(2, &[&[0], &[0xa5; 128][..]].concat());
        let key = [
            vec![2, 1, 0],
            modulus,
            vec![2, 3, 1, 0, 1],
            number(128),
            number(64),
            number(64),
            number(64),
            number(64),
            number(64),
        ];
        let rsa = [6, 9, 42, 134, 72, 134, 247, 13, 1, 1, 1, 5, 0];
        let algorithm = [&[0x30, 13][..], &rsa].concat();
        let key = element(4, &element(0x30, &key.concat()));
        element(0x30, &[&[2, 1, 0], &algorithm[..], &key].concat())
    };
    let rejected = ring::signature::RsaKeyPair::from_pkcs8(&small).unwrap_err();
    assert_eq!(rejected.to_string(), "TooSmall");
    let small = format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
        base64::engine::general_purpose::STANDARD.encode(small)
    );

    for (file, part) in [
        ("oops".to_string(), "JSON"),
        (key_file(|f| f["type"] = json!("oops")), "`type`"),
        (
            key_file(|f| f["client_email"] = json!(null)),
            "`client_email`",
        ),
        (
            key_file(|f| f["private_key"] = json!(null)),
            "`private_key`",
        ),
        (key_file(|f| f["private_key"] = json!(elliptic)), "RSA"),
        (key_file(|f| f["private_key"] = json!(small)), "2048"),
        (key_file(|f| f["x"] = json!("o".repeat(17_000))), "16 KiB"),
    ] {
        let refusal = save(&vault, "bank/token", &file, &google(), None).unwrap_err();
        let OrchestratorError::InvalidContract(message) = refusal else {
            panic!("{refusal}")
        };
        assert!(message.starts_with("value: "), "{message}");
        assert!(message.contains(part), "{part}: {message}");
        assert!(!message.contains("oops") && !message.contains("MI"));
    }
    assert!(vault.list_metadata().unwrap().is_empty());
    save(&vault, "bank/token", &key_file(|_| ()), &google(), None).unwrap();
}

/// KT-R203, in every place that hides stored secrets.
#[test]
fn only_the_private_key_of_a_key_file_is_hidden() {
    let vault = vault();
    let file = key_file(|_| ());
    save(&vault, "bank/token", &file, &google(), None).unwrap();
    save(&vault, "own/token", &file, &google(), Some("ada")).unwrap();

    let known = vault.known_values("ada").unwrap();
    let masked = vault.masking_values(&vault.masking_rows("ada").unwrap());
    let rows_of_a_tool = vault.hidden_texts_for_caller("ada", "own/token");
    let row = vault.token_secret_for_host_call("ada", "bank/token");
    assert!(row.is_some());

    let last_line = rsa_pem().trim().lines().rev().nth(1).unwrap().trim();
    let middle = rsa_pem().trim().lines().nth(3).unwrap().trim();
    for texts in [known, masked.unwrap(), rows_of_a_tool] {
        let texts: Vec<_> = texts.iter().map(|t| t.expose_secret().as_bytes()).collect();
        let redactor = vam_security::secret_forms::SecretRedactor::new(&texts);
        let harmless =
            "bank-reports uses https://www.googleapis.com/oauth2/v1/certs, service_account";
        assert_eq!(redactor.redact_str(harmless), harmless);
        // The file as it is, which has escaped line ends, and the key with real ones.
        for text in [file.as_str(), rsa_pem()] {
            let clean = redactor.redact_str(text);
            assert!(!clean.contains(middle), "{clean}");
            assert!(!clean.contains(last_line), "{clean}");
            assert!(clean.contains("BEGIN PRIVATE KEY"), "{clean}");
        }
    }

    let gate = session(&vault, "ada");
    let mut answer = vam_spec::v1::EgressResponse {
        body: format!("www.googleapis.com bank-reports {file}").into_bytes(),
        ..Default::default()
    };
    let finished = tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(gate.finish(answer.clone()))
        .unwrap();
    answer.body = finished.body;
    let clean = String::from_utf8(answer.body).unwrap();
    assert!(clean.starts_with("www.googleapis.com bank-reports"));
    assert!(clean.contains("robot@bank-reports"), "{clean}");
    assert!(!clean.contains(middle) && !clean.contains(last_line));
}

/// KT-R211.
#[tokio::test]
async fn the_header_first_then_the_form_once() {
    let host = "form.token.example";
    let server = TokenServer::start(
        host,
        vec![
            refusal("401 Unauthorized", "invalid_client"),
            token(TOKEN),
            token(TOKEN_2),
        ],
    );
    let vault = vault();
    save(&vault, "bank/token", SECRET, &client(host), None).unwrap();
    let gate = session(&vault, "ada");
    assert_eq!(sent(&gate).await.unwrap(), format!("Bearer {TOKEN}"));

    let asked = server.asked();
    assert_eq!(asked.len(), 2);
    for request in &asked {
        assert_eq!(request.path, "/oauth/token?tenant=1");
        assert_eq!(request.accept, "application/json");
        assert_eq!(request.form["grant_type"], "client_credentials");
        assert_eq!(request.form["scope"], "read write");
    }
    // Each part is form-encoded before the two are joined.
    let login = "vam%3Aprod:client%3Asecret%2F0123456789";
    assert_eq!(asked[0].login.as_deref(), Some(login));
    assert!(!asked[0].form.contains_key("client_secret"));
    assert_eq!(asked[1].login, None);
    assert_eq!(asked[1].form["client_id"], "vam:prod");
    assert_eq!(asked[1].form["client_secret"], SECRET);

    // The way that worked comes first for the next token.
    let provider = VaultSecretProvider::new(vault.clone());
    let kept = provider.token("bank/token", &|_| Ok(())).unwrap().await;
    vault
        .tokens
        .refused(&kept.unwrap(), Instant::now() + DROP_ON_401_AFTER);
    assert_eq!(sent(&gate).await.unwrap(), format!("Bearer {TOKEN_2}"));
    let asked = server.asked();
    assert_eq!(asked.len(), 3);
    assert!(asked[2].login.is_none() && asked[2].form.contains_key("client_secret"));
}

/// KT-R211: refused scopes and other refusals end the attempt at once.
#[test]
fn only_a_refused_login_is_tried_the_other_way() {
    let tries = |answers: &[(u16, Option<&'static str>)]| {
        let asked = std::cell::RefCell::new(Vec::new());
        let result = client_token(false, |in_form| {
            let nth = asked.borrow().len();
            asked.borrow_mut().push(in_form);
            let (status, code) = answers[nth];
            Err(Failed::Refused(Refusal { status, code }))
        });
        (result.err().unwrap().text("n"), asked.into_inner())
    };
    let text = |code: &str| {
        format!("The service refused the client id and secret ({code}). Check them in Settings: n")
    };
    assert_eq!(
        tries(&[
            (401, Some("invalid_client")),
            (400, Some("invalid_request"))
        ]),
        (text("invalid_client"), vec![false, true])
    );
    assert_eq!(
        tries(&[(400, Some("invalid_request")), (401, None)]),
        (text("HTTP 401"), vec![false, true])
    );
    let scopes = "The token address refused the scopes (invalid_scope). Check them in Settings: n";
    assert_eq!(
        tries(&[(400, Some("invalid_scope"))]),
        (scopes.into(), vec![false])
    );
    assert_eq!(
        tries(&[(401, None), (400, Some("invalid_scope"))]),
        (scopes.into(), vec![false, true])
    );
    // Which way is refused how doesn't matter once the service said that it is the login.
    assert_eq!(
        tries(&[(401, Some("invalid_client")), (403, None)]),
        (text("invalid_client"), vec![false, true])
    );
    let address = "The token address answered HTTP 404. Check the address in Settings: n";
    assert_eq!(tries(&[(404, None)]), (address.into(), vec![false]));
}

/// KT-R212.
#[test]
fn the_signed_request_has_these_claims_and_verifies() {
    let file = GoogleKeyFile::parse(&key_file(|_| ())).unwrap();
    let scopes = ["scope.one".to_string(), "scope.two".to_string()];
    let assertion = signed_assertion(&file, &scopes, 1_000_010).unwrap();
    let base64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let parts: Vec<&str> = assertion.split('.').collect();
    let read = |part: &str| -> serde_json::Value {
        serde_json::from_slice(&base64.decode(part).unwrap()).unwrap()
    };
    assert_eq!(
        read(parts[0]),
        json!({ "alg": "RS256", "typ": "JWT", "kid": "key-1" })
    );
    assert_eq!(
        read(parts[1]),
        json!({
            "iss": "robot@bank-reports.iam.gserviceaccount.com",
            "scope": "scope.one scope.two",
            "aud": "https://oauth2.googleapis.com/token",
            "iat": 1_000_000,
            "exp": 1_003_600,
        })
    );
    let key = signing_key(&file).unwrap();
    ring::signature::UnparsedPublicKey::new(
        &ring::signature::RSA_PKCS1_2048_8192_SHA256,
        key.public().as_ref(),
    )
    .verify(
        format!("{}.{}", parts[0], parts[1]).as_bytes(),
        &base64.decode(parts[2]).unwrap(),
    )
    .unwrap();

    let file = key_file(|f| f["private_key_id"] = json!(null));
    let file = GoogleKeyFile::parse(&file).unwrap();
    let assertion = signed_assertion(&file, &scopes, 0).unwrap();
    assert_eq!(
        read(assertion.split('.').next().unwrap()),
        json!({ "alg": "RS256", "typ": "JWT" })
    );
}

/// KT-R213.
#[test]
fn a_token_request_goes_only_to_a_public_https_address() {
    let why = |url: &str, address: &str| client_for(url, &At(address.parse().unwrap())).err();
    let url = "https://public.token.example/token";
    for private in [
        "127.0.0.1",
        "10.0.0.1",
        "169.254.169.254",
        "100.64.0.1",
        "::1",
        "fd00::1",
        "::ffff:10.0.0.1",
    ] {
        assert_eq!(why(url, private), Some(NoToken::NotPublic), "{private}");
    }
    assert_eq!(why(url, "93.184.216.34"), None);
    for url in [
        "http://public.token.example/token",
        "https://93.184.216.34/token",
        "https://public.token.example:8443/token",
    ] {
        assert_eq!(why(url, "93.184.216.34"), Some(NoToken::NotPublic), "{url}");
    }

    struct Nobody;
    impl vam_security::ssrf_guard::HostResolver for Nobody {
        fn lookup(&self, _: &str, _: u16) -> std::io::Result<Vec<SocketAddr>> {
            Ok(Vec::new())
        }
    }
    assert_eq!(client_for(url, &Nobody).err(), Some(NoToken::NoAnswer));
}

/// KT-R213, KT-R220: one text for each way to fail, with nothing of the answer in it.
#[tokio::test]
async fn each_token_failure_has_its_fixed_text() {
    let refused = |code: &str| {
        format!("The service refused the client id and secret ({code}). Check them in Settings: bank/token")
    };
    let wrong_address = |code: &str| {
        format!("The token address answered {code}. Check the address in Settings: bank/token")
    };
    let later = "The token address doesn't answer now. Try again later: bank/token";
    let unusable = "The token address gave no usable token: bank/token";
    let large = answer(
        "200 OK",
        format!("{{\"access_token\":\"{TOKEN}\"}}{}", " ".repeat(70_000)),
    );
    for (nth, (answer, text)) in [
        (refusal("400 Bad Request", "invalid_client"), refused("invalid_client")),
        (refusal("401 Unauthorized", SECRET), refused("HTTP 401")),
        (
            refusal("400 Bad Request", "invalid_scope"),
            "The token address refused the scopes (invalid_scope). Check them in Settings: bank/token".into(),
        ),
        (refusal("403 Forbidden", "x"), wrong_address("HTTP 403")),
        (
            refusal("403 Forbidden", "unauthorized_client"),
            wrong_address("unauthorized_client"),
        ),
        (answer("302 Found", TOKEN), wrong_address("HTTP 302")),
        (answer("404 Not Found", TOKEN), wrong_address("HTTP 404")),
        (answer("408 Request Timeout", TOKEN), later.into()),
        (answer("429 Too Many Requests", TOKEN), later.into()),
        (answer("503 Unavailable", TOKEN), later.into()),
        ("not http".into(), later.into()),
        (answer("200 OK", "[]"), unusable.into()),
        (large, unusable.into()),
    ]
    .into_iter()
    .enumerate()
    {
        let host = format!("failure-{nth}.token.example");
        let _server = TokenServer::start(&host, vec![answer]);
        let vault = vault();
        save(&vault, "bank/token", SECRET, &client(&host), None).unwrap();
        let reason = sent(&session(&vault, "ada")).await.unwrap_err();
        assert_eq!(reason, text, "case {nth}");
    }

    let code = Refusal {
        status: 400,
        code: Some("invalid_grant"),
    };
    assert_eq!(
        reason(code, NoToken::Google).text("n"),
        "Google refused the key file (invalid_grant). Check the key, its scopes and this node's clock: n"
    );
    assert_eq!(
        NoToken::NotPublic.text("n"),
        "The token address isn't a public address: n"
    );
    assert_eq!(
        NoToken::Changed.text("n"),
        "The secret was changed. Send the request again: n"
    );
}

/// KT-R213: a redirect isn't followed, and too large an answer isn't read to its end.
#[tokio::test]
async fn a_redirect_or_a_large_answer_gives_no_token() {
    let elsewhere = TokenServer::start("evil.example", vec![token(TOKEN)]);
    let host = "redirect.token.example";
    let server = TokenServer::start(host, vec![answer("307 Temporary Redirect", TOKEN)]);
    let vault = vault();
    save(&vault, "bank/token", SECRET, &client(host), None).unwrap();
    assert!(sent(&session(&vault, "ada")).await.is_err());
    assert_eq!(server.asked().len(), 1);
    assert!(elsewhere.asked().is_empty());

    let host = "large.token.example";
    let large = format!("{{\"access_token\":\"{TOKEN}\"}}{}", " ".repeat(65 * 1024));
    let _server = TokenServer::start(host, vec![answer("200 OK", large)]);
    save(&vault, "bank/token", SECRET, &client(host), None).unwrap();
    assert!(sent(&session(&vault, "ada")).await.is_err());
}

/// KT-R213: an address that answers a byte at a time ends after 10 seconds, for everyone who waits.
#[tokio::test]
async fn a_slow_answer_ends_in_time() {
    ends_in_time("slow.token.example", false).await;
}

/// KT-R213: the second way of KT-R211 gets only the time that the first one left.
#[tokio::test]
async fn both_ways_share_the_time() {
    ends_in_time("late.token.example", true).await;
}

/// `late`: the first request is refused after 5 seconds.
async fn ends_in_time(host: &str, late: bool) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    test_seam::serve(host, Url::parse(&address).unwrap());
    std::thread::spawn(move || {
        if late {
            let (mut stream, _) = listener.accept().unwrap();
            read_request(&stream);
            std::thread::sleep(Duration::from_secs(5));
            let _ = stream.write_all(
                b"HTTP/1.1 400 Bad Request\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
            );
        }
        let (mut stream, _) = listener.accept().unwrap();
        read_request(&stream);
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 60000\r\n\r\n");
        while stream.write_all(b" ").is_ok() {
            std::thread::sleep(Duration::from_millis(200));
        }
    });
    let vault = vault();
    save(&vault, "bank/token", SECRET, &client(host), None).unwrap();
    let start = Instant::now();
    let reason = sent(&session(&vault, "ada")).await.unwrap_err();
    assert!(reason.contains("doesn't answer now"), "{reason}");
    assert!((9..14).contains(&start.elapsed().as_secs()));
}

/// KT-R214, KT-R215.
#[test]
fn only_a_usable_bearer_token_is_accepted() {
    let life = |answer: serde_json::Value| {
        usable_token(answer.to_string().as_bytes()).map(|(token, life)| {
            assert!(token.expose_secret().len() >= 16);
            life.as_secs()
        })
    };
    let with = |name: &str, value: serde_json::Value| {
        let mut answer = json!({ "access_token": TOKEN });
        answer[name] = value;
        life(answer)
    };
    for (kind, usable) in [
        (json!("Bearer"), true),
        (json!("BEARER"), true),
        (json!(null), true),
        (json!("mac"), false),
        (json!(1), false),
    ] {
        assert_eq!(with("token_type", kind.clone()).is_some(), usable, "{kind}");
    }
    for (token, usable) in [
        ("a".repeat(15), false),
        ("a".repeat(16), true),
        ("a".repeat(16_384), true),
        ("a".repeat(16_385), false),
        ("a token with spaces".into(), false),
        ("a-token-with-é-in-it".into(), false),
        ("a-token-with\r\nX: y".into(), false),
    ] {
        let found = with("access_token", json!(token)).is_some();
        assert_eq!(found, usable, "{token:.20}");
    }
    for (expires_in, seconds) in [
        (json!(3600), 3600),
        (json!("3600"), 3600),
        (json!(1), 1),
        (json!(90_000), 86_400),
        (json!(0), 300),
        (json!(-5), 300),
        (json!(1.5), 300),
        (json!("soon"), 300),
        (json!(null), 300),
    ] {
        let found = with("expires_in", expires_in.clone());
        assert_eq!(found, Some(seconds), "{expires_in}");
    }
    assert!(usable_token(b"").is_none());
    assert!(usable_token(b"access_token=aaaaaaaaaaaaaaaaaaaa").is_none());
    assert!(life(json!([TOKEN])).is_none());
}

fn a_key(name: &str) -> TokenKey {
    TokenKey {
        scope: "org",
        owner: ORG_OWNER_USER_ID.into(),
        name: name.into(),
        nonce: vec![1],
    }
}

fn fetched(value: &str, life: u64, sent: Instant) -> Fetched {
    Fetched {
        token: SecretString::new(value.into()),
        made_with: vec![SecretString::new(SECRET.into())],
        life: Duration::from_secs(life),
        sent,
        used_form: false,
    }
}

const fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// KT-R215.
#[test]
fn a_token_is_renewed_before_it_ends() {
    let start = Instant::now();
    for (life, still, renews) in [(3600, 3479, 3480), (400, 299, 300), (40, 29, 30)] {
        let store = TokenStore::default();
        let key = a_key("bank/token");
        assert!(matches!(store.claim(&key, start), Claim::Ask { .. }));
        // The answer took 5 seconds: the life counts from the request.
        store
            .settle(&key, Ok(fetched(TOKEN, life, start)), start + secs(5))
            .unwrap();
        assert!(matches!(
            store.claim(&key, start + secs(still)),
            Claim::Ready(Ok(_))
        ));
        assert!(matches!(
            store.claim(&key, start + secs(renews)),
            Claim::Ask { .. }
        ));
    }
}

/// KT-R216.
#[tokio::test]
async fn a_token_belongs_to_one_save_of_one_row() {
    let host = "rows.token.example";
    let tokens: Vec<_> = ('a'..='f')
        .map(|letter| token(&letter.to_string().repeat(20)))
        .collect();
    let server = TokenServer::start(host, tokens);
    let vault = vault();
    let auth = client(host);
    let bearer = |letter: &str| format!("Bearer {}", letter.repeat(20));

    // The company's token serves everyone.
    save(&vault, "bank/token", "company", &auth, None).unwrap();
    let (ada, bob) = (session(&vault, "ada"), session(&vault, "bob"));
    assert_eq!(sent(&ada).await.unwrap(), bearer("a"));
    assert_eq!(sent(&bob).await.unwrap(), bearer("a"));

    // A person's own secret comes before it, and serves nobody else.
    save(&vault, "bank/token", "ada's", &auth, Some("ada")).unwrap();
    assert_eq!(sent(&ada).await.unwrap(), bearer("b"));
    assert_eq!(sent(&bob).await.unwrap(), bearer("a"));
    save(&vault, "bank/token", "bob's", &auth, Some("bob")).unwrap();
    assert_eq!(sent(&bob).await.unwrap(), bearer("c"));
    assert_eq!(sent(&ada).await.unwrap(), bearer("b"));

    // Two saves of the same value within a second are two secrets.
    save(&vault, "bank/token", "ada's", &auth, Some("ada")).unwrap();
    assert_eq!(sent(&ada).await.unwrap(), bearer("d"));
    let logins: Vec<_> = server
        .asked()
        .iter()
        .map(|asked| asked.login.clone().unwrap())
        .collect();
    assert!(logins[1].ends_with("ada%27s") && logins[2].ends_with("bob%27s"));

    // After a delete the company's is used again.
    vault
        .delete_secret_at(SecretScope::User, "ada", "bank/token")
        .unwrap();
    assert_eq!(sent(&ada).await.unwrap(), bearer("a"));
    assert_eq!(server.asked().len(), 4);
}

/// KT-R217: several calls share one request, and one that goes away doesn't stop it.
#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the held lock is what keeps the server from answering
async fn a_cancelled_caller_does_not_stop_the_request() {
    let host = "shared.token.example";
    let server = TokenServer::start(host, vec![token(TOKEN)]);
    let vault = vault();
    save(&vault, "bank/token", SECRET, &client(host), None).unwrap();
    let held = server.hold.lock().unwrap();
    let call = |who: &str| {
        let gate = session(&vault, who);
        tokio::spawn(async move { sent(&gate).await })
    };
    let first = call("ada");
    server.wait_for_request();
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    let others = [call("ada"), call("bob"), call("eve")];
    tokio::time::sleep(Duration::from_millis(100)).await;
    drop(held);
    for other in others {
        assert_eq!(other.await.unwrap().unwrap(), format!("Bearer {TOKEN}"));
    }
    assert_eq!(server.asked().len(), 1);
}

/// KT-R218: a save, a delete and a person's own new secret during the request.
#[tokio::test(flavor = "multi_thread")]
async fn a_save_during_a_token_request_wins() {
    for (nth, change) in ["save", "delete", "own"].into_iter().enumerate() {
        let host = format!("race-{nth}.token.example");
        let server = TokenServer::start(&host, vec![token(TOKEN), token(TOKEN_2)]);
        let vault = vault();
        let auth = client(&host);
        save(&vault, "bank/token", SECRET, &auth, None).unwrap();
        let gate = session(&vault, "ada");
        let held = server.hold.lock().unwrap();
        let call = tokio::spawn({
            let gate = gate.clone();
            async move { sent(&gate).await }
        });
        server.wait_for_request();
        match change {
            "save" => save(&vault, "bank/token", "new", &auth, None).unwrap(),
            "own" => save(&vault, "bank/token", "own", &auth, Some("ada")).unwrap(),
            _ => {
                vault.delete_secret("bank/token").unwrap();
            }
        }
        drop(held);
        assert_eq!(
            call.await.unwrap().unwrap_err(),
            "The secret was changed. Send the request again: bank/token",
            "{change}"
        );
        if change != "delete" {
            assert_eq!(sent(&gate).await.unwrap(), format!("Bearer {TOKEN_2}"));
        }
    }
}

/// KT-R219.
#[test]
fn the_token_store_is_bounded_and_prints_nothing() {
    let store = TokenStore::default();
    let now = Instant::now();
    let busy = a_key("busy");
    assert!(matches!(store.claim(&busy, now), Claim::Ask { .. }));
    for nth in 0..MAX_KEPT + 10 {
        let key = a_key(&format!("secret-{nth}"));
        assert!(matches!(store.claim(&key, now), Claim::Ask { .. }));
        store
            .settle(&key, Ok(fetched(TOKEN, 3600, now)), now)
            .unwrap();
        // Used again and again, so it stays.
        store.claim(&a_key("secret-0"), now);
    }
    assert_eq!(store.kept().entries.len(), MAX_KEPT);
    let has = |name: &str| store.kept().entries.contains_key(&a_key(name));
    assert!(has("busy") && has("secret-0") && has("secret-1009"));
    assert!(!has("secret-1") && !has("secret-11"));

    let Claim::Ready(Ok(token)) = store.claim(&a_key("secret-0"), now) else {
        panic!("no token")
    };
    let printed = format!("{store:?} {token:?}");
    assert!(
        !printed.contains(TOKEN) && !printed.contains(SECRET),
        "{printed}"
    );
}

/// KT-R219: a token request is a use of the secret, and a token that is used again isn't.
#[tokio::test]
async fn a_token_request_is_recorded_once_without_a_value() {
    let host = "audit.token.example";
    let _server = TokenServer::start(host, vec![token(TOKEN)]);
    let vault = vault();
    save(&vault, "bank/token", SECRET, &client(host), None).unwrap();
    let provider =
        VaultSecretProvider::new(vault.clone()).with_audit(vault.store.clone(), "s-1".into());
    for _ in 0..3 {
        let wait = provider.token("bank/token", &|_| Ok(())).unwrap();
        wait.await.unwrap();
    }
    let used = vault.get_metadata("bank/token").unwrap().last_used_at;
    assert!(used.is_some());
    let connection = vault.store.connection.lock().unwrap();
    let mut events = connection
        .prepare("SELECT payload FROM workflow_outbox")
        .unwrap();
    let events: Vec<String> = events
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(events.len(), 1, "{events:?}");
    assert!(events[0].contains("vam.v1.secret.accessed"));
    assert!(events[0].contains("token_request") && events[0].contains("bank/token"));
    assert!(!events[0].contains(TOKEN) && !events[0].contains(SECRET));
}

/// KT-R221.
#[test]
fn a_pause_ends_by_time_or_by_a_save() {
    let refusal = |status| Refusal { status, code: None };
    let now = Instant::now();
    for (why, pause) in [
        (NoToken::Client(refusal(401)), 60),
        (NoToken::Google(refusal(400)), 60),
        (NoToken::Scopes, 60),
        (NoToken::Address(refusal(404)), 60),
        (NoToken::Busy, 60),
        (NoToken::NoAnswer, 10),
        (NoToken::NotPublic, 10),
        (NoToken::Unusable, 10),
    ] {
        let store = TokenStore::default();
        let key = a_key("bank/token");
        assert!(matches!(store.claim(&key, now), Claim::Ask { .. }));
        assert!(store.settle(&key, Err(why), now).is_err());
        let paused = |after: Duration| matches!(store.claim(&key, now + after), Claim::Ready(Err(told)) if told == why);
        assert!(paused(secs(0)) && paused(secs(pause - 1)), "{why:?}");
        assert!(!paused(secs(pause)), "{why:?}");
    }

    let store = TokenStore::default();
    let key = a_key("bank/token");
    store.claim(&key, now);
    let _ = store.settle(&key, Err(NoToken::Scopes), now);
    store.forget(SecretScope::User, "ada", "bank/token");
    assert!(matches!(store.claim(&key, now), Claim::Ready(Err(_))));
    store.forget(SecretScope::Org, ORG_OWNER_USER_ID, "bank/token");
    assert!(matches!(store.claim(&key, now), Claim::Ask { .. }));
}

/// KT-R221 on the way of a request: no new token request while the pause lasts.
#[tokio::test]
async fn a_refused_secret_asks_once_until_it_is_saved_again() {
    let host = "pause.token.example";
    let no = || refusal("401 Unauthorized", "invalid_client");
    let server = TokenServer::start(host, vec![no(), no(), token(TOKEN)]);
    let vault = vault();
    save(&vault, "bank/token", SECRET, &client(host), None).unwrap();
    let gate = session(&vault, "ada");
    let first = sent(&gate).await.unwrap_err();
    assert!(first.contains("(invalid_client)"), "{first}");
    assert_eq!(sent(&gate).await.unwrap_err(), first);
    assert_eq!(server.asked().len(), 2);
    save(&vault, "bank/token", SECRET, &client(host), None).unwrap();
    assert_eq!(sent(&gate).await.unwrap(), format!("Bearer {TOKEN}"));
}

/// KT-R222.
#[tokio::test]
async fn a_401_drops_an_older_token_and_never_repeats_the_call() {
    let now = Instant::now();
    let store = TokenStore::default();
    let key = a_key("bank/token");
    store.claim(&key, now);
    let token_1 = store
        .settle(&key, Ok(fetched(TOKEN, 3600, now)), now)
        .unwrap();
    store.refused(&token_1, now + secs(59));
    assert!(matches!(
        store.claim(&key, now + secs(59)),
        Claim::Ready(Ok(_))
    ));
    store.refused(&token_1, now + secs(60));
    assert!(matches!(
        store.claim(&key, now + secs(60)),
        Claim::Ask { .. }
    ));
    // A late 401 for the old token says nothing about the new one.
    let later = now + secs(61);
    store
        .settle(&key, Ok(fetched(TOKEN_2, 3600, later)), later)
        .unwrap();
    store.refused(&token_1, later + secs(100));
    assert!(matches!(
        store.claim(&key, later + secs(100)),
        Claim::Ready(Ok(_))
    ));

    // On the way of a request: a young token stays, and only a 401 counts.
    let host = "unauthorized.token.example";
    let server = TokenServer::start(host, vec![token(TOKEN), token(TOKEN_2)]);
    let vault = vault();
    save(&vault, "bank/token", SECRET, &client(host), None).unwrap();
    let gate = session(&vault, "ada");
    let age = |by: Duration| {
        for entry in vault.tokens.kept().entries.values_mut() {
            if let State::Have { got, .. } = &mut entry.state {
                *got -= by;
            }
        }
    };
    send(&gate).await.unwrap().token.unwrap().answered(401);
    assert_eq!(sent(&gate).await.unwrap(), format!("Bearer {TOKEN}"));
    age(secs(60));
    send(&gate).await.unwrap().token.unwrap().answered(403);
    assert_eq!(sent(&gate).await.unwrap(), format!("Bearer {TOKEN}"));
    send(&gate).await.unwrap().token.unwrap().answered(401);
    assert_eq!(sent(&gate).await.unwrap(), format!("Bearer {TOKEN_2}"));
    assert_eq!(server.asked().len(), 2);
}
