#!/usr/bin/env bash
# Run a command (the dev server or client) with OTLP export to the local
# SigNoz when it is there (docs/guides/dev.md, Telemetry). Used by `just play`
# (server and client) and `just dev-cloud`.
#
#   scripts/with-otel.sh cargo run -p citronad-server
#
# Same steps as with-otel.ps1: an endpoint already set is used as is; a
# collector answering on localhost:4318 or 14318 is reused; else kubectl
# forwards svc/signoz-otel-collector (namespace signoz) to 4318 (14318 when
# something else holds 4318) for the life of the command; else telemetry
# stays off (and CITRONAD_TELEMETRY=off keeps a release client off the public
# endpoint). CITRONAD_OTEL_REUSE=1 (the client of `just play`): never forward,
# wait up to reuse_wait_secs for a collector instead.
set -euo pipefail

ports=(4318 14318)
reuse_wait_secs=15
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

# The first port where a collector answers.
find_collector() {
    for p in "${ports[@]}"; do
        if collector "$p"; then echo "$p"; return 0; fi
    done
    return 1
}

reuse_only=${CITRONAD_OTEL_REUSE:-}
if [ -z "${OTEL_EXPORTER_OTLP_ENDPOINT:-}" ]; then
    found=$(find_collector || true)
    # Wait only when there is a cluster to forward from (else start at once).
    if [ -z "$found" ] && [ "$reuse_only" = 1 ] && command -v kubectl >/dev/null 2>&1 \
        && kubectl -n "$namespace" get "$service" --request-timeout=2s >/dev/null 2>&1; then
        for _ in $(seq $((reuse_wait_secs * 2))); do
            sleep 0.5
            found=$(find_collector || true)
            [ -n "$found" ] && break
        done
    fi
    if [ -n "$found" ]; then
        export OTEL_EXPORTER_OTLP_ENDPOINT="http://localhost:$found"
    elif [ "$reuse_only" != 1 ] && command -v kubectl >/dev/null 2>&1 \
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
    export CITRONAD_TELEMETRY=off
    echo "Telemetry: off (no OTEL_EXPORTER_OTLP_ENDPOINT, no local SigNoz)"
fi

# In the background, so a signal to this script reaches the trap at once.
"$@" &
child_pid=$!
wait "$child_pid"
