# The telemetry relay: the stock collector plus our config (collector.yaml).
FROM otel/opentelemetry-collector-contrib:0.167.0

COPY collector.yaml /etc/otelcol-contrib/config.yaml

# Fail the build, not the deploy, on a bad config. Build args are the
# environment of this step only; Cloud Run sets the real values.
ARG PORT=8080
ARG GRAFANA_OTLP_ENDPOINT=https://example.invalid/otlp
ARG GRAFANA_INSTANCE_ID=0
ARG GRAFANA_TOKEN=placeholder
RUN ["/otelcol-contrib", "validate", "--config=/etc/otelcol-contrib/config.yaml"]
