use super::*;
use crate::broker::{map_http_method, outbound_request, BrokerGate};
use crate::gate::{EgressGate, HostResolver};
use crate::policy::ActivePolicyContainer;
use crate::secrets::{InMemorySecretProvider, SecretRow};
use std::time::Duration;
use vam_spec::v1::{NetworkPolicy, NetworkPolicySnapshot};

pub(crate) const STAND_IN: &str = "vamsec_aws";

/// Signed by Amazon's own library: `testdata/make_aws_signatures.py`.
const KNOWN: &str = include_str!("../testdata/aws_signatures.json");
pub(crate) const SECRET: &str = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY";

fn aws(service: &str) -> SecretAuth {
    SecretAuth::Aws {
        access_key_id: "AKIAIOSFODNN7EXAMPLE".into(),
        region: "eu-west-1".into(),
        service: service.into(),
    }
}

fn request(url: &str, headers: &[(&str, &str)]) -> EgressRequest {
    EgressRequest {
        method: "GET".into(),
        url: url.into(),
        headers: headers
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
        body: Vec::new(),
    }
}

/// `20260102T030405Z`
fn now() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_767_323_045)
}

fn sign(request: &mut EgressRequest) -> Result<String, String> {
    sign_aws(request, &[], &aws("s3"), SECRET, now()).map_err(|err| err.to_string())
}

struct Fixed;

impl HostResolver for Fixed {
    fn lookup(&self, _: &str, port: u16) -> std::io::Result<Vec<std::net::SocketAddr>> {
        Ok(vec![([93, 184, 216, 34], port).into()])
    }
}

/// The gate of a session with one AWS key for `host`, whose stand-in is [`STAND_IN`].
pub(crate) fn signing_gate(host: &str, service: &str) -> BrokerGate {
    let policy = NetworkPolicy {
        allowed_domains: vec!["*".into()],
        allowed_ports: vec![vam_spec::v1::AllowedPortRange {
            from_port: 443,
            to_port: 8443,
            protocol: "tcp".into(),
        }],
        ..Default::default()
    };
    let snapshot = NetworkPolicySnapshot {
        policy: Some(policy),
        ..Default::default()
    };
    let provider = InMemorySecretProvider::new();
    let row = SecretRow {
        auth: Some(aws(service)),
        allowed_destinations: vec![host.into()],
    };
    provider.insert_row("aws", SECRET, row);
    let binding = SecretBinding {
        binding_id: "aws".into(),
        placeholder: STAND_IN.into(),
        secret_ref: "aws".into(),
        allowed_destinations: vec![host.into()],
        inject_at: None,
    };
    BrokerGate::new(
        Arc::new(ActivePolicyContainer::new(snapshot)),
        Arc::new(provider),
        Arc::new(Mutex::new(vec![binding])),
    )
    .with_resolver(Arc::new(Fixed))
}

/// Works out the signature of a request as it left, and compares it with the one it carries.
pub(crate) fn assert_signed(
    service: &str,
    method: &str,
    url: &str,
    lines: &[(String, String)],
    body: &[u8],
) {
    let all = |wanted: &str| -> Vec<&str> {
        let same = |(name, _): &&(String, String)| name.eq_ignore_ascii_case(wanted);
        let lines = lines.iter().filter(same);
        lines.map(|(_, value)| value.as_str()).collect()
    };
    let [carried] = all("authorization")[..] else {
        panic!("not one Authorization: {lines:?}");
    };
    let [date] = all("x-amz-date")[..] else {
        panic!("not one date: {lines:?}");
    };
    let number = |range: std::ops::Range<usize>| date[range].parse::<u8>().unwrap();
    let time = time::Date::from_calendar_date(
        date[..4].parse().unwrap(),
        number(4..6).try_into().unwrap(),
        number(6..8),
    )
    .and_then(|day| day.with_hms(number(9..11), number(11..13), number(13..15)))
    .unwrap()
    .assume_utc();
    let age = SystemTime::now()
        .duration_since(time.into())
        .unwrap_or_default();
    assert!(age < Duration::from_secs(60), "{date}");
    assert!(all("x-amz-security-token").is_empty());

    let mut again = EgressRequest {
        method: method.into(),
        url: url.into(),
        headers: lines.iter().cloned().collect(),
        body: body.to_vec(),
    };
    again.headers.retain(|name, _| is_signed(name));
    let hash = again.headers["x-amz-content-sha256"].clone();
    sign_aws(&mut again, &[], &aws(service), SECRET, time.into()).unwrap();
    assert_eq!(again.url, url);
    assert_eq!(again.headers["x-amz-content-sha256"], hash);
    assert_eq!(again.headers["Authorization"], carried);
}

/// KT-R310, KT-R311 and KT-R313, for the way out through the port-54 broker. The other one is
/// `what_leaves_the_proxy_is_what_was_signed` in `proxy::mitm_tests`.
#[tokio::test]
async fn what_leaves_is_what_was_signed() {
    const HOST: &str = "files.example";
    for service in ["s3", "dynamodb"] {
        let gate = signing_gate(HOST, service);
        for body in ["", "h\u{e9}llo"] {
            let mut request = request(
                "https://ada:pw@files.example:8443//a b/../c+d?z=1&a=x y+z&acl",
                &[
                    ("AUTHORIZATION", STAND_IN),
                    ("Host", "evil.example"),
                    ("X-Amz-Date", "20000101T000000Z"),
                    ("Content-Type", "text/plain; a=\"b  c\""),
                    ("x-amz-meta-a", " 1  2 "),
                    ("X-Other", "\u{e9}"),
                ],
            );
            request.method = "put".into();
            request.body = body.into();
            let prepared = gate.prepare_request(request).await.unwrap();
            assert_eq!(prepared.single_headers, ["Authorization"]);
            let EgressRequest {
                method,
                url,
                headers,
                body: sent_body,
            } = prepared.request;
            let leaves = outbound_request(
                &reqwest::Client::new(),
                map_http_method(&method).unwrap(),
                reqwest::Url::parse(&url).unwrap(),
                headers,
                sent_body,
            )
            .build()
            .unwrap();
            let text = |value: &reqwest::header::HeaderValue| {
                String::from_utf8(value.as_bytes().to_vec()).unwrap()
            };
            let mut lines: Vec<_> = leaves
                .headers()
                .iter()
                .map(|(name, value)| (name.to_string(), text(value)))
                .collect();
            // The HTTP client writes `Host` from the address.
            assert!(!leaves.headers().contains_key("host"));
            lines.push(("host".into(), "files.example:8443".into()));
            let url = leaves.url().as_str();
            assert_eq!(url, "https://files.example:8443//c%2Bd?z=1&a=x%20y%20z&acl");
            let sent_body = leaves.body().and_then(|body| body.as_bytes());
            assert_eq!(sent_body.unwrap_or_default(), body.as_bytes());
            assert_signed(
                service,
                leaves.method().as_str(),
                url,
                &lines,
                body.as_bytes(),
            );
        }
    }

    // A key in two letter cases, and a stand-in in the wrong place (KT-R315).
    let gate = signing_gate(HOST, "s3");
    let twice = [
        ("authorization", STAND_IN),
        ("x-amz-a", "1"),
        ("X-Amz-A", "2"),
    ];
    let elsewhere = format!("AWS4-HMAC-SHA256 Credential={STAND_IN}/20260101/eu-west-1/s3/aws4_request, SignedHeaders=host, Signature=00");
    let as_library = [("Authorization", elsewhere.as_str())];
    let link = format!("https://{HOST}/a?X-Amz-Credential={STAND_IN}%2F20260101");
    let plain = format!("https://{HOST}/a");
    for (url, headers, says) in [
        (&plain, &twice[..], "comes twice"),
        (&plain, &as_library[..], "`Authorization: vamsec_aws` alone"),
        (&link, &[], "`Authorization: vamsec_aws` alone"),
        (&plain, &[("X-Key", STAND_IN)], "VAM signs it"),
        (
            &plain,
            &[("Authorization", "Bearer vamsec_aws")],
            "VAM signs it",
        ),
    ] {
        let refusal = gate.prepare_request(request(url, headers)).await;
        let refusal = refusal.unwrap_err().to_string();
        assert!(refusal.contains(says), "{refusal}");
        assert!(refusal.len() < 200, "{refusal}");
    }
}

/// KT-R317, through the gate of a session.
#[tokio::test]
async fn an_answer_loses_the_key_and_the_signature() {
    let gate = signing_gate("files.example", "s3");
    let sent = gate
        .prepare_request(request(
            "https://files.example/",
            &[("Authorization", STAND_IN)],
        ))
        .await
        .unwrap();
    let line = &sent.request.headers["Authorization"];
    let (before, signature) = line.split_once("Signature=").unwrap();
    let answer = EgressResponse {
        status_code: 403,
        headers: HashMap::from([("X-Echo".into(), line.clone())]),
        body: format!("<a>{signature}</a><b>{SECRET}</b>").into(),
        error: None,
    };
    let answer = gate.finish(answer).await.unwrap();
    assert_eq!(
        answer.headers["X-Echo"],
        format!("{before}Signature={STAND_IN}")
    );
    let body = String::from_utf8(answer.body).unwrap();
    assert_eq!(body, format!("<a>{STAND_IN}</a><b>{STAND_IN}</b>"));
}

/// KT-R310.
#[test]
fn the_signature_replaces_every_authorization_header() {
    let mut request = request(
        "https://ada:pw@f.example/a",
        &[
            ("authorization", STAND_IN),
            ("AUTHORIZATION", "Bearer other"),
            ("Authorization", "Basic YTpi"),
        ],
    );
    let signature = sign(&mut request).unwrap();
    assert_eq!(request.url, "https://f.example/a");
    let sent: Vec<_> = request
        .headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("authorization"))
        .collect();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].1.starts_with("AWS4-HMAC-SHA256 "), "{sent:?}");
    assert!(sent[0].1.ends_with(&signature), "{sent:?}");
}

/// KT-R318: not in a log line, nor in what a value or an error shows of itself.
#[tokio::test]
async fn signing_prints_nothing() {
    let gate = signing_gate("files.example", "s3");
    let ask = |headers: &[(&str, &str)]| request("https://files.example/quiet", headers);
    let sent = gate
        .prepare_request(ask(&[("Authorization", STAND_IN)]))
        .await
        .unwrap();
    let line = &sent.request.headers["Authorization"];
    let (_, signature) = line.split_once("Signature=").unwrap();
    let refusal = gate
        .prepare_request(ask(&[("Authorization", STAND_IN), ("x-amz-a", "\u{e9}")]))
        .await
        .unwrap_err();
    let memory = SignatureMemory::default();
    memory.remember("aws", signature.to_string());

    let mut printed = crate::broker::trace_capture::lines();
    assert!(printed.iter().any(|line| line.contains("/quiet")));
    printed.extend([
        format!("{memory:?}"),
        format!("{refusal:?} {refusal}"),
        format!("{:?}", aws("s3")),
    ]);
    for text in printed {
        for hidden in [SECRET, signature, "AWS4-HMAC-SHA256\n", "x-amz-date:"] {
            assert!(!text.contains(hidden), "{text}");
        }
    }
}

/// KT-R317: a guest can't push a signature out of memory while its answer is on its way.
#[tokio::test]
async fn an_answer_on_its_way_loses_its_signature_whatever_is_signed_meanwhile() {
    let gate = signing_gate("files.example", "s3");
    let ask = |path: usize| {
        request(
            &format!("https://files.example/{path}"),
            &[("Authorization", STAND_IN)],
        )
    };
    let first = gate.prepare_request(ask(0)).await.unwrap();
    for path in 1..40 {
        gate.prepare_request(ask(path)).await.unwrap();
    }
    let (_, signature) = first.request.headers["Authorization"]
        .split_once("Signature=")
        .unwrap();
    let answer = EgressResponse {
        status_code: 200,
        body: signature.into(),
        ..Default::default()
    };
    let answer = gate.finish(answer).await.unwrap();
    assert_eq!(answer.body, STAND_IN.as_bytes());
}

/// KT-R311.
#[test]
fn known_requests_give_the_known_signatures() {
    let known: serde_json::Value = serde_json::from_str(KNOWN).unwrap();
    let cases = known["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 5);
    for case in cases {
        let text = |name: &str| case[name].as_str().unwrap().to_string();
        let name = text("name");
        let auth = SecretAuth::Aws {
            access_key_id: known["accessKeyId"].as_str().unwrap().into(),
            region: text("region"),
            service: text("service"),
        };
        let mut request = EgressRequest {
            method: text("method"),
            url: text("url"),
            headers: serde_json::from_value(case["headers"].clone()).unwrap(),
            body: text("body").into_bytes(),
        };
        let time = UNIX_EPOCH + Duration::from_secs(case["time"].as_u64().unwrap());
        let secret = known["secret"].as_str().unwrap();
        let signature = sign_aws(&mut request, &[], &auth, secret, time).unwrap();
        assert_eq!(request.url, text("sent_url"), "{name}");
        assert_eq!(
            request.headers["Authorization"],
            text("authorization"),
            "{name}"
        );
        assert!(request.headers["Authorization"].ends_with(&format!("Signature={signature}")));
    }
}

/// KT-R312.
#[test]
fn paths_and_queries_are_signed_as_aws_reads_them() {
    for (sent_by_agent, leaves, signed_for_others) in [
        ("", "/", "/"),
        ("/", "/", "/"),
        ("/a b", "/a%20b", "/a%2520b"),
        ("/a+b:c", "/a%2Bb%3Ac", "/a%252Bb%253Ac"),
        ("/a%2fb", "/a%2Fb", "/a%252Fb"),
        ("/ü~-_.", "/%C3%BC~-_.", "/%25C3%25BC~-_."),
        ("//a///b//", "//a///b//", "/a/b/"),
        ("/a/./b/../c", "/a/c", "/a/c"),
        ("/a/%2e%2E/c", "/c", "/c"),
        (
            "/%252e%252e/50%",
            "/%252e%252e/50%25",
            "/%25252e%25252e/50%2525",
        ),
    ] {
        let mut request = request(&format!("https://files.example{sent_by_agent}"), &[]);
        sign(&mut request).unwrap();
        assert_eq!(request.url, format!("https://files.example{leaves}"));
        assert_eq!(encoded_again(leaves), signed_for_others);
        // A client reads the address again and doesn't change it.
        let again = reqwest::Url::parse(&request.url).unwrap();
        assert_eq!(again.as_str(), request.url);
    }
    for (query, sent, sorted) in [
        ("", "", ""),
        ("b=2&a=1", "b=2&a=1", "a=1&b=2"),
        ("a=b+c%2Bd e", "a=b%20c%2Bd%20e", "a=b%20c%2Bd%20e"),
        ("acl", "acl", "acl="),
        ("a=&a", "a=&a", "a=&a="),
        ("a=2&a=1&a=10", "a=2&a=1&a=10", "a=1&a=10&a=2"),
        ("a-b=1&a=2", "a-b=1&a=2", "a=2&a-b=1"),
        ("k=x=y/ü", "k=x%3Dy%2F%C3%BC", "k=x%3Dy%2F%C3%BC"),
        ("a=1&&b=2&", "a=1&b=2", "a=1&b=2"),
    ] {
        let read = Query::of(query);
        assert_eq!((read.sent(), read.sorted()), (sent.into(), sorted.into()));
    }
    // A query that goes on after the path, and a name and a password in the address.
    let mut request = request("https://ada:pw@files.example:8443/a?b=c#top", &[]);
    sign(&mut request).unwrap();
    assert_eq!(request.url, "https://files.example:8443/a?b=c");
    assert_eq!(request.headers["Host"], "files.example:8443");
}

/// KT-R313.
#[test]
fn the_agents_date_host_and_session_token_are_not_used() {
    let mut own = request(
        "https://files.example/a",
        &[
            ("HOST", "evil.example"),
            ("X-Amz-Date", "20000101T000000Z"),
            ("X-Amz-Security-Token", "from the agent"),
            ("X-Amz-Content-Sha256", "UNSIGNED-PAYLOAD"),
            ("Accept", "*/*"),
        ],
    );
    let mut plain = request("https://files.example/a", &[("Accept", "*/*")]);
    assert_eq!(sign(&mut own), sign(&mut plain));
    assert_eq!(own, plain);
    assert_eq!(own.headers["Host"], "files.example");
    assert_eq!(own.headers["x-amz-date"], "20260102T030405Z");
    let names = "SignedHeaders=host;x-amz-content-sha256;x-amz-date, ";
    assert!(own.headers["Authorization"].contains(names));
    assert_eq!(own.headers.len(), 5);
}

/// KT-R313, for one map of headers. Both ways out: `what_leaves_is_what_was_signed` and
/// `what_leaves_the_proxy_is_what_was_signed`.
#[test]
fn a_repeated_signed_header_is_refused() {
    for name in ["content-type", "x-amz-meta-a", "host", "x-amz-date"] {
        let upper = name.to_uppercase();
        let refusal = sign(&mut request(
            "https://f.example/",
            &[(name, "a"), (&upper, "b")],
        ));
        let refusal = refusal.unwrap_err();
        assert!(
            refusal
                .to_lowercase()
                .contains(&format!("`{name}` comes twice")),
            "{refusal}"
        );
        for value in ["é", "a\tb", "a\u{7f}"] {
            let refusal = sign(&mut request("https://f.example/", &[(name, value)])).unwrap_err();
            assert!(
                refusal.contains(name) && !refusal.contains(value),
                "{refusal}"
            );
        }
    }
    let name = format!("x-amz-é{}", "a".repeat(300));
    let refusal = sign(&mut request("https://f.example/", &[(&name, "a")])).unwrap_err();
    assert!(refusal.len() < 200, "{refusal}");
    // Headers that aren't signed may be anything.
    let others = [("X-Other", "é"), ("x-other", "b"), ("x-amz", "ü")];
    assert!(sign(&mut request("https://f.example/", &others)).is_ok());
}

/// KT-R314.
#[test]
fn the_body_is_always_hashed_and_pieces_are_refused() {
    let hello = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
    let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    for service in ["s3", "dynamodb"] {
        for (body, hash) in [("hello", hello), ("", empty)] {
            let mut request = request(
                "https://f.example/",
                &[("X-Amz-Content-SHA256", "UNSIGNED-PAYLOAD")],
            );
            request.body = body.into();
            sign_aws(&mut request, &[], &aws(service), SECRET, now()).unwrap();
            assert_eq!(request.headers["x-amz-content-sha256"], hash);
            assert_eq!(request.headers.len(), 4);
        }
        for pieces in ["STREAMING-AWS4-HMAC-SHA256-PAYLOAD", " streaming-unsigned"] {
            let mut request = request("https://f.example/", &[("X-Amz-Content-SHA256", pieces)]);
            let refusal = sign_aws(&mut request, &[], &aws(service), SECRET, now());
            assert!(refusal.unwrap_err().to_string().contains("plain file"));
            assert!(!request.headers.contains_key("Authorization"));
        }
    }
}

/// KT-R317.
#[test]
fn earlier_signatures_are_removed_too() {
    let memory = SignatureMemory::default();
    let signatures: Vec<String> = (0..33u8).map(|n| sha256_hex(&[n])).collect();
    for signature in &signatures {
        memory.remember("aws", signature.clone());
    }
    let binding = |name: &str| SecretBinding {
        secret_ref: name.into(),
        placeholder: format!("vamsec_{name}"),
        ..Default::default()
    };
    let mut response = EgressResponse {
        status_code: 403,
        headers: HashMap::from([("X-Echo".into(), format!("a {} b", signatures[32]))]),
        body: signatures.join("\n").into_bytes(),
        error: None,
    };
    memory.scrub(&mut response, &[binding("other"), binding("aws")]);
    assert_eq!(response.headers["X-Echo"], "a vamsec_aws b");
    let body = String::from_utf8(response.body).unwrap();
    // The 33rd before last is forgotten.
    assert_eq!(
        body,
        format!("{}{}", signatures[0], "\nvamsec_aws".repeat(32))
    );
    // One that is still on its way is kept, whatever is signed meanwhile.
    let on_its_way = memory.remember("aws", "f".repeat(64));
    for signature in &signatures {
        memory.remember("aws", signature.clone());
    }
    let knows_it = || {
        let redactor = memory.redactor("aws", "***").unwrap();
        redactor.redact_str(&"f".repeat(64)) == "***"
    };
    assert!(knows_it());
    drop(on_its_way);
    memory.remember("aws", signatures[0].clone());
    assert!(!knows_it());
    let encoded: String = signatures[5].bytes().map(|b| format!("{b:02x}")).collect();
    let redactor = memory.redactor("aws", "***").unwrap();
    assert_eq!(redactor.redact_str(&encoded), "***");
    assert!(memory.redactor("other", "***").is_none());
    assert_eq!(format!("{memory:?}"), "SignatureMemory { .. }");
}
