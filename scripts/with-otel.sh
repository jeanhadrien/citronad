#!/usr/bin/env bash
# Run a command (the dev server) with OTLP export to the local SigNoz when it
# is there (docs/guides/dev.md, Telemetry). Used by `just play` and `just dev-cloud`.
#
#   scripts/with-otel.sh cargo run -p tron-zero-server
#
# Same steps as with-otel.ps1: an endpoint already set is used as is; a
# collector answering on localhost:4318 is reused; else kubectl forwards
# svc/signoz-otel-collector (namespace signoz) to 4318 (14318 when something
# else holds 4318) for the life of the command; else telemetry stays off.
set -euo pipefail

ports=(4318 14318)
namespace=signoz
service=svc/signoz-otel-collector

# curl exits 7 when the connection is refused, 28 when it times out
# (Windows retries a refused loopback connect for seconds).
listening() {
    local code=0
    curl -s -m 1 -o /dev/null "http://127.0.0.1:$1/" 2>/dev/null || code=$?
    [ "$code" -ne 7 ] && [ "$code" -ne 28 ]
}
# Any HTTP answer will do; a dead relay that accepts and closes does not.
collector() {
    curl -s -m 1 -o /dev/null -X POST -H 'Content-Type: application/x-protobuf' \
        --data-binary '' "http://127.0.0.1:$1/v1/metrics" 2>/dev/null
}

forward_pid=""
child_pid=""
cleanup() {
    for pid in $child_pid $forward_pid; do kill "$pid" 2>/dev/null || true; done
}
trap cleanup EXIT INT TERM

if [ -z "${OTEL_EXPORTER_OTLP_ENDPOINT:-}" ]; then
    if collector "${ports[0]}"; then
        export OTEL_EXPORTER_OTLP_ENDPOINT="http://localhost:${ports[0]}"
    elif command -v kubectl >/dev/null 2>&1 \
        && kubectl -n "$namespace" get "$service" --request-timeout=2s >/dev/null 2>&1; then
        port=""
        for p in "${ports[@]}"; do listening "$p" || { port=$p; break; }; done
        if [ -n "$port" ]; then
            kubectl -n "$namespace" port-forward "$service" "$port:4318" >/dev/null 2>&1 &
            forward_pid=$!
            for _ in $(seq 20); do collector "$port" && break; sleep 0.25; done
            collector "$port" && export OTEL_EXPORTER_OTLP_ENDPOINT="http://localhost:$port"
        fi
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
