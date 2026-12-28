#!/bin/sh
# Builds the drawer (only the first time takes minutes) and starts the lab on this computer only.
set -e
cd "$(dirname "$0")"
(cd draw && cargo build --release)
exec node server.mjs
