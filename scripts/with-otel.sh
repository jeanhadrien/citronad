#!/usr/bin/env bash
# Run a command (the dev server) with OTLP export to the local SigNoz when it
# is there (docs/guides/dev.md, Telemetry). Used by `just play` and `just dev-cloud`.
#
#   scripts/with-otel.sh cargo run -p tron-zero-server
#
# Same steps as with-otel.ps1: an endpoint already set is used as is; a
# listener on localhost:4318 is reused; else kubectl forwards
# svc/signoz-otel-collector (namespace signoz) for the life of the command;
# else telemetry stays off.
set -euo pipefail

port=4318
namespace=signoz
service=svc/signoz-otel-collector
endpoint="http://localhost:$port"

listening() { (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; }

forward_pid=""
child_pid=""
cleanup() {
    for pid in $child_pid $forward_pid; do kill "$pid" 2>/dev/null || true; done
}
trap cleanup EXIT INT TERM

if [ -z "${OTEL_EXPORTER_OTLP_ENDPOINT:-}" ]; then
    if listening; then
        export OTEL_EXPORTER_OTLP_ENDPOINT="$endpoint"
    elif command -v kubectl >/dev/null 2>&1 \
        && kubectl -n "$namespace" get "$service" --request-timeout=2s >/dev/null 2>&1; then
        kubectl -n "$namespace" port-forward "$service" "$port:$port" >/dev/null 2>&1 &
        forward_pid=$!
        for _ in $(seq 20); do listening && break; sleep 0.25; done
        export OTEL_EXPORTER_OTLP_ENDPOINT="$endpoint"
    fi
fi
if [ -n "${OTEL_EXPORTER_OTLP_ENDPOINT:-}" ]; then
    echo "Telemetry: exporting to $OTEL_EXPORTER_OTLP_ENDPOINT"
else
    echo "Telemetry: off (no OTEL_EXPORTER_OTLP_ENDPOINT, no local SigNoz)"
fi

# In the background, so a signal to this script reaches the trap at once.
"$@" &
child_pid=$!
wait "$child_pid"
