#!/usr/bin/env bash
# Build and spawn dependency-free services, writing pids, logs, and env.sh
# under .run. Pass service names to select them or --stop to stop all.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RUN_DIR="$ROOT/.run"
mkdir -p "$RUN_DIR"

# service : health-url
declare -A HEALTH=(
  [ping]="http://localhost:28091/healthz"
  [heartbeat]="http://localhost:28092/healthz"
)
ALL_SERVICES=(ping heartbeat)

log() { printf '\033[36m▸ %s\033[0m\n' "$*"; }
die() { echo "host-services: $*" >&2; exit 1; }

stop_all() {
  shopt -s nullglob
  local stopped=0
  for pidfile in "$RUN_DIR"/*.pid; do
    local svc pid; svc="$(basename "$pidfile" .pid)"; pid="$(cat "$pidfile" 2>/dev/null || true)"
    if [[ -n "${pid:-}" ]] && kill -0 "$pid" 2>/dev/null; then
      kill "$pid" 2>/dev/null || true
      log "stopped $svc (pid $pid)"
      stopped=1
    fi
    rm -f "$pidfile"
  done
  [[ "$stopped" == 0 ]] && log "nothing running"
  exit 0
}

wait_for_health() {
  local url="$1" name="$2" tries=50
  for ((i = 0; i < tries; i++)); do
    if curl -fsS -o /dev/null "$url" 2>/dev/null; then return 0; fi
    sleep 0.1
  done
  die "$name did not become healthy at $url"
}

[[ "${1:-}" == "--stop" ]] && stop_all

# Which services to start.
if [[ $# -gt 0 ]]; then
  services=("$@")
else
  services=("${ALL_SERVICES[@]}")
fi

# Validate names up front, then build the whole workspace once (cargo shares a
# single target/, so per-binary builds would just re-link the same artefacts).
for svc in "${services[@]}"; do
  [[ -n "${HEALTH[$svc]:-}" ]] || die "unknown service: $svc (known: ${ALL_SERVICES[*]})"
done
log "cargo build --release"
( cd "$ROOT" && cargo build --release "${services[@]/#/--bin=}" )

: > "$RUN_DIR/env.sh"
for svc in "${services[@]}"; do
  log "start $svc"
  ( cd "$ROOT" && PING_ADMIN_ADDR=127.0.0.1:28091 HEARTBEAT_ADMIN_ADDR=127.0.0.1:28092 "$ROOT/target/release/$svc" ) > "$RUN_DIR/$svc.log" 2>&1 &
  echo $! > "$RUN_DIR/$svc.pid"

  wait_for_health "${HEALTH[$svc]}" "$svc"
  log "$svc healthy → ${HEALTH[$svc]}"
done

cat >> "$RUN_DIR/env.sh" <<'EOF'
export PING_URL=http://localhost:8080
export HEARTBEAT_URL=http://localhost:8081
export PING_ADMIN_URL=http://localhost:28091
export HEARTBEAT_ADMIN_URL=http://localhost:28092
EOF

cat <<EOF

✓ services up. Logs + pids under .run/
  curl -s localhost:8080/ping
  curl -s localhost:28092/metrics | grep heartbeat
  source .run/env.sh          # PING_URL / HEARTBEAT_URL
  just down                   # stop everything
EOF
