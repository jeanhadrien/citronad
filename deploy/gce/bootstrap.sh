#!/usr/bin/env bash
# One-time setup of a GCP project for Citronad, before any image or VM exists.
#
#   deploy/gce/bootstrap.sh
#
# Creates what the game server and its CI deploy need: APIs, the `citronad` image
# registry, the VM's identity (`citronad-game`, may pull images) and the CI identity
# (`github-deploy`, may push images), plus keyless GitHub auth (Workload Identity pool
# `github`, accepting this repository's tokens only). It changes IAM in the project,
# so read it first. Idempotent. Next: build an image, then create-vm.sh (README.md).
set -euo pipefail

PROJECT="${PROJECT:-citronad-game}"
REGION="${REGION:-europe-west1}"
OWNER="${OWNER:-jeanhadrien}"
REPO="${REPO:-citronad}"
NUMBER="$(gcloud projects describe "$PROJECT" --format='value(projectNumber)')"
GAME_SA="citronad-game@${PROJECT}.iam.gserviceaccount.com"
DEPLOY_SA="github-deploy@${PROJECT}.iam.gserviceaccount.com"
POOL="projects/${NUMBER}/locations/global/workloadIdentityPools/github"

gcloud services enable --project "$PROJECT" \
  compute.googleapis.com artifactregistry.googleapis.com cloudbuild.googleapis.com \
  run.googleapis.com iam.googleapis.com iamcredentials.googleapis.com sts.googleapis.com

if ! gcloud artifacts repositories describe citronad --location "$REGION" --project "$PROJECT" >/dev/null 2>&1; then
  gcloud artifacts repositories create citronad --repository-format docker --location "$REGION" --project "$PROJECT"
fi

sa() { # <name> <display name>
  if ! gcloud iam service-accounts describe "$1@${PROJECT}.iam.gserviceaccount.com" --project "$PROJECT" >/dev/null 2>&1; then
    gcloud iam service-accounts create "$1" --project "$PROJECT" --display-name "$2"
  fi
}
sa citronad-game "Citronad game server"
sa github-deploy "GitHub Actions deploy"

# The VM identity is a name the manager trusts (RANKED_IDENTITY=gcp) and may only pull
# images; the default compute account holds broad roles.
gcloud artifacts repositories add-iam-policy-binding citronad --location "$REGION" --project "$PROJECT" \
  --member "serviceAccount:$GAME_SA" --role roles/artifactregistry.reader >/dev/null
# The VM's agents (COS metadata scripts, docker logs) report to Cloud Logging.
gcloud projects add-iam-policy-binding "$PROJECT" --condition=None \
  --member "serviceAccount:$GAME_SA" --role roles/logging.logWriter >/dev/null
gcloud artifacts repositories add-iam-policy-binding citronad --location "$REGION" --project "$PROJECT" \
  --member "serviceAccount:$DEPLOY_SA" --role roles/artifactregistry.writer >/dev/null
# Changing and restarting a VM that runs as citronad-game means acting as it.
# The right on the VM itself is granted by create-vm.sh, once the VM exists.
gcloud iam service-accounts add-iam-policy-binding "$GAME_SA" --project "$PROJECT" \
  --member "serviceAccount:$DEPLOY_SA" --role roles/iam.serviceAccountUser >/dev/null

if ! gcloud iam workload-identity-pools describe github --location global --project "$PROJECT" >/dev/null 2>&1; then
  gcloud iam workload-identity-pools create github --location global --project "$PROJECT" --display-name "GitHub Actions"
fi
CONDITION="assertion.repository_owner=='${OWNER}' && assertion.repository=='${OWNER}/${REPO}'"
if gcloud iam workload-identity-pools providers describe github-provider --location global \
  --workload-identity-pool github --project "$PROJECT" >/dev/null 2>&1; then
  gcloud iam workload-identity-pools providers update-oidc github-provider --location global \
    --workload-identity-pool github --project "$PROJECT" --attribute-condition "$CONDITION"
else
  gcloud iam workload-identity-pools providers create-oidc github-provider --location global \
    --workload-identity-pool github --project "$PROJECT" \
    --issuer-uri https://token.actions.githubusercontent.com \
    --attribute-mapping google.subject=assertion.sub,attribute.repository=assertion.repository,attribute.repository_owner=assertion.repository_owner \
    --attribute-condition "$CONDITION"
fi
gcloud iam service-accounts add-iam-policy-binding "$DEPLOY_SA" --project "$PROJECT" \
  --role roles/iam.workloadIdentityUser \
  --member "principalSet://iam.googleapis.com/${POOL}/attribute.repository/${OWNER}/${REPO}" >/dev/null

echo "Done. ${OWNER}/${REPO} can act as ${DEPLOY_SA}."
echo "deploy.yml workload_identity_provider: ${POOL}/providers/github-provider"
