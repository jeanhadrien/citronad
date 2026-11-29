# Run a command (the dev server or client) with OTLP export to the local
# SigNoz when it is there (docs/guides/dev.md, Telemetry). Used by `just play`
# (server and client) and `just dev-cloud`.
#
#   scripts\with-otel.ps1 cargo run -p citronad-server
#
# 1. OTEL_EXPORTER_OTLP_ENDPOINT already set: used as is.
# 2. A collector already answers on localhost:4318 or 14318 (an earlier
#    forward, e.g. the server's): reused.
# 3. kubectl reaches svc/signoz-otel-collector in namespace signoz: forwarded
#    to localhost:4318 (14318 when something else holds 4318) for the life of
#    the command, then stopped.
# 4. Otherwise the command runs with telemetry off (one line says so), and
#    CITRONAD_TELEMETRY=off keeps a release client off the public endpoint.
#
# CITRONAD_OTEL_REUSE=1 (the client of `just play`): never forward; wait up to
# $ReuseWaitSecs for step 2 instead (the server's wrapper starts the forward).
# No param block: every argument, dashes included, is the command (`$args`).
$Command = @($args)
if ($Command.Count -eq 0) { throw 'usage: with-otel.ps1 <command> [args...]' }

$Ports = 4318, 14318
$ReuseWaitSecs = 15
$Namespace = 'signoz'
$Service = 'svc/signoz-otel-collector'

# Something accepts TCP connections on $port.
function Test-Listening($port) {
    $client = [System.Net.Sockets.TcpClient]::new()
    try { $client.ConnectAsync('127.0.0.1', $port).Wait(300) } catch { $false } finally { $client.Dispose() }
}

# An OTLP/HTTP receiver answers on $port (any HTTP status will do; a dead
# relay that accepts and closes does not).
function Test-Collector($port) {
    try {
        Invoke-WebRequest -Method Post -Uri "http://127.0.0.1:$port/v1/metrics" -Body ([byte[]]@()) `
            -ContentType 'application/x-protobuf' -TimeoutSec 1 -SkipHttpErrorCheck | Out-Null
        $true
    } catch { $false }
}

# The first port where a collector answers, or $null.
function Find-Collector {
    $Ports | Where-Object { Test-Collector $_ } | Select-Object -First 1
}

$reuseOnly = $env:CITRONAD_OTEL_REUSE -eq '1'
$forward = $null
if (-not $env:OTEL_EXPORTER_OTLP_ENDPOINT) {
    $found = Find-Collector
    # Wait only when there is a cluster to forward from (else start at once).
    $clusterUp = $false
    if (-not $found -and $reuseOnly -and (Get-Command kubectl -ErrorAction SilentlyContinue)) {
        kubectl -n $Namespace get $Service --request-timeout=2s *> $null
        $clusterUp = $LASTEXITCODE -eq 0
    }
    if (-not $found -and $clusterUp) {
        foreach ($i in 1..($ReuseWaitSecs * 2)) {
            Start-Sleep -Milliseconds 500
            $found = Find-Collector
            if ($found) { break }
        }
    }
    if ($found) {
        $env:OTEL_EXPORTER_OTLP_ENDPOINT = "http://localhost:$found"
    } elseif (-not $reuseOnly -and (Get-Command kubectl -ErrorAction SilentlyContinue)) {
        kubectl -n $Namespace get $Service --request-timeout=2s *> $null
        $reachable = $LASTEXITCODE -eq 0
        $port = $Ports | Where-Object { -not (Test-Listening $_) } | Select-Object -First 1
        if ($reachable -and $port) {
            # Same console as the command: closing the window ends it too.
            $log = Join-Path ([System.IO.Path]::GetTempPath()) 'citronad-otel-forward.log'
            $forward = Start-Process kubectl -NoNewWindow -PassThru `
                -ArgumentList '-n', $Namespace, 'port-forward', $Service, "${port}:4318" `
                -RedirectStandardOutput $log -RedirectStandardError "$log.err"
            foreach ($i in 1..20) { if (Test-Collector $port) { break }; Start-Sleep -Milliseconds 250 }
            if (Test-Collector $port) { $env:OTEL_EXPORTER_OTLP_ENDPOINT = "http://localhost:$port" }
        }
    }
}
if ($env:OTEL_EXPORTER_OTLP_ENDPOINT) {
    Write-Host "Telemetry: exporting to $env:OTEL_EXPORTER_OTLP_ENDPOINT"
} else {
    $env:CITRONAD_TELEMETRY = 'off'
    Write-Host 'Telemetry: off (no OTEL_EXPORTER_OTLP_ENDPOINT, no local SigNoz)'
}

try {
    $rest = if ($Command.Count -gt 1) { $Command[1..($Command.Count - 1)] } else { @() }
    & $Command[0] @rest
} finally {
    # The whole tree: `kubectl` may be a shim (kuberlr, Rancher Desktop) whose
    # child holds the port.
    if ($forward -and -not $forward.HasExited) { taskkill /PID $forward.Id /T /F *> $null }
}
