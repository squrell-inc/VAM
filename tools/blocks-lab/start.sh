#!/bin/sh
# Builds the two Rust programs (only the first time takes minutes) and starts the lab on this computer only.
set -e
cd "$(dirname "$0")"
(cd draw && cargo build --release)
(cd core && cargo build --release)
exec node server.mjs
