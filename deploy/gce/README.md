# Game server on GCP (GCE)

Status: moved to project `citronad-game` and `citron.ad` on 2026-11-29, not
verified there yet. Earlier, in the old project: image built on Cloud Build,
VM registered with the manager, a browser joined over the internet
(WebTransport), SIGTERM unregistered cleanly.

The game server needs inbound UDP, so it runs on a Compute Engine VM, not
Cloud Run. The VM runs Container-Optimized OS; `cloud-init.yaml` installs a
systemd template unit, `citronad@<i>`, and starts one container per room
(instance metadata `citronad-rooms`, set from `ROOMS`, default 3). Each pulls
the image named in the instance metadata and runs with host networking.

Room `i` listens on UDP `5000+2i` (raw UDP, desktop) and `5001+2i`
(WebTransport, browsers). The firewall and the VM open `5000-5019`: 10 rooms
at most. Every room is always running: placement fills one room to 80% before
it sends anyone to an empty one (`docs/to_handle/matchmaking-elo.md`), and an
empty room costs little.

## Set up a project (once)

In this order: `deploy/gce/bootstrap.sh` (APIs, the `citronad` registry, the
`citronad-game` and `github-deploy` service accounts, GitHub's Workload
Identity pool), the manager (`server-manager/README.md` § Ranked mode in
production), the first image below, `create-vm.sh`, then the official identity
(§ Official ranked status). In another project, put the project number that
`bootstrap.sh` prints into `deploy.yml` (`workload_identity_provider`).

## Build the image

From the repo root (about 7-8 min on `E2_HIGHCPU_8`, a few cents per build):

```
gcloud builds submit --project citronad-game --region europe-west1 \
  --config cloudbuild.server.yaml --substitutions=_TAG=$(git rev-parse --short HEAD) .
```

## Create or update the VM

```
deploy/gce/create-vm.sh <image-tag>
```

The room name, capacity, match rules (five last-standing rounds) and bots are the official config built into
the image (`crates/server/config/official.toml`); change them there and ship a
new image.

Idempotent: creates or widens the `citronad-game` firewall rule (udp:5000-5019 to the
`citronad-game` tag), then creates the VM (`citronad-eu`, `e2-small`,
`europe-west1-b`) or updates its metadata, and lets `github-deploy` administer
that VM only. After a metadata update,
`sudo systemctl restart 'citronad@*'` on the VM picks up a new image; changes
to `cloud-init.yaml` or to `ROOMS` need a VM restart.

The advertised host is the VM's ephemeral external IP, read at every service
start, so no reserved static IP is billed. The IP changes when the VM is
stopped and started; the server re-registers with the new one.

## Deploy from CI

The `server` job in `.github/workflows/deploy.yml` runs on every release (with the client
builds): it builds `Dockerfile.server` on the runner (layers cached in the Actions cache),
pushes `citronad-server:<sha of the client-v* tag>`, sets the VM's `citronad-image` metadata,
stops and starts the VM (live games are dropped, the ephemeral IP changes, and a VM that was
stopped is left running), then waits for
every room (`citronad-rooms`) to reappear as `ranked` and `official` in the manager, failing
the job otherwise. A VM created before rooms existed needs one `create-vm.sh` run first.
Auth is keyless: GitHub's OIDC token is exchanged through the `github` Workload Identity
pool for `github-deploy`; the pool accepts this repository only (`bootstrap.sh`). The manual
route above still works. A manual run of the workflow (`workflow_dispatch`) redeploys the
latest `client-v*` tag.

## Official ranked status (no secret)

The unit starts the server with `RANKED_IDENTITY=gcp`: at every registration it asks
the metadata server for an ID token of the VM's service account (`citronad-game`,
created by `create-vm.sh`) and the manager checks it against its allowlist. Nothing is
stored in GitHub, Secret Manager or instance metadata. One-time setup:

1. Manager: set `IDENTITY_AUDIENCE=https://server-manager.citron.ad` (must equal the
   VM's `citronad-manager-url`) and redeploy it.
2. Trust the account:
   `STORE=firestore FIRESTORE_PROJECT=citronad-game bun scripts/add-identity.ts citronad-game@citronad-game.iam.gserviceaccount.com official`
   (in `server-manager/`).
3. An existing VM must switch service account while stopped; `create-vm.sh` prints the
   exact commands when it finds a mismatch. Then `sudo systemctl restart 'citronad@*'`
   (or restart the VM, as `cloud-init.yaml` changed).

Check `curl https://server-manager.citron.ad/api/rooms`: every room of the VM should say
`"ranked":true,"official":true`. The rooms share the VM's key id; a join ticket names its
room, so it works on that room only. The server logs `Registered as a ranked server` and
warns if the manager only trusts it as a community server.

The service account holds one
role, `roles/artifactregistry.reader` on the `citronad` repository (`create-vm.sh` grants
it); without it the image pull is denied and the unit crash-loops. Set
`IDENTITY_AUDIENCE` once with `gcloud run services update server-manager --update-env-vars`;
later manager deploys keep it.

## Run and stop

```
gcloud compute instances start citronad-eu --zone europe-west1-b --project citronad-game
gcloud compute instances stop  citronad-eu --zone europe-west1-b --project citronad-game
```

Logs: `gcloud compute ssh citronad-eu --zone europe-west1-b --project citronad-game --command "sudo journalctl -u 'citronad@*' -f"` (one room: `-u citronad@0`).

## Cost

- `e2-small` running: about $0.02/hour (~$13/month if left on). Measured load:
  about 5% CPU with 5 bots and no players, 6 MB RAM.
- Stopped: only the 10 GB standard disk, about $0.40/month.
- Egress: billed per GB; a 10-player game at 120 Hz is small, but nothing caps
  it. Raw UDP is unauthenticated, so a spoofed hello can make the server send
  replication to a victim address until the session lease expires. Set a
  billing budget alert before leaving a server up for strangers.
- Cloud Run manager: scales to zero, max 1 instance; pennies.

## Notes

- Room `i` serves `/debug/stats` and `/healthz` on the VM's `127.0.0.1:9100+i`.
- COS drops inbound traffic at the host firewall by default; the unit opens
  UDP 5000-5019 with `iptables` before starting a container.
- Each container is capped at 512 MB; three of them fit the 2 GB of an
  `e2-small`. More rooms may need a bigger `MACHINE`.
- Self-signed WebTransport certificates live at most 14 days; the server
  exits after 12 days at the first moment no human is connected (hard limit
  24 h later) and systemd restarts it with a fresh certificate and hash.
