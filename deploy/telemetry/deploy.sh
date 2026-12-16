#!/usr/bin/env bash
# Build and deploy the telemetry relay (Cloud Run service `telemetry`) and map
# it to telemetry.citron.ad. First run: also creates its service account, the
# Grafana token secret (asks for the token) and a log exclusion. Idempotent.
#
#   GRAFANA_OTLP_ENDPOINT=https://otlp-gateway-....grafana.net/otlp \
#   GRAFANA_INSTANCE_ID=123456 deploy/telemetry/deploy.sh
#
# Both are account details, not secrets, but this repository is public: keep
# them out of tracked files. It changes IAM and logging in the project, so
# read it first. README.md.
set -euo pipefail

PROJECT="${PROJECT:-citronad-game}"
REGION="${REGION:-europe-west1}"
SERVICE="telemetry"
DOMAIN="${DOMAIN:-telemetry.citron.ad}"
SECRET="grafana-otlp-token"
SA="telemetry-relay@${PROJECT}.iam.gserviceaccount.com"
: "${GRAFANA_OTLP_ENDPOINT:?set GRAFANA_OTLP_ENDPOINT (Grafana Cloud > OpenTelemetry > endpoint, ends with /otlp)}"
: "${GRAFANA_INSTANCE_ID:?set GRAFANA_INSTANCE_ID (Grafana Cloud > OpenTelemetry > instance ID)}"
TAG="${TAG:-$(git rev-parse --short HEAD)}"
IMAGE="${REGION}-docker.pkg.dev/${PROJECT}/citronad/telemetry:${TAG}"
HERE="$(cd "$(dirname "$0")" && pwd)"

gcloud services enable --project "$PROJECT" secretmanager.googleapis.com run.googleapis.com cloudbuild.googleapis.com

if ! gcloud iam service-accounts describe "$SA" --project "$PROJECT" >/dev/null 2>&1; then
  gcloud iam service-accounts create telemetry-relay --project "$PROJECT" --display-name "Telemetry relay"
fi

# The token never touches a file or the command line. NEW_TOKEN=1 replaces it.
ask_token() {
  read -rsp "Grafana Cloud access policy token (metrics:write, logs:write): " token; echo
}
if ! gcloud secrets describe "$SECRET" --project "$PROJECT" >/dev/null 2>&1; then
  ask_token
  printf '%s' "$token" | gcloud secrets create "$SECRET" --project "$PROJECT" \
    --replication-policy automatic --data-file=-
  unset token
elif [ -n "${NEW_TOKEN:-}" ]; then
  ask_token
  printf '%s' "$token" | gcloud secrets versions add "$SECRET" --project "$PROJECT" --data-file=-
  unset token
fi
# The relay may read this secret and nothing else.
gcloud secrets add-iam-policy-binding "$SECRET" --project "$PROJECT" \
  --member "serviceAccount:$SA" --role roles/secretmanager.secretAccessor >/dev/null

# Cloud Run logs every request with the sender's IP and user agent; PRIVACY.md
# says neither is stored, so this service's request log is not kept.
if ! gcloud logging sinks describe _Default --project "$PROJECT" --format='value(exclusions[].name)' \
  | grep -qw telemetry-requests; then
  gcloud logging sinks update _Default --project "$PROJECT" \
    --add-exclusion="name=telemetry-requests,filter=resource.type=\"cloud_run_revision\" AND resource.labels.service_name=\"${SERVICE}\" AND log_id(\"run.googleapis.com/requests\")"
fi

gcloud builds submit "$HERE" --project "$PROJECT" --region "$REGION" --tag "$IMAGE"

# Public: game clients hold no credential. max-instances bounds what a flood
# can cost.
gcloud run deploy "$SERVICE" --project "$PROJECT" --region "$REGION" \
  --image "$IMAGE" --service-account "$SA" --allow-unauthenticated \
  --min-instances 0 --max-instances 2 --memory 512Mi --cpu 1 \
  --set-env-vars "GRAFANA_OTLP_ENDPOINT=${GRAFANA_OTLP_ENDPOINT},GRAFANA_INSTANCE_ID=${GRAFANA_INSTANCE_ID}" \
  --set-secrets "GRAFANA_TOKEN=${SECRET}:latest"

if ! gcloud beta run domain-mappings describe --domain "$DOMAIN" --project "$PROJECT" --region "$REGION" >/dev/null 2>&1; then
  gcloud beta run domain-mappings create --service "$SERVICE" --domain "$DOMAIN" \
    --project "$PROJECT" --region "$REGION"
fi

echo "Deployed ${IMAGE}."
echo "DNS: CNAME $(echo "$DOMAIN" | cut -d. -f1) -> ghs.googlehosted.com (the certificate follows within an hour)."
