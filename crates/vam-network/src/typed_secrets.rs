//! Secrets with a key type (Bearer, Header, Basic, AWS, or a short-lived token): where their stand-in may stand in a request,
//! and the one header line that leaves in its place.
//!
//! Such secrets are settled before those whose name decides the place ([`crate::secrets`]), and
//! the two never see each other's text: `bank` and `bank/api` have stand-ins that begin the same.

use std::collections::HashMap;
use std::time::SystemTime;

use secrecy::ExposeSecret;
use vam_spec::secret_auth::SecretAuth;
use vam_spec::v1::{EgressRequest, SecretBinding};

use crate::aws_signing::{sign_aws, SignatureInUse, SignatureMemory};
use crate::error::VamNetworkError;
use crate::secrets::{check_destination, check_type_unchanged, SecretProvider, SecretToken};

/// The header line that carries `value`, as `auth` says, or `None` when the value itself is never
/// sent ([`SecretAuth::is_plain`]).
pub fn auth_header(auth: &SecretAuth, value: &str) -> Option<(String, String)> {
    let line = match auth {
        // For the token types `value` is the token.
        SecretAuth::Bearer
        | SecretAuth::ClientCredentials { .. }
        | SecretAuth::GoogleServiceAccount { .. } => format!("Bearer {value}"),
        SecretAuth::Header { prefix, .. } => format!("{prefix}{value}"),
        SecretAuth::Basic { username } => format!(
            "Basic {}",
            vam_security::secret_forms::basic_pair(username, value)
        ),
        SecretAuth::Aws { .. } => return None,
    };
    Some((auth.header_name().to_string(), line))
}

/// One secret with a key type whose stand-in is in the request, in its right place.
#[derive(Debug)]
struct Placement {
    binding: SecretBinding,
    auth: SecretAuth,
}

/// The secrets of a request, sorted by how their place is decided.
#[derive(Debug, Default)]
pub(crate) struct SortedSecrets {
    typed: Vec<Placement>,
    /// The bindings whose name decides the place.
    pub(crate) by_name: Vec<SecretBinding>,
}

type Headers = HashMap<String, String>;

/// How a text holds a stand-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Held {
    No,
    /// Only as the beginning of a longer one.
    InLonger,
    Whole,
}

fn held(text: &[u8], stand_in: &str) -> Held {
    let as_found = |at: usize| match text.get(at + stand_in.len()) {
        Some(b) if b.is_ascii_alphanumeric() || *b == b'_' => Held::InLonger,
        _ => Held::Whole,
    };
    let found = match std::str::from_utf8(text) {
        Ok(text) => text
            .match_indices(stand_in)
            .map(|(at, _)| as_found(at))
            .max(),
        Err(_) => text
            .windows(stand_in.len())
            .enumerate()
            .filter(|(_, window)| *window == stand_in.as_bytes())
            .map(|(at, _)| as_found(at))
            .max(),
    };
    found.unwrap_or(Held::No)
}

/// Every text of the request but the values of its headers, which are judged by name.
fn outside_headers<'a>(
    request: &'a EgressRequest,
    repeated: &'a [(String, String)],
) -> impl Iterator<Item = &'a [u8]> {
    let lines = repeated
        .iter()
        .flat_map(|(name, value)| [name.as_bytes(), value.as_bytes()]);
    [request.url.as_bytes(), request.body.as_slice()]
        .into_iter()
        .chain(request.headers.keys().map(String::as_bytes))
        .chain(lines)
}

fn refused(reason: String) -> VamNetworkError {
    VamNetworkError::EgressForbidden { reason }
}

/// The refusal of KT-R111. The proxy cuts a refusal at 200 characters, so the header comes first.
fn wrong_place(auth: &SecretAuth, stand_in: &str) -> VamNetworkError {
    let example = auth.example(stand_in);
    refused(match auth {
        SecretAuth::Aws { .. } => format!(
            "secret_wrong_place: send a plain request with `{example}` alone. VAM signs it for AWS"
        ),
        _ => format!("secret_wrong_place: send it once, with nothing beside it, as `{example}`"),
    })
}

impl SortedSecrets {
    /// Looks up the key type of every secret whose stand-in is in the request and checks its
    /// place. No value is read. `repeated` holds the header lines beyond the first of their name,
    /// which the request's map has no room for.
    pub(crate) fn sort(
        request: &EgressRequest,
        repeated: &[(String, String)],
        bindings: &[SecretBinding],
        provider: &dyn SecretProvider,
    ) -> Result<Self, VamNetworkError> {
        let mut sorted = Self::default();
        for binding in bindings {
            let stand_in = binding.placeholder.as_str();
            if stand_in.is_empty() {
                continue;
            }
            let elsewhere = outside_headers(request, repeated)
                .map(|text| held(text, stand_in))
                .max()
                .unwrap_or(Held::No);
            let headers = request.headers.iter();
            let mut holding = headers
                .map(|(name, value)| (held(value.as_bytes(), stand_in), name, value))
                .filter(|(held, ..)| *held != Held::No)
                .collect::<Vec<_>>();
            if elsewhere == Held::No && holding.is_empty() {
                sorted.by_name.push(binding.clone());
                continue;
            }
            holding.retain(|(held, ..)| *held == Held::Whole);
            let whole = elsewhere == Held::Whole || !holding.is_empty();

            let auth = match provider.secret_auth(&binding.secret_ref) {
                // A type that can't be read is no reason to refuse a longer stand-in of another
                // secret. This one is left out, as a typed secret is below.
                Err(_) if !whole => continue,
                auth => auth?,
            };
            if whole {
                Self::refuse_shared_stand_in(binding, auth.is_some(), bindings, provider)?;
            }
            let Some(auth) = auth else {
                sorted.by_name.push(binding.clone());
                continue;
            };
            if !whole {
                // The older way also finds a stand-in inside a longer one, so it must not see
                // this secret.
                continue;
            }
            let right = match holding.as_slice() {
                [(_, name, value)] => {
                    name.eq_ignore_ascii_case(auth.header_name()) && auth.accepts(value, stand_in)
                }
                _ => false,
            };
            let taken = sorted.typed.iter().any(|other| {
                other
                    .auth
                    .header_name()
                    .eq_ignore_ascii_case(auth.header_name())
            });
            if elsewhere == Held::Whole || !right || taken {
                return Err(wrong_place(&auth, stand_in));
            }
            sorted.typed.push(Placement {
                binding: binding.clone(),
                auth,
            });
        }
        Ok(sorted)
    }

    /// Two names can have the same stand-in (`a/b` and `a-b`). When one of them has a key type,
    /// neither is used (KT-R113).
    fn refuse_shared_stand_in(
        binding: &SecretBinding,
        typed: bool,
        bindings: &[SecretBinding],
        provider: &dyn SecretProvider,
    ) -> Result<(), VamNetworkError> {
        for other in bindings {
            if other.placeholder != binding.placeholder || other.binding_id == binding.binding_id {
                continue;
            }
            if typed || provider.secret_auth(&other.secret_ref)?.is_some() {
                return Err(refused(format!(
                    "secret_ambiguous: the secrets '{}' and '{}' have the same stand-in. One needs another name",
                    binding.binding_id, other.binding_id
                )));
            }
        }
        Ok(())
    }

    /// The names of the headers that VAM writes. Each leaves once.
    pub(crate) fn header_names(&self) -> Vec<String> {
        self.typed
            .iter()
            .map(|placement| placement.auth.header_name().to_string())
            .collect()
    }

    /// Takes the headers of these secrets out of the request, in any letter case.
    pub(crate) fn take_headers(&self, request: &mut EgressRequest) -> Headers {
        let ours = |name: &str| {
            self.typed
                .iter()
                .any(|placement| name.eq_ignore_ascii_case(placement.auth.header_name()))
        };
        let (taken, rest) = std::mem::take(&mut request.headers)
            .into_iter()
            .partition(|(name, _)| ours(name));
        request.headers = rest;
        taken
    }

    /// Reads each value for `host` and writes its header. The headers were taken out before. A
    /// signature comes last, because it covers the finished request. A token is written by
    /// [`Self::write_token`], after every other check.
    pub(crate) fn write_headers(
        &self,
        request: &mut EgressRequest,
        repeated: &[(String, String)],
        provider: &dyn SecretProvider,
        host: &str,
        signatures: &SignatureMemory,
    ) -> Result<Vec<SignatureInUse>, VamNetworkError> {
        let mut in_use = Vec::new();
        let (signing, plain): (Vec<_>, Vec<_>) = self
            .typed
            .iter()
            .partition(|placement| matches!(placement.auth, SecretAuth::Aws { .. }));
        for Placement { binding, auth } in plain.into_iter().chain(signing) {
            if auth.is_token() {
                continue;
            }
            let stand_in = &binding.placeholder;
            check_destination(&binding.allowed_destinations, stand_in, host)?;
            let (value, _) = provider.read_secret(&binding.secret_ref, &|row| {
                check_type_unchanged(row, Some(auth), stand_in)?;
                check_destination(&row.allowed_destinations, stand_in, host)
            })?;
            if let Some((name, line)) = auth_header(auth, value.expose_secret()) {
                request.headers.insert(name, line);
                continue;
            }
            let now = SystemTime::now();
            let signature = sign_aws(request, repeated, auth, value.expose_secret(), now)?;
            in_use.push(signatures.remember(&binding.secret_ref, signature));
        }
        Ok(in_use)
    }

    /// Gets the token of the request's secret with a token type and writes its header. At most one
    /// secret of a request has such a type, because they all use `Authorization`. Call it last:
    /// a request that is refused for another reason must not cause a token request (KT-R210).
    /// Returns the stand-in and the token, if there is one.
    pub(crate) async fn write_token(
        &self,
        request: &mut EgressRequest,
        provider: &dyn SecretProvider,
        host: &str,
    ) -> Result<Option<(String, SecretToken)>, VamNetworkError> {
        let Some(Placement { binding, auth }) =
            self.typed.iter().find(|placed| placed.auth.is_token())
        else {
            return Ok(None);
        };
        let stand_in = &binding.placeholder;
        check_destination(&binding.allowed_destinations, stand_in, host)?;
        let wait = provider.token(&binding.secret_ref, &|row| {
            check_type_unchanged(row, Some(auth), stand_in)?;
            check_destination(&row.allowed_destinations, stand_in, host)
        })?;
        let token = wait.await?;
        if let Some((name, line)) = auth_header(auth, token.value.expose_secret()) {
            request.headers.insert(name, line);
        }
        Ok(Some((binding.secret_ref.clone(), token)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::broker::BrokerGate;
    use crate::gate::{EgressGate, GateError, HostResolver, PreparedEgress};
    use crate::policy::ActivePolicyContainer;
    use crate::secrets::{
        scrub_response, InMemorySecretProvider, SecretRow, SecretToken, TokenWait,
    };
    use std::sync::{Arc, Mutex};
    use vam_spec::v1::{
        EgressResponse, InjectionSite, InjectionSiteType, NetworkPolicy, NetworkPolicySnapshot,
    };

    const HOST: &str = "api.bank.example";

    struct Fixed;

    impl HostResolver for Fixed {
        fn lookup(&self, _: &str, port: u16) -> std::io::Result<Vec<std::net::SocketAddr>> {
            Ok(vec![std::net::SocketAddr::from(([93, 184, 216, 34], port))])
        }
    }

    /// Counts the values that were given out.
    #[derive(Debug, Default)]
    struct Counting {
        inner: InMemorySecretProvider,
        read: Mutex<Vec<String>>,
        /// What each token request gives, in order. Every request is counted in `read`.
        tokens: Mutex<std::collections::VecDeque<SecretToken>>,
    }

    impl SecretProvider for Counting {
        fn secret_auth(&self, name: &str) -> Result<Option<SecretAuth>, VamNetworkError> {
            self.inner.secret_auth(name)
        }

        fn read_secret(
            &self,
            name: &str,
            accept: &dyn Fn(&SecretRow) -> Result<(), VamNetworkError>,
        ) -> Result<(secrecy::SecretString, SecretRow), VamNetworkError> {
            let found = self.inner.read_secret(name, accept)?;
            self.read.lock().unwrap().push(name.to_string());
            Ok(found)
        }

        fn token(
            &self,
            name: &str,
            accept: &dyn Fn(&SecretRow) -> Result<(), VamNetworkError>,
        ) -> Result<TokenWait, VamNetworkError> {
            self.read_secret(name, accept)?;
            let token = self.tokens.lock().unwrap().pop_front();
            Ok(Box::pin(async move {
                token.ok_or_else(|| VamNetworkError::SecretNotFound {
                    key: "no token".into(),
                })
            }))
        }
    }

    fn header(name: &str, prefix: &str) -> SecretAuth {
        SecretAuth::Header {
            name: name.into(),
            prefix: prefix.into(),
        }
    }

    fn basic(username: &str) -> SecretAuth {
        SecretAuth::Basic {
            username: username.into(),
        }
    }

    struct Vault {
        provider: Arc<Counting>,
        bindings: Vec<SecretBinding>,
    }

    impl Vault {
        /// Each secret is `(name, value, key type)`, for the website `HOST`.
        fn new(secrets: &[(&str, &str, Option<SecretAuth>)]) -> Self {
            let provider = Arc::new(Counting::default());
            let mut bindings = Vec::new();
            for (name, value, auth) in secrets {
                let row = SecretRow {
                    auth: auth.clone(),
                    allowed_destinations: vec![HOST.into()],
                };
                provider.inner.insert_row(name, value, row);
                bindings.push(SecretBinding {
                    binding_id: name.to_string(),
                    placeholder: format!("vamsec_{}", name.replace(['/', '-'], "_")),
                    secret_ref: name.to_string(),
                    allowed_destinations: vec![HOST.into()],
                    inject_at: Some(InjectionSite {
                        r#type: InjectionSiteType::InjectionSiteHeader as i32,
                        key: "Authorization".into(),
                    }),
                });
            }
            Self { provider, bindings }
        }

        fn gate(&self) -> BrokerGate {
            let snapshot = NetworkPolicySnapshot {
                policy: Some(NetworkPolicy {
                    allowed_domains: vec!["*".into()],
                    allowed_ports: [80, 443]
                        .map(|port| vam_spec::v1::AllowedPortRange {
                            from_port: port,
                            to_port: port,
                            protocol: "tcp".into(),
                        })
                        .to_vec(),
                    ..Default::default()
                }),
                ..Default::default()
            };
            BrokerGate::new(
                Arc::new(ActivePolicyContainer::new(snapshot)),
                self.provider.clone(),
                Arc::new(Mutex::new(self.bindings.clone())),
            )
            .with_resolver(Arc::new(Fixed))
        }

        async fn send(&self, request: EgressRequest) -> Result<PreparedEgress, String> {
            self.send_lines(request, &[]).await
        }

        async fn send_lines(
            &self,
            request: EgressRequest,
            repeated: &[(&str, &str)],
        ) -> Result<PreparedEgress, String> {
            let repeated: Vec<_> = repeated
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect();
            match self.gate().prepare_lines(request, &repeated).await {
                Ok(prepared) => Ok(prepared),
                Err(GateError::Denied(reason)) => Err(reason),
                Err(other) => panic!("another error: {other}"),
            }
        }

        fn read(&self) -> Vec<String> {
            self.provider.read.lock().unwrap().clone()
        }
    }

    fn get(headers: &[(&str, &str)]) -> EgressRequest {
        EgressRequest {
            method: "GET".into(),
            url: format!("https://{HOST}/v1/accounts"),
            headers: headers
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect(),
            body: Vec::new(),
        }
    }

    /// KT-R110.
    #[tokio::test]
    async fn each_type_writes_its_own_header() {
        for (auth, sent, name, line) in [
            (
                SecretAuth::Bearer,
                ("authorization", "bearer vamsec_bank_api_url"),
                "Authorization",
                "Bearer k-1",
            ),
            (
                SecretAuth::Bearer,
                ("Authorization", "vamsec_bank_api_url"),
                "Authorization",
                "Bearer k-1",
            ),
            (
                header("X-Api-Token", ""),
                ("x-api-token", "vamsec_bank_api_url"),
                "X-Api-Token",
                "k-1",
            ),
            (
                header("Authorization", "Token "),
                ("Authorization", "Token vamsec_bank_api_url"),
                "Authorization",
                "Token k-1",
            ),
            (
                basic("ada@bank.example"),
                ("Authorization", "Basic vamsec_bank_api_url"),
                "Authorization",
                "Basic YWRhQGJhbmsuZXhhbXBsZTprLTE=",
            ),
        ] {
            let vault = Vault::new(&[("bank/api-url", "k-1", Some(auth.clone()))]);
            let out = vault.send(get(&[sent, ("Accept", "*/*")])).await.unwrap();
            assert_eq!(
                out.request.headers,
                HashMap::from([
                    (name.to_string(), line.to_string()),
                    ("Accept".to_string(), "*/*".to_string())
                ]),
                "{auth:?}"
            );
            assert_eq!(out.single_headers, [name]);
            assert!(out.secret_bound);
        }
    }

    /// KT-R110: another line of the same header doesn't leave beside the written one.
    #[tokio::test]
    async fn a_header_in_two_letter_cases_leaves_once() {
        let vault = Vault::new(&[("bank", "k-1", Some(SecretAuth::Bearer))]);
        let request = get(&[("Authorization", "vamsec_bank"), ("authorization", "other")]);
        let out = vault.send(request).await.unwrap();
        assert_eq!(
            out.request.headers,
            HashMap::from([("Authorization".to_string(), "Bearer k-1".to_string())])
        );
    }

    /// KT-R111.
    #[tokio::test]
    async fn a_typed_stand_in_in_the_wrong_place_reads_no_secret() {
        let s = "vamsec_bank";
        let mut in_url = get(&[]);
        in_url.url = format!("https://{HOST}/v1?key={s}");
        let mut in_body = get(&[("X-Api-Token", s)]);
        in_body.body = format!("{{\"key\":\"{s}\"}}").into_bytes();
        let mut in_binary_body = get(&[]);
        in_binary_body.body = [&[0xff, 0xfe][..], s.as_bytes(), &[0]].concat();
        let both = [("X-Api-Token", s), ("Authorization", s)];
        let cases = [
            (in_url, vec![]),
            (in_body, vec![]),
            (in_binary_body, vec![]),
            (get(&[("Authorization", s)]), vec![]),
            (get(&[("X-Api-Token", "Bearer vamsec_bank")]), vec![]),
            (get(&[("X-Api-Token", "vamsec_bank, x")]), vec![]),
            (get(&both), vec![]),
            (get(&[("X-Api-Token", s), ("x-api-token", s)]), vec![]),
            (get(&[("X-Api-Token", s)]), vec![("x-api-token", s)]),
            (get(&[]), vec![("x-other", s)]),
        ];
        for (request, repeated) in cases {
            let vault = Vault::new(&[("bank", "k-1", Some(header("X-Api-Token", "Token ")))]);
            let shown = format!("{request:?} {repeated:?}");
            let refusal = vault
                .send_lines(request, &repeated)
                .await
                .expect_err(&shown);
            assert!(
                refusal.contains("`X-Api-Token: Token vamsec_bank`"),
                "{shown}: {refusal}"
            );
            assert!(refusal.len() < 200, "{refusal}");
            assert_eq!(vault.read(), Vec::<String>::new(), "{shown}");
        }

        let vault = Vault::new(&[("bank", "hunter2", Some(basic("ada")))]);
        let refusal = vault.send(get(&[("X-Key", s)])).await.unwrap_err();
        assert!(
            refusal.contains("`Authorization: Basic vamsec_bank`"),
            "{refusal}"
        );
        assert!(
            !refusal.contains("ada") && !refusal.contains("hunter2"),
            "{refusal}"
        );
    }

    /// KT-R112.
    #[tokio::test]
    async fn a_typed_secret_stays_with_its_websites_and_https() {
        for url in ["https://evil.example/v1", "http://api.bank.example/v1"] {
            let vault = Vault::new(&[("bank", "k-1", Some(SecretAuth::Bearer))]);
            let mut request = get(&[("Authorization", "Bearer vamsec_bank")]);
            request.url = url.into();
            vault.send(request).await.expect_err(url);
            assert_eq!(vault.read(), Vec::<String>::new(), "{url}");
        }
        // The websites of the row count, not only those the session started with (KT-R118).
        let mut vault = Vault::new(&[("bank", "k-1", Some(SecretAuth::Bearer))]);
        vault.bindings[0].allowed_destinations = vec!["*".into()];
        let mut request = get(&[("Authorization", "Bearer vamsec_bank")]);
        request.url = "https://evil.example/v1".into();
        let refusal = vault.send(request).await.unwrap_err();
        assert!(refusal.contains("evil.example"), "{refusal}");
        assert_eq!(vault.read(), Vec::<String>::new());
    }

    /// KT-R118 for a secret of the older way, in a header and in the address.
    #[tokio::test]
    async fn an_older_secret_goes_only_to_the_websites_of_its_own_row() {
        let evil = |headers: &[(&str, &str)]| EgressRequest {
            url: "https://evil.example/v1".into(),
            ..get(headers)
        };
        let mut vault = Vault::new(&[("bank", "k-1", None)]);
        vault.bindings[0].allowed_destinations = vec!["*".into()];
        let refusal = vault
            .send(evil(&[("Authorization", "Bearer vamsec_bank")]))
            .await;
        assert!(refusal.unwrap_err().contains("evil.example"));
        assert_eq!(vault.read(), Vec::<String>::new());
        assert!(vault
            .send(get(&[("Authorization", "Bearer vamsec_bank")]))
            .await
            .is_ok());

        let mut vault = Vault::new(&[("bank/url", "evil.example", None)]);
        vault.bindings[0].allowed_destinations = vec!["*".into()];
        vault.bindings[0].inject_at = Some(InjectionSite {
            r#type: InjectionSiteType::InjectionSiteQueryParam as i32,
            key: String::new(),
        });
        let mut request = get(&[]);
        request.url = "https://vamsec_bank_url/v1".into();
        assert!(vault.send(request).await.is_err());
    }

    /// KT-R113.
    #[tokio::test]
    async fn a_longer_stand_in_is_not_the_shorter_one() {
        let shorter = ("bank", "short");
        let longer = ("bank/api", "long");
        let bearer = Some(SecretAuth::Bearer);
        let token = Some(header("X-Api-Token", ""));
        for reversed in [false, true] {
            let run = |a: Option<SecretAuth>, b: Option<SecretAuth>, headers| {
                let mut vault = Vault::new(&[(shorter.0, shorter.1, a), (longer.0, longer.1, b)]);
                if reversed {
                    vault.bindings.reverse();
                }
                async move { vault.send(get(headers)).await.unwrap().request.headers }
            };
            let only_longer = &[("X-Api-Token", "vamsec_bank_api")];
            // The older way of `bank` must not touch the typed `bank/api`, alone or beside it.
            let out = run(None, token.clone(), only_longer).await;
            assert_eq!(out["X-Api-Token"], "long");
            let both = &[
                ("X-Api-Token", "vamsec_bank_api"),
                ("Authorization", "Bearer vamsec_bank"),
            ];
            let out = run(None, token.clone(), both).await;
            assert_eq!(out["X-Api-Token"], "long");
            assert_eq!(out["Authorization"], "Bearer short");
            let out = run(bearer.clone(), token.clone(), both).await;
            assert_eq!(out["X-Api-Token"], "long");
            assert_eq!(out["Authorization"], "Bearer short");
            // The typed `bank` is not used for the older `bank/api`.
            let older = &[("Authorization", "Bearer vamsec_bank_api")];
            let out = run(token.clone(), None, older).await;
            assert_eq!(out["Authorization"], "Bearer long");
        }
    }

    /// KT-R113.
    #[tokio::test]
    async fn two_names_with_one_stand_in_are_refused_when_one_has_a_type() {
        let bearer = Some(SecretAuth::Bearer);
        for (a, b) in [
            (bearer.clone(), None),
            (None, bearer.clone()),
            (bearer.clone(), bearer.clone()),
        ] {
            let vault = Vault::new(&[("a/b", "one", a), ("a-b", "two", b)]);
            let refusal = vault
                .send(get(&[("Authorization", "Bearer vamsec_a_b")]))
                .await
                .unwrap_err();
            assert!(
                refusal.contains("'a/b'") && refusal.contains("'a-b'"),
                "{refusal}"
            );
            assert_eq!(vault.read(), Vec::<String>::new());
        }
        let vault = Vault::new(&[("a/b", "one", None), ("a-b", "two", None)]);
        assert!(vault
            .send(get(&[("Authorization", "Bearer vamsec_a_b")]))
            .await
            .is_ok());
    }

    /// KT-R114: the type that the place was checked for is the type the value comes with.
    #[test]
    fn a_type_changed_during_the_request_is_refused() {
        let vault = Vault::new(&[("bank", "k-1", Some(SecretAuth::Bearer))]);
        let provider = &*vault.provider;
        let mut request = get(&[("Authorization", "vamsec_bank")]);
        let sorted = SortedSecrets::sort(&request, &[], &vault.bindings, provider).unwrap();
        sorted.take_headers(&mut request);
        let row = SecretRow {
            auth: Some(basic("ada")),
            allowed_destinations: vec![HOST.into()],
        };
        provider.inner.insert_row("bank", "k-2", row);
        let refusal = sorted
            .write_headers(&mut request, &[], provider, HOST, &Default::default())
            .unwrap_err()
            .to_string();
        assert!(refusal.contains("secret_changed"), "{refusal}");
        assert!(request.headers.is_empty());
        assert_eq!(vault.read(), Vec::<String>::new());
    }

    /// KT-R115.
    #[test]
    fn a_short_password_is_removed_in_its_encoded_form() {
        for (username, password, pair) in [
            ("ada", "x7", "YWRhOng3"),
            ("ada@bank.example", "zq9", "YWRhQGJhbmsuZXhhbXBsZTp6cTk="),
            ("a", "?>", "YTo/Pg=="),
        ] {
            let vault = Vault::new(&[("bank", password, Some(basic(username)))]);
            let web = pair.trim_end_matches('=').replace('/', "_");
            let echo = |text: String| EgressResponse {
                status_code: 200,
                headers: HashMap::from([("X-Echo".to_string(), format!("Basic {pair}"))]),
                body: text.into_bytes(),
                error: None,
            };
            let mut response = echo(format!("{pair} {web} {password} for {username}!"));
            scrub_response(&mut response, &vault.bindings, &*vault.provider);
            assert_eq!(response.headers["X-Echo"], "Basic vamsec_bank");
            assert_eq!(
                String::from_utf8(response.body).unwrap(),
                format!("vamsec_bank vamsec_bank vamsec_bank for {username}!")
            );
        }
    }

    /// CH-R140: the list changes between two requests, and never inside one.
    #[tokio::test]
    async fn one_request_uses_one_list() {
        let vault = Vault::new(&[
            ("bank/base-url", "https://api.bank.example", None),
            ("bank/key", "k-1", Some(SecretAuth::Bearer)),
        ]);
        let mut full = vault.bindings.clone();
        full[0].inject_at = Some(InjectionSite {
            r#type: InjectionSiteType::InjectionSiteQueryParam as i32,
            key: String::new(),
        });
        // Each reading is another list, so a second reading inside a request would move the
        // positions that the plan holds.
        let reversed: Vec<_> = full.iter().rev().cloned().collect();
        let lists = [Vec::new(), full, reversed];
        let reads = Arc::new(Mutex::new(0usize));
        let counted = Arc::clone(&reads);
        let gate = vault.gate().with_live_bindings(Arc::new(move || {
            let mut reads = counted.lock().unwrap();
            let list = lists[*reads % lists.len()].clone();
            *reads += 1;
            list
        }));
        let ask = || EgressRequest {
            url: "vamsec_bank_base_url/v1/accounts".into(),
            ..get(&[("Authorization", "Bearer vamsec_bank_key")])
        };

        let before = gate.prepare_lines(ask(), &[]).await.unwrap();
        assert!(!before.secret_bound, "no secret yet");
        assert_eq!(
            before.request.headers["Authorization"],
            "Bearer vamsec_bank_key"
        );
        for expected in 2..=3 {
            let sent = gate.prepare_lines(ask(), &[]).await.unwrap();
            assert_eq!(sent.request.url, "https://api.bank.example/v1/accounts");
            assert_eq!(sent.request.headers["Authorization"], "Bearer k-1");
            assert!(sent.secret_bound);
            assert_eq!(*reads.lock().unwrap(), expected, "one reading per request");
        }
    }

    fn client() -> SecretAuth {
        SecretAuth::ClientCredentials {
            client_id: "vam".into(),
            token_url: "https://login.bank.example/token".into(),
            scopes: Vec::new(),
        }
    }

    /// KT-R210: a check that fails, of any secret in the request, comes before the token request.
    #[tokio::test]
    async fn every_check_comes_before_the_token_request() {
        let vault = || {
            let mut vault = Vault::new(&[
                ("bank", "client-secret", Some(client())),
                ("other", "k-2", Some(header("X-Other", ""))),
                ("older", "k-3", None),
            ]);
            for binding in &mut vault.bindings {
                binding.allowed_destinations = vec!["*".into()];
            }
            let older = vault.bindings[2].inject_at.as_mut().unwrap();
            older.key = "X-Older".into();
            vault
        };
        let good = ("Authorization", "Bearer vamsec_bank");
        let at = |url: &str, headers: &[(&str, &str)]| EgressRequest {
            url: url.into(),
            ..get(headers)
        };
        let https = format!("https://{HOST}/v1");
        for request in [
            at("https://evil.example/v1", &[good]),
            at(&format!("http://{HOST}/v1"), &[good]),
            at(&format!("https://{HOST}:8443/v1"), &[good]),
            at(&format!("https://{HOST}/v1?key=vamsec_bank"), &[]),
            at(&https, &[("X-Key", "vamsec_bank")]),
            at(&https, &[good, ("X-Wrong", "vamsec_other")]),
        ] {
            let vault = vault();
            let shown = format!("{request:?}");
            vault.send(request).await.expect_err(&shown);
            assert_eq!(vault.read(), Vec::<String>::new(), "{shown}");
        }

        // The other secrets are read, and the token comes last.
        let vault = vault();
        let token = sent_token(1, "token-AAAAAAAAAAAA", "client-secret");
        vault.provider.tokens.lock().unwrap().push_back(token);
        let others = [("X-Other", "vamsec_other"), ("X-Older", "vamsec_older")];
        let request = get(&[good, others[0], others[1]]);
        let out = vault.send(request).await.unwrap();
        assert_eq!(
            out.request.headers["Authorization"],
            "Bearer token-AAAAAAAAAAAA"
        );
        assert_eq!(out.request.headers["X-Other"], "k-2");
        assert_eq!(vault.read().last().unwrap(), "bank");
        assert_eq!(
            vault.read().iter().filter(|name| *name == "bank").count(),
            1
        );
    }

    fn sent_token(id: u64, value: &str, made_with: &str) -> SecretToken {
        let text = |text: &str| secrecy::SecretString::new(text.into());
        SecretToken {
            id,
            value: text(value),
            made_with: vec![text(made_with)],
        }
    }

    /// KT-R223: also after the secret was changed and deleted.
    #[tokio::test]
    async fn an_earlier_token_and_the_secret_behind_it_are_removed_too() {
        let vault = Vault::new(&[("bank", "secret-of-now", Some(client()))]);
        let gate = vault.gate();
        let mut tokens = Vec::new();
        for nth in 1..=5u64 {
            // No 12 characters of one are in another.
            let value = format!("token-{}", nth.to_string().repeat(12));
            let secret = format!("secret-{}", nth.to_string().repeat(12));
            let token = sent_token(nth, &value, &secret);
            vault.provider.tokens.lock().unwrap().push_back(token);
            let request = get(&[("Authorization", "Bearer vamsec_bank")]);
            let out = gate.prepare_request(request).await.unwrap();
            assert_eq!(
                out.request.headers["Authorization"],
                format!("Bearer {value}")
            );
            tokens.push(format!("{value} {secret}"));
        }
        let answer = EgressResponse {
            status_code: 200,
            headers: HashMap::from([("X-Echo".to_string(), tokens[4].clone())]),
            body: format!("{} secret-of-now", tokens.join("\n")).into_bytes(),
            error: None,
        };
        let clean = gate.finish(answer).await.unwrap();
        assert_eq!(clean.headers["X-Echo"], "vamsec_bank vamsec_bank");
        // The last four are kept.
        let hidden = "vamsec_bank vamsec_bank";
        assert_eq!(
            String::from_utf8(clean.body).unwrap(),
            format!(
                "{}\n{hidden}\n{hidden}\n{hidden}\n{hidden} vamsec_bank",
                tokens[0]
            )
        );
    }
}
