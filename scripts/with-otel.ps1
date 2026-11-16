# Run a command (the dev server) with OTLP export to the local SigNoz when it
# is there (docs/guides/dev.md, Telemetry). Used by `just play` and `just dev-cloud`.
#
#   scripts\with-otel.ps1 cargo run -p tron-zero-server
#
# 1. OTEL_EXPORTER_OTLP_ENDPOINT already set: used as is.
# 2. A collector already answers on localhost:4318 (an earlier forward): reused.
# 3. kubectl reaches svc/signoz-otel-collector in namespace signoz: forwarded
#    to localhost:4318 (14318 when something else holds 4318) for the life of
#    the command, then stopped.
# 4. Otherwise the command runs with telemetry off (one line says so).
# No param block: every argument, dashes included, is the command (`$args`).
$Command = @($args)
if ($Command.Count -eq 0) { throw 'usage: with-otel.ps1 <command> [args...]' }

$Ports = 4318, 14318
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

$forward = $null
if (-not $env:OTEL_EXPORTER_OTLP_ENDPOINT) {
    if (Test-Collector $Ports[0]) {
        $env:OTEL_EXPORTER_OTLP_ENDPOINT = "http://localhost:$($Ports[0])"
    } elseif (Get-Command kubectl -ErrorAction SilentlyContinue) {
        kubectl -n $Namespace get $Service --request-timeout=2s *> $null
        $reachable = $LASTEXITCODE -eq 0
        $port = $Ports | Where-Object { -not (Test-Listening $_) } | Select-Object -First 1
        if ($reachable -and $port) {
            # Same console as the command: closing the window ends it too.
            $log = Join-Path ([System.IO.Path]::GetTempPath()) 'tron-otel-forward.log'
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
