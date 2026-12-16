#!/usr/bin/env bash
# scripts/live-check.sh (harness-hardening HH8: HH-R149 to R152) with stubs: a fake kit (vam, vamd),
# a fake vam-e2e that prints its arguments and environment and writes a report, and a gitleaks
# stub. Nothing runs a node or a model.
set -uo pipefail
. "$(dirname "$0")/helpers.sh"

script="$repo_root/scripts/live-check.sh"
kit="$t_tmp/kit"; mkdir -p "$kit"
# vam: `node check --json` answers $CHECK_RC with one feature off when it fails; `--version` a version.
cat > "$kit/vam" <<'SH'
#!/bin/sh
if [ "$1" = "--version" ]; then echo "vam 0.1.0-rc.9 (abc1234)"; exit 0; fi
if [ "$1 $2" = "node check" ]; then
  if [ "${CHECK_RC:-0}" = 0 ]; then echo '{"features":[{"name":"kvm","state":"working","needed":true,"reason":"ok","fix":""}]}'; exit 0; fi
  echo '{"features":[{"name":"kvm","state":"working","needed":true,"reason":"ok","fix":""},{"name":"document reader","state":"off","needed":true,"reason":"the base image has no document reader","fix":"rebuild the base"}]}'
  exit 1
fi
exit 9
SH
printf '#!/bin/sh\nexit 0\n' > "$kit/vamd"
chmod +x "$kit/vam" "$kit/vamd"

# vam-e2e stub: logs, then writes a report shaped by $REPORT (real, mock, stopped) and $PLANT.
cat > "$t_tmp/vam-e2e" <<'SH'
#!/bin/sh
echo "e2e args: $*" >> "$LOG"
echo "e2e env: VAM_E2E_VAMD=$VAM_E2E_VAMD VAMD_FIRECRACKER_BIN=$VAMD_FIRECRACKER_BIN VAMD_JAILER_BIN=$VAMD_JAILER_BIN VAM_KERNEL_PATH=$VAM_KERNEL_PATH VAM_ROOTFS_PATH=$VAM_ROOTFS_PATH" >> "$LOG"
out=""; prev=""
for a in "$@"; do [ "$prev" = "--out" ] && out="$a"; prev="$a"; done
mkdir -p "$out/recorded"
case "${REPORT:-real}" in
  real) echo '{"schema":1,"mock":false,"stoppedAt":null,"entries":[]}' > "$out/live-results.json" ;;
  mock) echo '{"schema":1,"mock":true,"stoppedAt":null,"entries":[]}' > "$out/live-results.json" ;;
  stopped) echo '{"schema":1,"mock":false,"stoppedAt":"max-usd","entries":[]}' > "$out/live-results.json" ;;
esac
echo "# Live check" > "$out/live-report.md"
echo '{"replies":[]}' > "$out/recorded/judge.json"
[ -n "${PLANT:-}" ] && printf '{"text":"%s"}\n' "$PLANT" > "$out/recorded/triage.json"
[ "${REPORT:-real}" = stopped ] && exit 3
exit 0
SH
chmod +x "$t_tmp/vam-e2e"
printf '#!/bin/sh\nexit "${GITLEAKS_RC:-0}"\n' > "$t_tmp/gitleaks"; chmod +x "$t_tmp/gitleaks"

# run <env...> -- <args...>
run() {
  local envs=()
  while [ "$1" != -- ]; do envs+=("$1"); shift; done; shift
  rm -rf "$t_tmp/dest" "$t_tmp/out"; : > "$t_tmp/log"
  env LOG="$t_tmp/log" VAM_E2E_BIN="$t_tmp/vam-e2e" GITLEAKS="$t_tmp/gitleaks" VAM_ASSETS_DIR=/node/assets \
    VAM_LIVE_DEST="$t_tmp/dest" "${envs[@]}" bash "$script" "$@"
}
base=(--kit "$kit" --model vmc/squrl-beast --state-dir /root/vam-bench-node --out "$t_tmp/out")

echo "node check fails, nothing starts"
expect_fail "a failing node check stops the script" "vam node check did not pass" run CHECK_RC=1 -- "${base[@]}"
[ "$T_RC" = 2 ] && ok "it exits 2" || bad "exit $T_RC, want 2" "$T_OUT"
expect_match "it names the row that is not working" "off document reader \(needed\): the base image has no document reader" "$T_OUT"
expect_match "and its fix" "fix: rebuild the base" "$T_OUT"
expect_eq "vam-e2e was not started" "" "$(cat "$t_tmp/log")"

echo "kit without vamd"
mkdir -p "$t_tmp/halfkit"; cp "$kit/vam" "$t_tmp/halfkit/vam"
expect_fail "a kit with no vamd is refused" "has no vamd" run -- --kit "$t_tmp/halfkit" --model m --state-dir s
[ "$T_RC" = 2 ] && ok "it exits 2" || bad "exit $T_RC, want 2" "$T_OUT"
expect_fail "no model is refused (no default)" "--model ID is required" run -- --kit "$kit" --state-dir s

echo "the runner gets the kit's vamd and the node's assets"
expect_ok "a clean real run passes" run -- "${base[@]}" --only judge,triage --advisor-model claude-sonnet-5-5 --provider vercel --cap-usd 0.5
log="$(cat "$t_tmp/log")"
expect_match "live, real, the model, the cap" "--firecracker --bin-dir $kit --live --real --model vmc/squrl-beast --max-usd 0.5 --live-version 0.1.0-rc.9" "$log"
expect_match "state dir, only, provider, advisor passed through" "--state-dir /root/vam-bench-node .*--only judge,triage --provider vercel --advisor-model claude-sonnet-5-5" "$log"
expect_match "the kit's vamd and the node's assets" "VAM_E2E_VAMD=$kit/vamd VAMD_FIRECRACKER_BIN=/node/assets/firecracker VAMD_JAILER_BIN=/node/assets/jailer VAM_KERNEL_PATH=/node/assets/vmlinux VAM_ROOTFS_PATH=/node/assets/rootfs.ext4" "$log"
run VAM_ROOTFS_PATH=/mine/rootfs.ext4 -- "${base[@]}" >/dev/null 2>&1
expect_match "the caller's asset path wins" "VAM_ROOTFS_PATH=/mine/rootfs.ext4" "$(cat "$t_tmp/log")"

echo "a real report is copied"
run -- "${base[@]}" >/dev/null 2>&1
[ -f "$t_tmp/dest/0.1.0-rc.9.json" ] && ok "report copied as <version>.json" || bad "no $t_tmp/dest/0.1.0-rc.9.json"
[ -f "$t_tmp/dest/0.1.0-rc.9.md" ] && ok "markdown copied" || bad "no markdown copy"
[ -f "$t_tmp/dest/0.1.0-rc.9/recorded/judge.json" ] && ok "recordings copied" || bad "no recordings copy"

echo "a mock report is not copied"
expect_ok "a mock report exits 0" run REPORT=mock -- "${base[@]}"
expect_match "it says why" "mock or stopped run; not copied" "$T_OUT"
[ ! -e "$t_tmp/dest/0.1.0-rc.9.json" ] && ok "nothing copied" || bad "a mock report was copied"
run REPORT=stopped -- "${base[@]}" >/dev/null 2>&1; rc=$?
[ "$rc" = 3 ] && ok "a stopped run keeps exit 3" || bad "exit $rc, want 3"
[ ! -e "$t_tmp/dest/0.1.0-rc.9.json" ] && ok "a stopped report is not copied" || bad "a stopped report was copied"

echo "a planted key is refused"
for key in "vam_sk_$(printf 'a%.0s' $(seq 64))" "vam_sk_e2e_0123456789abcdef0123" "sk-ant-abcdefghijklmnop" "vck_abcdefghijklmnop"; do
  expect_fail "a key like ${key:0:10}... fails the scan" "a key in recorded/triage.json" run PLANT="$key" -- "${base[@]}"
  [ "$T_RC" = 1 ] && ok "it exits 1" || bad "exit $T_RC, want 1" "$T_OUT"
  expect_nomatch "the value is never printed" "$key" "$T_OUT"
  [ ! -e "$t_tmp/dest/0.1.0-rc.9.json" ] && ok "nothing copied" || bad "copied despite a key"
done
expect_fail "gitleaks findings fail the scan" "gitleaks reported findings" run GITLEAKS_RC=1 -- "${base[@]}"
[ ! -e "$t_tmp/dest/0.1.0-rc.9.json" ] && ok "nothing copied" || bad "copied despite gitleaks"

echo "no gitleaks, nothing copied"
expect_fail "a missing gitleaks fails the scan" "gitleaks is not installed" run GITLEAKS=/no/such/gitleaks -- "${base[@]}"
[ "$T_RC" = 1 ] && ok "it exits 1" || bad "exit $T_RC, want 1" "$T_OUT"
[ ! -e "$t_tmp/dest/0.1.0-rc.9.json" ] && ok "nothing copied" || bad "copied without a scan"

finish
