#!/usr/bin/env bash
# lib.sh version_only_diff against a fixture repository: only the change prepare.sh makes counts.
set -uo pipefail
. "$(dirname "$0")/helpers.sh"
. "$release_dir/lib.sh"

repo="$t_tmp/repo"
mkdir -p "$repo" && cd "$repo" || exit 1
git_quiet init -q
cat > Cargo.toml <<'TOML'
[workspace]
members = ["a", "b"]

[workspace.package]
version = "0.1.0-rc.2"
edition = "2021"

[workspace.dependencies]
serde = { version = "1.0.200" }
TOML
cat > Cargo.lock <<'LOCK'
version = 4

[[package]]
name = "a"
version = "0.1.0-rc.2"
dependencies = [
 "b",
 "serde",
]

[[package]]
name = "b"
version = "0.1.0-rc.2"

[[package]]
name = "pathdep"
version = "0.3.0"

[[package]]
name = "serde"
version = "1.0.200"
source = "registry+https://github.com/rust-lang/crates.io-index"
LOCK
echo "fn main() {}" > main.rs
git_quiet add -A && git_quiet commit -q -m base
BASE="$(git rev-parse HEAD)"

# commit_variant <name> <sed script for Cargo.toml> <sed script for Cargo.lock> [extra file]
variant() {
  git_quiet checkout -q "$BASE"
  sed -i "$2" Cargo.toml
  [ -z "$3" ] || sed -i "$3" Cargo.lock
  [ -z "${4:-}" ] || echo changed > "$4"
  git_quiet add -A && git_quiet commit -q --allow-empty -m "$1"
  git rev-parse HEAD
}
bump='s/^version = "0.1.0-rc.2"/version = "0.1.0-rc.3"/'
lockbump='s/^version = "0.1.0-rc.2"/version = "0.1.0-rc.3"/'

H="$(variant good "$bump" "$lockbump")"
version_only_diff "$BASE" "$H" && ok "the prepare change is version-only" || bad "the prepare change is version-only"
H="$(variant toml-only "$bump" "")"
version_only_diff "$BASE" "$H" && bad "a Cargo.toml bump that leaves the lock behind" || ok "a Cargo.toml bump that leaves Cargo.lock behind is not version-only"
H="$(variant empty "" "")"
version_only_diff "$BASE" "$H" && bad "an empty change is not version-only" || ok "an empty change is not version-only"
H="$(variant other-file "$bump" "$lockbump" main.rs)"
version_only_diff "$BASE" "$H" && bad "another file changed" || ok "another file makes it not version-only"
H="$(variant dep-bump "$bump; s/1.0.200/1.0.201/" "$lockbump")"
version_only_diff "$BASE" "$H" && bad "a dependency version changed in Cargo.toml" || ok "a dependency change in Cargo.toml is not version-only"
H="$(variant registry "$bump" "$lockbump; s/1.0.200/1.0.201/")"
version_only_diff "$BASE" "$H" && bad "a registry entry changed in Cargo.lock" || ok "a registry entry change is not version-only"
H="$(variant pathdep "$bump" "$lockbump; s/0.3.0/0.4.0/")"
version_only_diff "$BASE" "$H" && bad "a path crate at another version changed" || ok "a path crate's own version change is not version-only"
H="$(variant one-crate "$bump" "0,/0.1.0-rc.2/s//0.1.0-rc.3/")"
version_only_diff "$BASE" "$H" && bad "only one workspace crate bumped in the lock" || ok "a lock that bumps only some crates is not version-only"
H="$(variant bad-version 's/^version = "0.1.0-rc.2"/version = "next"/' "")"
version_only_diff "$BASE" "$H" && bad "a non-release version" || ok "a non-release version is not version-only"
H="$(variant edition "$bump; s/2021/2024/" "$lockbump")"
version_only_diff "$BASE" "$H" && bad "another workspace.package field changed" || ok "another [workspace.package] field is not version-only"
version_only_diff "$BASE" 0123456789abcdef0123456789abcdef01234567 && bad "an unknown commit" || ok "an unknown commit is not version-only"

finish
