#!/usr/bin/env bash
# VS-R8: two jailed vamd on one KVM host. Not part of CI.
#
# Slot B's sessions must keep answering while slot A is restarted, killed,
# and upgraded, 20 rounds in all. Slot A must come back and answer too
# (it recovers its own sessions the way a single vamd does today).
#
# Required:
#   SLOT_A_UNIT, SLOT_B_UNIT     systemd units the Nexus agent installed
#   SLOT_A_HEALTH, SLOT_B_HEALTH GET /v1/health URLs, one per slot
# Optional:
#   ROUNDS                       default 20
#   SLOT_A_BIN                   path of slot A's vamd binary
#   SLOT_A_UPGRADE_BIN           binary swapped in on every third round
#
# The units must already be running, with different VAMD_JAIL_BASE,
# VAMD_RUN_DIR and VAMD_JAILER_UID, and a session open in each slot.
set -euo pipefail

: "${SLOT_A_UNIT:?set SLOT_A_UNIT}"
: "${SLOT_B_UNIT:?set SLOT_B_UNIT}"
: "${SLOT_A_HEALTH:?set SLOT_A_HEALTH}"
: "${SLOT_B_HEALTH:?set SLOT_B_HEALTH}"
ROUNDS="${ROUNDS:-20}"

if [[ "$(id -u)" -ne 0 ]]; then
  echo "neighbour-check: must run as root" >&2
  exit 1
fi
if [[ ! -e /dev/kvm ]]; then
  echo "neighbour-check: /dev/kvm is missing; this check runs on the spike host" >&2
  exit 1
fi

health() {
  curl --fail --silent --show-error --max-time 10 "$1" >/dev/null
}

wait_healthy() {
  local url="$1"
  local try
  for try in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do
    if health "$url"; then
      return 0
    fi
    sleep 1
  done
  echo "neighbour-check: $url did not answer" >&2
  return 1
}

echo "neighbour-check: both slots answer before the rounds"
wait_healthy "$SLOT_A_HEALTH"
wait_healthy "$SLOT_B_HEALTH"

round=1
while [[ "$round" -le "$ROUNDS" ]]; do
  case $((round % 3)) in
    1)
      echo "round $round: restart $SLOT_A_UNIT"
      systemctl restart "$SLOT_A_UNIT"
      ;;
    2)
      echo "round $round: SIGKILL $SLOT_A_UNIT, then start"
      systemctl kill -s SIGKILL "$SLOT_A_UNIT" || true
      systemctl start "$SLOT_A_UNIT"
      ;;
    0)
      if [[ -n "${SLOT_A_BIN:-}" && -n "${SLOT_A_UPGRADE_BIN:-}" ]]; then
        echo "round $round: install $SLOT_A_UPGRADE_BIN over $SLOT_A_BIN and restart"
        install -m 0755 "$SLOT_A_UPGRADE_BIN" "$SLOT_A_BIN"
      else
        echo "round $round: restart $SLOT_A_UNIT"
      fi
      systemctl restart "$SLOT_A_UNIT"
      ;;
  esac
  # B is not restarted. If this fails, A touched B.
  wait_healthy "$SLOT_B_HEALTH"
  wait_healthy "$SLOT_A_HEALTH"
  round=$((round + 1))
done

echo "neighbour-check: $ROUNDS rounds done; slot B stayed up and slot A recovered"
