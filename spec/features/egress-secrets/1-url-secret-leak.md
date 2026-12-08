---
feature: egress-secrets
code: ES
lane: fix/egress-url-secret-leak
phase: ES1
title: URL secrets never leak into errors or logs
status: approved
approved_by: coordinator, under Roshan's standing approval of 2026-12-08 07:23Z
approved_at: 2026-12-08
design: Pages lane 5 design, section 4.4 (fix: URL secret leak)
new_routes: []
changed_routes: []
locked_decisions_relied_on:
  - No new route, route field, table, column, proto message or protocol.
  - No placement rule for placeholders: a URL-site secret may still be the whole origin (Jira base URL).
  - Destination checks (policy, IP floor, port allowlist) still run on the real, substituted host.
---

# ES1: URL secrets never leak into errors or logs

Notes: line numbers are VAM `main` at `193165b`. All code is in `crates/vam-network`.

## Intent

A URL-site secret (`InjectionSiteQueryParam`) is put into the request URL by phase 1
(`secrets.rs:294`). Today the URL with the secret in it, or a host taken from it, is printed to
stderr on every request (`broker.rs:433`) and goes back to the guest in error text: the
effective-URL parse error (`broker.rs:675-682`), the policy denial (`denied_by_rule_message`),
DNS errors (`broker.rs:485, 490, 564`) and the outbound HTTP error (reqwest names the URL). The
guest controls the URL around the placeholder, so it can force any of these and read the secret
back. After this phase, no error text and no trace line holds the secret or a host built from it.

## Out of scope

- Any change to which hosts are allowed, or to how secrets are substituted when the request is fine.
- Header and body secrets (phase 2), which already never reach error text.
- The production key note for `VAMD_SECRETS_MASTER_KEY` (operator docs, separate).
- Routes, events, proto, tables, app screens. The ALLOW `egress.decided` event keeps the real
  host: it is the owner's audit record, never shown to the guest.

## Requirements

**ES-R1** WHEN phase 1 receives a URL that, with the placeholders still in it, does not parse or
has no host THE SYSTEM SHALL refuse it with the fixed text `Invalid URL`, before any secret is read.
Proves: Unproven (unit test: vam-network::secrets::tests::placeholder_inside_ipv6_brackets_is_refused_without_the_secret)

**ES-R2** WHEN the URL no longer parses, or has no host, after a secret was substituted into it
THE SYSTEM SHALL refuse it with the fixed text `Invalid URL after secret substitution`, holding
neither the URL nor the parser's message.
Proves: Unproven (unit test: vam-network::secrets::tests::secret_that_breaks_the_url_is_refused_with_fixed_text)

**ES-R3** WHEN a URL secret was substituted and the request is refused by policy, the IP floor,
the port allowlist, or name resolution THE SYSTEM SHALL name the host in its placeholder form
(the host as the guest wrote it), never the substituted host, in the error and in the trace line.
This covers a deny rule (not shown at all then, since it can name the host or part of it), and the resolved IP address, which is not named
(an IP-literal secret would otherwise appear in full). The decision event keeps the rule as written.
Proves: Unproven (unit tests: vam-network::broker::tests::placeholder_host_denied_by_policy_names_the_placeholder,
vam-network::broker::tests::jira_base_url_to_a_denied_tenant_names_the_placeholder)

**ES-R4** WHEN phase 1 succeeds or fails THE SYSTEM SHALL print only the URL as the guest sent it
(before substitution) in its trace lines, and no trace line after phase 1 shall print the
effective URL or the substituted host.
Proves: Unproven (unit test: vam-network::broker::tests::every_refusal_path_keeps_the_secret_out, which also checks the trace text)

**ES-R5** WHEN the outbound HTTP request or the read of its body fails on port 54 THE SYSTEM SHALL
return the error without the URL.
Proves: Unproven (unit test: vam-network::broker::tests::every_refusal_path_keeps_the_secret_out, connect-failure row)

**ES-R6** WHEN any refusal path of `prepare_with_decision` is driven with a known URL secret THE
SYSTEM SHALL return an error whose text does not contain the secret, and the proxy's 403 body
for such a refusal shall not contain it either.
Proves: Unproven (unit tests: vam-network::broker::tests::every_refusal_path_keeps_the_secret_out,
vam-network::proxy::mitm::tests::forbidden_body_for_a_broken_secret_url_holds_no_secret)

**ES-R7** WHEN a URL secret is substituted into an allowed request (Jira base-URL prefix, a
query-parameter key) THE SYSTEM SHALL send it exactly as today.
Proves: Unproven (unit tests: vam-network::secrets::tests::test_two_phase_url_substitution_then_destination_validation and the existing broker happy paths, unchanged)

## How it is done (for the reviewer)

1. `phase1_substitute_url_secrets` parses `normalize_effective_url(raw)` first (ES-R1) and keeps
   its host as `display_host` on the plan. After substitution it parses again (ES-R2).
2. `check_destination_inner` and `lookup_host` take a `display_host` used only for message text;
   policy reasons built in `policy.rs` get the real host swapped for it. DNS, policy and IP checks
   still use the real host (ES-R3).
3. Trace lines use the raw URL or `display_host` (ES-R4). reqwest errors use `without_url()` (ES-R5).
