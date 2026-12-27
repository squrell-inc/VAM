---
feature: chores
code: KT (uses KT-R340 to KT-R349)
lane: feat/chores
phase: KT3b (size S)
title: Compressed and partial answers
status: verified
approved_by: Roshan, 2026-12-27, "approve with your recommendations", for option A with the four changes to answers that work today
approved_at: 2026-12-27T05:12:48Z
owner_page: https://claude.ai/artifact/MLx1e1ExsXC324NEKkL8tz
builds_on: 3-aws-signing.md (KT3, verified), 2-short-lived-tokens.md (KT2, KT-R224 and the sent tokens)
repos:
  - VAM           # vam-network, vam-orchestrator (host_tools_http.rs), vam-e2e, e2e/, docs/
new_routes: []
changed_routes: []
new_libraries: []   # flate2 is in VAM already; vam-network starts to use it
locked_decisions_relied_on:
  - VAM removes the secret, its encoded form and any token from answers (design/chores.md, section 5).
---

# KT3b: Compressed and partial answers

Read against VAM `e5de0784`, built on `cd3304d5`. Older than the key types, and true for every secret.

## Intent

A service that repeats a key must not give it to the agent, also when the agent asks for the answer compressed or in parts.

Proved before the fix: the unit tests `a_compressed_answer_is_cleaned` and `a_key_is_not_read_in_parts` failed through the whole broker (port 54), and the scenario `a-packed-or-partial-answer-has-no-key` failed on a node without the fix, in both of its steps. The agent read the whole key.

- `Accept-Encoding` goes to the service as the agent wrote it. The redactor looks only at the packed bytes (`secret_forms.rs` says "not covered: compressed text"). A released `vamd` unpacks `gzip` by itself, because its web broker is built with it and turns that on in the shared HTTP library. It doesn't unpack `deflate` or `br`, the port 55 proxy unpacks nothing, and a `vamd` that is built alone doesn't unpack `gzip` either.
- `Range` goes out as written too. The redactor finds 12 bytes of a key in a row, so parts of 8 bytes pass, and the agent joins them.

Both need a service that repeats the key, or an object in which it is stored.

## Words

"Bound website": a website that a secret or connection of the session may go to (`secret_bound` in `broker.rs`). "Cleaning": everything that removes secrets, signatures and tokens from an answer today. Websites that aren't bound keep today's behaviour.

## Requirements

**KT-R340** WHEN a request to a bound website has `Accept-Encoding` THE SYSTEM SHALL leave only `gzip`, `x-gzip` and `deflate` of it, and send `identity` when nothing is left or when the request also asks for a part. Each entry is written anew, and only its weight (`q`) is kept. A request without the header stays as it is.
Proves: unit (net) `only_encodings_that_can_be_read_are_asked_for`. Status: met

**KT-R341** WHEN a whole answer from a bound website is packed as `gzip`, `x-gzip` or `deflate`, up to three times, THE SYSTEM SHALL unpack a copy and look at each layer for what cleaning removes, because plain text can look packed once more. IF nothing is found, the agent gets the answer byte for byte as it came. IF something is found, it gets the unpacked and cleaned answer without `Content-Encoding`. Of a damaged answer, everything that can be unpacked is looked at.
Proves: `a-packed-or-partial-answer-has-no-key`; unit (net) `a_compressed_answer_is_cleaned`; unit (net) `every_packing_is_looked_into`; unit (net) `plain_text_that_looks_packed_is_still_looked_into`; unit (net) `a_compressed_answer_without_a_key_is_untouched`; unit (net) `a_damaged_answer_is_read_as_far_as_it_goes`. Status: met

**KT-R342** IF an answer unpacks to more than 64 MiB THE SYSTEM SHALL stop unpacking and refuse the answer with a 502 that names the limit. This doesn't hold for `gzip` that the HTTP library unpacked before VAM saw it. On port 54 such an answer is refused later, by the 64 KiB limit.
Proves: unit (net) `an_answer_that_unpacks_without_end_is_refused`. Status: met

**KT-R343** WHEN a `GET` or `POST` to a bound website asks for one part in bytes (`Range`, its old name `Request-Range`, or Azure's `x-ms-range`, as `bytes=a-b`, `bytes=a-` or `bytes=-n`) THE SYSTEM SHALL ask the service for 8 KiB more on each open side, clean that, and give the agent exactly the bytes it asked for, with the `Content-Range` and length that belong to them. This is done before a signature is made. Azure's wish for a checksum of the part is left out, because it would be of the larger part. With any other method the headers stay as they are: with `PUT` they say what is written or erased. What cleaning finds in any 206 answer is covered with `*` of the same length, so the positions stay right.
Proves: `a-packed-or-partial-answer-has-no-key`; unit (net) `a_key_is_not_read_in_parts`; unit (net) `a_part_without_a_key_is_the_part_that_was_asked_for` (the three forms, the start and the end of a file); unit (net) `a_key_is_covered_wherever_a_part_is_cut`; unit (net) `what_a_request_writes_is_never_widened`. Status: met

**KT-R344** WHEN the service ignores the part and sends everything THE SYSTEM SHALL clean it as a whole answer. WHEN nothing of the asked part exists THE SYSTEM SHALL answer 416. WHEN the service stops before the end that was asked for THE SYSTEM SHALL hold back the last 8 KiB of what came, because what follows isn't known. IF a 206 answer has no `Content-Range` that can be read, or another start than asked for, or comes in bytes though VAM saw no part being asked for, THE SYSTEM SHALL refuse it with a 502 that says why. IF a part of a packed text can be unpacked and holds what cleaning removes, THE SYSTEM SHALL refuse it with a 502, because it can't be cleaned in place. A 206 answer in rows is unpacked and cleaned as KT-R341 says.
Proves: unit (net) `odd_answers_to_a_part_are_handled`; unit (net) `a_part_that_was_not_asked_for_is_refused`; unit (net) `a_part_of_a_packed_text_with_a_key_is_refused`. Status: met

**KT-R345** WHEN a request to a bound website asks for several parts at once THE SYSTEM SHALL leave the header out, so that the service sends everything. A byte range that isn't written as KT-R343 says goes out the same way. A `Range` that doesn't count in bytes (rows, as some database services have) stays as it is.
Proves: unit (net) `several_parts_become_the_whole`. Status: met

**KT-R346** THE SYSTEM SHALL follow KT-R340 to R345 on both ways out of a machine. The host HTTP tool SHALL, when it sends a secret, ask for `identity` always (it can only show text, so a packed answer is unreadable today) and follow KT-R343 to R345. It looks for every secret that the tool names, not only for the one it sends.
Proves: unit (net) `both_ways_out_clean_packed_and_partial_answers`; unit `the_host_http_tool_reads_plain_answers_and_whole_keys`. Status: met

**KT-R347** WHEN this merges into the lane THE SYSTEM SHALL describe it, and what isn't covered, in `docs/src/content/docs/security/secrets-proxy.md`.
Proves: Unproven (documentation). Status: met

## What changes for answers that work today

1. An agent that asks a bound website for `br` or `zstd` gets `gzip` or a plain answer. The content is the same but larger, so an answer that only just fits into 64 KiB today can become too large.
2. Several parts in one request bring the whole file, which may be larger than 64 KiB.
3. A key inside a part becomes `*` and not the stand-in, as positions must stay right.
4. An answer that unpacks to more than 64 MiB is refused.

Smaller ones: a part counts up to 16 KiB more against a data limit, a part in bytes that VAM saw nobody ask for is refused, and Azure's lists of pages and ranges (`comp=pagelist`, `comp=rangelist`) cover 8 KiB more on each side.

Reading a large file in parts, as the documentation advises, goes on as before.

## Out of scope

- A packed answer in another encoding that nobody asked for, such as a file stored as `br`: passed on as today.
- A file that is packed itself (`.zip`, `.tar.gz`), and a middle part of a file that is stored packed.
- A service's own way to cut text, such as `?offset=5&limit=8`. No cleaning can see that.
- A written form of a secret that is longer than 8 KiB, when it is read in parts.
- Brokers and MCP connections, which don't pass an agent's `Accept-Encoding` or `Range`. Read at the build: no code there sets or passes on either header from an agent.

## Who touches what

New file `vam-network/src/answer_cleaning.rs`, one call in `prepare_with_decision` before `phase2`, one around `scrub`, one in `invoke_with` before `send`. KT2 was merged first.
