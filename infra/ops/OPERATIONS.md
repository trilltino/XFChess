# Operations

| Path | Responsibility |
| --- | --- |
| `scripts/` | Separate provisioning, committed releases, rollback and shared SSH/Linux helpers |
| `services/backend/`, `staging/` | Native systemd services and environment/proxy templates |
| `nginx/` | Shared public routes, streaming, TLS and per-IP rate limits |
| `monitoring/` | Private Prometheus, Grafana, Alertmanager and rule tests |
| `backup/` | SQLite snapshots, age encryption, offsite upload and stopped-service restore |
| `docs/` | Hosted verification, website deployment and recovery |

[Environments](docs/ENVIRONMENTS.md), [capacity](docs/CAPACITY.md) and
[reliability objectives](docs/RELIABILITY.md) describe cross-cutting operating constraints.

## Server setup

Confirm the VPS fingerprint through a trusted channel and add it to OpenSSH's
known hosts. Scripts use strict host checking, an existing identity and BatchMode;
they never regenerate keys or bypass authentication prompts. An encrypted identity
can be used through an SSH agent.

```powershell
powershell -File infra\ops\scripts\provision.ps1 -Server 178.104.55.19
```

Provisioning installs Linux build/backup dependencies and restricted operator
accounts. It preserves existing firewall rules and root SSH authentication. Finish
these once per server:

1. Install the workspace-compatible Rust stable toolchain for `xfchess`, with
   `CARGO_HOME=/opt/xfchess/.cargo` and `RUSTUP_HOME=/opt/xfchess/.rustup`.
2. Create `/opt/xfchess/.env` from [backend/.env.example](backend/.env.example).
   Set real keys and match every chain endpoint, program and mint to one network.
   The template uses devnet; `APP_ENV=production` controls application security.
   Keep the file root-owned and mode 600; systemd passes its environment to `xfchess`.
3. For a new server, install `nginx/{routes,proxy}.conf` as
   `/etc/nginx/snippets/xfchess-{routes,proxy}.conf`, install
   `xfchess_rate_limit.conf` under `/etc/nginx/conf.d/`, and enable
   `nginx-http.conf` as `/etc/nginx/sites-enabled/xfchess`. Remove Ubuntu's default
   site only if it conflicts. Run `nginx -t` before reloading.
4. Point the site's DNS to this VPS. Obtain a certificate using
   `certbot certonly --webroot -w /var/www/certbot -d xfchess.com` and enable
   the distribution's certbot renewal timer. The release installs the HTTPS site.
5. Allow SSH and 80/443 in the Hetzner/host firewall. Keep 8090, 9100, 9090,
   9093 and 3000 private. A single native node exporter should listen on
   `127.0.0.1:9100`; monitoring does not install a duplicate exporter.
6. Install Docker and Compose v2+ using supported distribution/vendor packages.
   The existing VPS uses standalone Compose; both standalone and plugin work.

## Releases

```powershell
powershell -File infra\ops\scripts\deploy.ps1 -Server 178.104.55.19 -Domain xfchess.com
powershell -File infra\ops\scripts\rollback.ps1 -Server 178.104.55.19
```

Every game with money on it is analysed by Stockfish on the server. Without a working
engine no game gets a result and every tournament prize stays held, so a new server needs:

```sh
apt-get install -y stockfish
printf '#!/bin/sh\nexec nice -n 15 /usr/games/stockfish "$@"\n' > /usr/local/bin/xfchess-stockfish
chmod 755 /usr/local/bin/xfchess-stockfish
```

and `STOCKFISH_PATH=/usr/local/bin/xfchess-stockfish` with `AC_WORKERS=1` in `/opt/xfchess/.env`.
The engine then uses one processor at low priority. Each position gets the same fixed
amount of work (`AC_NODES`, default 1,000,000) and its best 5 moves are kept (`AC_MULTIPV`),
so a busy server gives the same answer as an idle one. On the live server that is about
3.6 seconds a position, roughly 5 minutes for a 40-move game. Games are checked in order
of need: tournament games, then wagers by size, then free games. Every engine result is
kept in `anticheat_analyses`, so a game can be judged again later with the same numbers.
Above about 32 players per event, move the analysis to a second small server.

Tournament prizes are released only once every game has a result. A game the analysis
could not check, one sent to review or flagged, and one the players ended early hold the
event until you decide under **Held prizes** in the admin panel. Large events (5 SOL or
500 USDC and up) also wait 48 hours and need your approval. The alerts
`AntiCheatGamesNotChecked` and `PrizesHeldForDecision` say when something waits for you.

The anti-cheat rules and thresholds are in the private repository `xfchess-anticheat`.
Clone it to `~/.xfchess/anticheat`, or pass `-DetectorRepo`. `deploy.ps1` adds its last
commit to the release in place of the public placeholder, and a production server refuses
to start without it. To change the rules, commit there and deploy again.

Both commands require the deployment identity authorized for root. The restricted
`deploy` user is for status/logs/restarts and monitoring tunnels, not provisioning
or release installation. Override `-IdentityFile` when needed.

Deployment refuses a dirty checkout, archives HEAD, builds the website locally
and the locked backend on Linux, then snapshots databases before activation.
One server lock serializes deployment and rollback. `/opt/xfchess/current` selects
`releases/<id>`; the stable binary and web paths link into it. Readiness, JSON
health, the build commit and public HTTPS readiness must pass. Failed activation
restores the preceding release/configuration. Database migrations are not reversed.

The first upgrade imports the old installation as a `legacy-*` release. First
installation supports an empty binary/web layout. Release directories, incoming
archives and private pre-release snapshots remain available for inspection; prune
only releases outside `current`/`previous`/`ops` and recovery points you have retired.
The `ops` link retains the latest recovery tools across application rollbacks;
an existing tooling directory is preserved before replacing it with that link.
See [rollback and database recovery](docs/ROLLBACK_GUIDE.md).

## Android releases

Every `v*` tag builds the Android app next to the desktop installers (`.github/workflows/release.yml`):

1. The `android` job builds the arm64 game library, assembles the APK signed with the release keystore, checks the signature is not a debug one, and attaches `XFChess-android-arm64-<version>.apk` to the GitHub release. The tag sets both `versionName` and `versionCode`.
2. For final tags (no `-` in the name), the `android-dapp-store` job waits for approval in the `dapp-store` environment, then publishes that same APK to the Solana dApp Store with `dapp-store-cli`. Store review takes a few days; pre-release tags never reach the store.

`just release` waits for every job except the store upload and fails if the Android build fails.

Store review means an older app stays installed for days after a backend change. To stop outdated apps from wagering once the store has approved the new version, set the backend's `MIN_CLIENT_VERSIONS` (for example `android=0.2.0`) and restart it. The client reads it from `GET /api/client/policy`; below the minimum it keeps casual and offline play and shows "Update required" in place of the wagered options.

One-time setup:

| What | Where |
|---|---|
| Release keystore, base64 | secret `ANDROID_KEYSTORE_B64`, plus `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD` |
| dApp Store API key and publisher keypair (JSON array) | secrets `DAPP_STORE_API_KEY`, `DAPP_STORE_KEYPAIR_JSON` |
| Privy Android app client id | secret `XFCHESS_PRIVY_CLIENT_ID` |
| Approval before store upload | GitHub environment `dapp-store` with a required reviewer |
| Digital Asset Links | `scripts/build/android-assetlinks.ps1 -Apk <release apk>`, then deploy the website |

Backend changes must keep working with the previous app release for at least 7 days; a change that cannot ships behind `MIN_CLIENT_VERSIONS`. There is no store rollback: undo a bad Android release by tagging a new, higher version built from the reverted code.

Every store update must be signed by the same keystore. Keep two offline copies of it and its passwords; losing it means the app can never be updated in place.

## Monitoring and backups

Local monitoring: `bash infra/ops/monitoring/setup-local.sh`. Production monitoring:
`bash /opt/xfchess/ops/monitoring/setup.sh`, or deploy with `-UpdateMonitoring`.
Back up the existing Grafana data volume before upgrading from the older stack;
application release rollback does not downgrade monitoring databases. See the
[Grafana upgrade guide](https://grafana.com/docs/grafana/latest/upgrade-guide/).

All dashboards bind loopback. Forward them with
`ssh -N -L 3000:127.0.0.1:3000 -L 9090:127.0.0.1:9090 deploy@SERVER`.
Grafana's password stays in `/opt/xfchess/monitoring/.env` on the server. Optional Telegram settings in that
file enable delivery; absent settings leave alerts visible in Alertmanager.

Set `BACKUP_AGE_RECIPIENT`, `BACKUP_REMOTE` and `RCLONE_CONFIG` in the backend env.
Make rclone credentials readable by `xfchess`; keep the age private identity
offline. Deployment installs the backup units and enables the timer when the
backup settings exist. It runs at 03:17 UTC with up to ten minutes of jitter;
encrypted local copies default to 14 days. Offsite retention belongs to the bucket.
After a verified encrypted backup, retire the old root cron entry invoking
`/opt/xfchess/backup.sh`; it predates encrypted backups. JSONL/archive data and the
secret environment need their own recovery policy; this timer covers SQLite only.

## Validation

```bash
docker run --rm -v "$PWD/infra/ops:/work:ro" debian:bookworm-slim bash -c \
  'apt-get update -qq && apt-get install -y -qq python3 sqlite3 age nginx openssl >/dev/null && python3 /work/tests/integration.py'
docker run --rm --network none --entrypoint promtool -v "$PWD/infra/ops/monitoring:/etc/prometheus:ro" \
  prom/prometheus:v3.15.0 test rules /etc/prometheus/tests/rules.yml
```

The Linux fixture refuses to run outside a disposable root Docker container.
See [the validation coverage](docs/VALIDATION.md),
[website deployment](docs/WEBSITE_DEPLOYMENT.md) and
[the hosted checklist](docs/HOSTED_BACKEND_CHECKLIST.md).
