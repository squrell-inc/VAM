//! `vam marketplace add --private` and `vam marketplace key` against a mock node: where the access
//! key comes from, and which node is sent one.

use std::process::{Command, Output, Stdio};

use httpmock::{Method, Mock, MockServer};
use vam_cli::client::Client;
use vam_cli::cmd::marketplace::access_key;
use vam_cli::cmd::passwd::Prompter;
use vam_cli::config::ResolvedConfig;

const KEY: &str = "github_pat_madeUpForThisTest1";

struct Typed(&'static str, Vec<String>);

impl Prompter for Typed {
    fn ask(&mut self, label: &str, flag: &str) -> anyhow::Result<String> {
        self.1.push(format!("{label}{flag}"));
        Ok(self.0.to_string())
    }
}

/// `vam marketplace <args>` with no terminal, and the key in `REPO_KEY`.
fn vam(server: &MockServer, args: &[&str]) -> Output {
    let home = tempfile::tempdir().unwrap();
    Command::new(env!("CARGO_BIN_EXE_vam"))
        .args(["--host", &server.base_url(), "--token", "vam_st_login"])
        .arg("marketplace")
        .args(args)
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path())
        .env("REPO_KEY", KEY)
        .env("EMPTY_KEY", "")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn text(out: &Output) -> String {
    let all = [out.stdout.as_slice(), out.stderr.as_slice()].concat();
    String::from_utf8_lossy(&all).into_owned()
}

fn node<'a>(server: &'a MockServer, private_allowed: &str) -> Mock<'a> {
    let body = format!(r#"{{"gitAvailable":true{private_allowed},"marketplaces":[]}}"#);
    server.mock(|when, then| {
        when.method(Method::GET).path("/v1/marketplaces");
        then.status(200).body(body);
    })
}

/// Every request that would change something.
fn changes<'a>(server: &'a MockServer, method: Method, path: &str, body: &str) -> Mock<'a> {
    server.mock(|when, then| {
        when.method(method).path(path).body_includes(body);
        then.status(200).body(r#"{"id":"m-1","private":true}"#);
    })
}

const ADD: [&str; 4] = [
    "add",
    "https://github.com/acme-example/agents",
    "--publisher-domain",
    "agents.acme.example",
];

#[test]
fn the_key_is_typed_hidden_or_read_from_a_variable() {
    let server = MockServer::start();
    node(&server, r#","privateAllowed":true"#);
    let sent = format!(r#""accessKey":"{KEY}""#);
    let post = changes(&server, Method::POST, "/v1/marketplaces", &sent);
    let put = changes(&server, Method::PUT, "/v1/marketplaces/m-1", &sent);
    let remove = changes(
        &server,
        Method::PUT,
        "/v1/marketplaces/m-1",
        r#"{"accessKey":""}"#,
    );

    // Typed: asked for once, at the prompt that hides it.
    let client = Client::new(&ResolvedConfig {
        host: server.base_url(),
        api_key: "vam_st_login".into(),
    })
    .unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut typed = Typed(KEY, Vec::new());
    let got = rt.block_on(access_key(&client, None, &mut typed)).unwrap();
    assert_eq!(got, KEY);
    assert_eq!(typed.1, ["Access key: --access-key-from-env <NAME>"]);
    // An empty key would remove the saved one, so it is refused here.
    let mut blank = Typed(" ", Vec::new());
    let err = rt
        .block_on(access_key(&client, None, &mut blank))
        .unwrap_err();
    assert!(err.to_string().contains("nothing was sent"), "{err}");

    // From a variable, which on `add` also means private.
    for args in [
        [ADD.as_slice(), &["--access-key-from-env", "REPO_KEY"]].concat(),
        [
            ADD.as_slice(),
            &["--private", "--access-key-from-env", "REPO_KEY"],
        ]
        .concat(),
        vec!["key", "m-1", "--access-key-from-env", "REPO_KEY"],
    ] {
        let out = vam(&server, &args);
        assert!(out.status.success(), "{args:?}: {}", text(&out));
        assert!(!text(&out).contains(KEY), "{args:?}: {}", text(&out));
    }
    assert_eq!((post.calls(), put.calls()), (2, 1));

    // No terminal and no variable: it stops and names the option. The same for a variable that
    // is not there or empty, which it names.
    for (args, named) in [
        (
            [ADD.as_slice(), &["--private"]].concat(),
            "--access-key-from-env",
        ),
        (vec!["key", "m-1"], "--access-key-from-env"),
        (
            vec!["key", "m-1", "--access-key-from-env", "UNSET_KEY"],
            "UNSET_KEY",
        ),
        (
            vec!["key", "m-1", "--access-key-from-env", "EMPTY_KEY"],
            "EMPTY_KEY",
        ),
        (
            vec![
                "key",
                "m-1",
                "--remove",
                "--access-key-from-env",
                "REPO_KEY",
            ],
            "--remove",
        ),
    ] {
        let out = vam(&server, &args);
        assert!(!out.status.success(), "{args:?}");
        assert!(text(&out).contains(named), "{args:?}: {}", text(&out));
    }
    assert_eq!((post.calls(), put.calls(), remove.calls()), (2, 1, 0));

    // The key where the variable's name belongs is refused, and not repeated.
    for not_a_name in [KEY, "ghp madeUpForThisTest1"] {
        let out = vam(
            &server,
            &["key", "m-1", "--access-key-from-env", not_a_name],
        );
        assert!(!out.status.success());
        assert!(text(&out).contains("name of a variable"), "{}", text(&out));
        assert!(!text(&out).contains(not_a_name), "{}", text(&out));
    }

    let out = vam(&server, &["key", "m-1", "--remove"]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(remove.calls(), 1);
}

#[test]
fn a_node_that_cannot_take_a_key_is_never_sent_one() {
    for (allowed, says) in [
        ("", "update vamd"),
        (
            r#","privateAllowed":false"#,
            "private marketplaces are off on this node",
        ),
    ] {
        let server = MockServer::start();
        let list = node(&server, allowed);
        let post = changes(&server, Method::POST, "/v1/marketplaces", "");
        let put = changes(&server, Method::PUT, "/v1/marketplaces/m-1", "");
        for args in [
            [ADD.as_slice(), &["--access-key-from-env", "REPO_KEY"]].concat(),
            vec!["key", "m-1", "--access-key-from-env", "REPO_KEY"],
            // The node is asked before the person is.
            vec!["key", "m-1"],
        ] {
            let out = vam(&server, &args);
            assert!(!out.status.success(), "{args:?}");
            assert!(text(&out).contains(says), "{args:?}: {}", text(&out));
        }
        assert_eq!((list.calls(), post.calls(), put.calls()), (3, 0, 0));
        // A public marketplace is added as before, without the extra read.
        assert!(vam(&server, &ADD).status.success());
        assert_eq!((list.calls(), post.calls()), (3, 1));
    }
}
