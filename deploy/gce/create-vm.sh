#!/usr/bin/env bash
# Create (or update the metadata of) a Citronad game server VM on GCE.
#
#   deploy/gce/create-vm.sh <image-tag>
#
# The VM runs Container-Optimized OS; cloud-init.yaml starts one container of the
# server image per room (ROOMS, default 3) under systemd. Room name, capacity and match rules come from the official config
# built into the image (crates/server/config/official.toml). Stop the VM when nobody plays (it is billed while running):
#   gcloud compute instances stop citronad-eu --zone europe-west1-b
set -euo pipefail

TAG="${1:?usage: create-vm.sh <image-tag>}"
PROJECT="${PROJECT:-citronad-game}"
ZONE="${ZONE:-europe-west1-b}"
VM="${VM:-citronad-eu}"
MACHINE="${MACHINE:-e2-small}"
IMAGE="europe-west1-docker.pkg.dev/${PROJECT}/citronad/citronad-server:${TAG}"
MANAGER_URL="${MANAGER_URL:-https://server-manager.citron.ad}"
# Rooms on the VM, always running (1 to 10, see cloud-init.yaml).
ROOMS="${ROOMS:-3}"
HERE="$(cd "$(dirname "$0")" && pwd)"

# The identity the server proves to the manager (RANKED_IDENTITY=gcp), created by
# bootstrap.sh. Trust it there with
#   STORE=firestore FIRESTORE_PROJECT="$PROJECT" bun scripts/add-identity.ts "$SA_EMAIL" official
SA_EMAIL="citronad-game@${PROJECT}.iam.gserviceaccount.com"
DEPLOY_SA="github-deploy@${PROJECT}.iam.gserviceaccount.com"
if ! gcloud iam service-accounts describe "$SA_EMAIL" --project "$PROJECT" >/dev/null 2>&1; then
  echo "$SA_EMAIL does not exist: run deploy/gce/bootstrap.sh first" >&2
  exit 1
fi

METADATA="citronad-image=${IMAGE},citronad-manager-url=${MANAGER_URL},citronad-rooms=${ROOMS}"

# Game ports: raw UDP for desktop clients, WebTransport (QUIC, UDP) for browsers;
# two per room, for up to 10 rooms. An existing rule is widened to the range.
if gcloud compute firewall-rules describe citronad-game --project "$PROJECT" >/dev/null 2>&1; then
  gcloud compute firewall-rules update citronad-game --project "$PROJECT" --rules udp:5000-5019
else
  gcloud compute firewall-rules create citronad-game --project "$PROJECT" \
    --network default --direction INGRESS --action ALLOW \
    --rules udp:5000-5019 --target-tags citronad-game --source-ranges 0.0.0.0/0
fi

if gcloud compute instances describe "$VM" --zone "$ZONE" --project "$PROJECT" >/dev/null 2>&1; then
  gcloud compute instances add-metadata "$VM" --zone "$ZONE" --project "$PROJECT" \
    --metadata "$METADATA" --metadata-from-file user-data="$HERE/cloud-init.yaml"
  CURRENT_SA="$(gcloud compute instances describe "$VM" --zone "$ZONE" --project "$PROJECT" --format='value(serviceAccounts[0].email)')"
  if [ "$CURRENT_SA" != "$SA_EMAIL" ]; then
    echo "NOTE: $VM runs as $CURRENT_SA, not $SA_EMAIL. Switch it (the VM must be stopped):"
    echo "  gcloud compute instances stop $VM --zone $ZONE --project $PROJECT"
    echo "  gcloud compute instances set-service-account $VM --zone $ZONE --project $PROJECT --service-account $SA_EMAIL --scopes https://www.googleapis.com/auth/devstorage.read_only,https://www.googleapis.com/auth/logging.write"
    echo "  gcloud compute instances start $VM --zone $ZONE --project $PROJECT"
  fi
  echo "Metadata updated. New image: sudo systemctl restart 'citronad@*' (on the VM). Unit or room count changes: restart the VM."
else
  gcloud compute instances create "$VM" --zone "$ZONE" --project "$PROJECT" \
    --machine-type "$MACHINE" \
    --image-family cos-stable --image-project cos-cloud \
    --boot-disk-size 10GB --boot-disk-type pd-standard \
    --tags citronad-game \
    --service-account "$SA_EMAIL" \
    --scopes https://www.googleapis.com/auth/devstorage.read_only,https://www.googleapis.com/auth/logging.write \
    --metadata "$METADATA" --metadata-from-file user-data="$HERE/cloud-init.yaml"
fi

# CI (.github/workflows/deploy.yml) may change and restart this VM, and nothing else in Compute.
gcloud compute instances add-iam-policy-binding "$VM" --zone "$ZONE" --project "$PROJECT" \
  --role roles/compute.instanceAdmin.v1 --member "serviceAccount:${DEPLOY_SA}" >/dev/null
