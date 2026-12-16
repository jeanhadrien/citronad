# Telemetry relay (Cloud Run → Grafana Cloud)

`https://telemetry.citron.ad` is an OpenTelemetry Collector on Cloud Run
(service `telemetry`, project `citronad-game`, `europe-west1`). Game clients
and servers send OTLP/HTTP to it; it forwards to Grafana Cloud (free tier).

Why a relay and not a DNS record pointing at Grafana:

- Grafana's certificate is for `*.grafana.net`, so HTTPS to our name fails.
- Grafana needs a token. A token shipped in the game is public.
- The browser build needs CORS for `https://play.citron.ad`.
- The relay enforces what `PRIVACY.md` promises: only the allowed resource
  attributes pass (`collector.yaml`, in step with `telemetry::attr::ALLOWED`),
  and the sender's IP is neither forwarded nor logged.

## Deploy

Needs, from Grafana Cloud > your stack > OpenTelemetry: the OTLP endpoint
(ends with `/otlp`), the instance ID, and an access policy token with
`metrics:write` and `logs:write`.

```
GRAFANA_OTLP_ENDPOINT=https://otlp-gateway-....grafana.net/otlp \
GRAFANA_INSTANCE_ID=123456 deploy/telemetry/deploy.sh
```

The first run asks for the token (stored in Secret Manager as
`grafana-otlp-token`) and maps the domain. Then add the DNS record
`CNAME telemetry -> ghs.googlehosted.com`. The certificate takes up to an
hour. Later runs rebuild and redeploy (about a minute).

New token: run the script again with `NEW_TOKEN=1`; it asks for the token and
redeploys with it.

## Check

```
curl -i https://telemetry.citron.ad/v1/metrics -H 'Content-Type: application/json' -d '{}'
```

`200` means the relay is up. Then send real data with the headless client:

```
OTEL_EXPORTER_OTLP_ENDPOINT=https://telemetry.citron.ad cargo run -p citronad-client --example export_smoke
```

In Grafana: Explore > the Prometheus data source, `{job="citronad-client"}`
(`service.name` becomes `job`, `service.instance.id` becomes `instance`; the
other resource attributes are on `target_info`); logs in the Loki data
source, `{service_name="citronad-client"}`.
Relay errors: Cloud Run logs of `telemetry`.

## Limits

- Grafana free tier: 10k active metric series, 50 GB of logs a month, 14 days
  of retention. Each game launch has its own `service.instance.id`, so every
  launch makes new series. Watch the usage dashboard as players grow.
- Cloud Run gives CPU only during a request: the relay forwards each POST
  before answering it (no batching, no queue). At most 2 instances.
- The endpoint is public, as it must be. A flood costs Cloud Run time and
  Grafana quota, bounded by the instance cap.
