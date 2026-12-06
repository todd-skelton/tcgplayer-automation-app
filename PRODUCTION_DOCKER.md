# Production Docker Deployment

The production stack is three containers: an nginx proxy on `127.0.0.1:3001`, PostgreSQL, and the app, a Corten (Rust) server that serves every screen and JSON route, runs every background job and applies the SQL migrations as it starts (`MIGRATE_ON_START`). `docs/prod-cutover.md` records how it moved there from the Node app.

## Quick Start

Merge the change to `master`. GitHub Actions runs the production release gate, and a systemd timer on the mini PC releases the latest `master` commit once its gate passes. To release manually from any checkout on the XPS or mini PC:

```bash
npm run prod:release
```

`prod:release` uses the dedicated deployment checkout on the Linux mini PC, connecting through the SSH alias `minipc` when run off-host. It fast-forwards a clean `master` checkout and runs the cached production update there. It shares the automatic release lock but bypasses the GitHub gate, so use it deliberately. `npm run prod:release -- --check` verifies the target without updating it. Develop in a separate checkout or worktree on the mini PC.

`prod:deploy`, `prod:update`, `prod:start` and `prod:restart` refuse to run outside the dedicated mini PC checkout, use the mini PC's local Docker socket, and require a clean checkout matching `origin/master`. `prod:deploy`, `prod:update` and `prod:start` also require `.env.production.local` to set every job's switch (`scripts/cortenSwitches.mjs`).

## Automatic Releases

The mini PC checks about every 90 seconds for a successful `Production release gate` run for the exact latest `master` commit. It reads public GitHub workflow results without credentials. GitHub does not connect to production; the build, migration, and traffic switch run on the mini PC. If a newer commit supersedes a candidate, the newer commit must pass its own gate. The timer leaves a stopped stack stopped and does not blindly retry a failed release of the same commit.

From the production checkout, install and enable the timer as the deployment operator (who must be able to use Docker):

```bash
sudo install -m 0644 deploy/systemd/tcgplayer-automation-deploy@.{service,timer} /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now "tcgplayer-automation-deploy@$(id -un).timer"
```

The actual deploy result is in `journalctl -u "tcgplayer-automation-deploy@$(id -un).service"`; a green GitHub run is the gate, not confirmation that the host made the switch. To pause automatic releases for maintenance, disable and stop the timer and let any running release finish before using the direct `prod:*` commands:

```bash
sudo systemctl disable --now "tcgplayer-automation-deploy@$(id -un).timer"
```

## Releases Without Downtime

The app runs in one of two slots, blue (`web-blue`) or green (`web-green`). `prod:deploy` (no-cache build) and `prod:update` (cached build) release the same way:

1. Build the image while the running slot keeps serving. A failed build changes nothing.
2. Start the idle slot, which applies pending migrations, and wait for its health check (`/health/ready`).
3. Point the proxy at the new slot and reload nginx. Requests already in flight finish on the old slot.
4. Stop the old slot after its in-flight requests finish.

If the new slot never becomes healthy, the release stops it and the old slot keeps serving.

`deploy/nginx/active/active.conf` records which slot receives traffic. It is written by the release and ignored by git; `http://127.0.0.1:3001/proxy-health` names the slot.

### Migrations

While the new slot migrates, the old slot is still serving against the migrated schema. The release only keeps it serving when that is safe:

- With no pending migrations, the old slot always keeps serving.
- Each pending migration must start with an `-- online: <why the running release keeps working>` line, and must not drop or rename a table or column, change a column type, set `NOT NULL`, or add a `NOT NULL` column without a default.
- Otherwise the release stops the old slot before migrating, and the app is down until the new slot is healthy, about half a minute.

Mark a migration online only when the previous release keeps working against it: adding tables, adding nullable or defaulted columns, adding indexes, and widening constraints usually qualify. Split a breaking change into an online expand migration now and the contracting migration in a later release.

The app holds an advisory lock while it migrates, so two slots never apply a migration at once. A failed migration stops the server before it serves, which the release sees as an unhealthy slot.

## Configuration

`.env.production.local` (read by both slots) sets each job's switch:

```bash
SELLER_ORDER_HISTORY_WORKER=1
PRICING_WORKER=1
CONTINUOUS_PRICING_SCHEDULER=1
SLAB_EVIDENCE_WORKER=1
PUBLICATION_WORKER=1
MIGRATE_ON_START=1
```

For remote access, use a trusted HTTPS proxy such as Tailscale Serve on the Docker host, pointing at `http://127.0.0.1:3001`. Set `HOSTS` to the exact name the proxy serves. The app rejects other named `Host` values with `421`, but this is not authentication; restrict access at the HTTPS proxy or tailnet policy and do not publish the app to the internet.

The production compose file sets:

```bash
DATABASE_URL=postgresql://postgres:postgres@postgres:5432/tcgplayer_automation
SELLER_PORTAL_WRITES_ENABLED=true
```

Seller Portal posts (prices, quantities, staged pricing imports) change the live store. The app refuses them, and its publication worker claims nothing, unless `SELLER_PORTAL_WRITES_ENABLED=true`. Only this compose file sets it; development never does, so a local pricing run that plans a publication leaves it planned.

## Commands

```bash
npm run prod:release
npm run prod:deploy
npm run prod:update
npm run prod:start
npm run prod:stop
npm run prod:restart
npm run prod:logs
npm run prod:status
npm run prod:shell
npm run prod:clean
```

- `prod:stop`, `prod:logs`, `prod:status`, `prod:shell` and `prod:clean` remain unguarded for operational use.
- The direct start and update commands check the commit, so a detached `HEAD` at `origin/master` is allowed in the production checkout. `prod:release` requires the deployment checkout to be on `master` so it can fast-forward it.

Direct Docker Compose commands bypass the host and source guards. Use them only for inspection:

```bash
docker compose -f docker-compose.prod.yml --profile "*" logs -f
docker compose -f docker-compose.prod.yml --profile "*" ps
```

The app slots sit behind compose profiles, so pass `--profile "*"` to include them. Release through `npm run prod:release` rather than `up --build`, which would not switch the proxy.

## Refresh Dev Data From Production

```bash
npm run dev:db:refresh
```

This backs up the standalone development database (`docker-compose.db.yml`) to `.artifacts/db-backups/`, recreates it with the local migrations, and restores production's data into it.

## Persistence

PostgreSQL data is stored in the named Docker volume `postgres-data`. The app logs to its container (`npm run prod:logs`).

Use a PostgreSQL custom-format logical dump (`pg_dump -Fc`) and restore it into a fresh database when moving hosts. Backups contain provider credentials: encrypt them and limit access. Before the final dump, drain pending marketplace writes and stop both the source proxy and app slots while leaving PostgreSQL running. Run no destination production workers until the source app is stopped and the restore has been verified. Once the destination accepts writes, the source database is stale and must not be restarted as a quick rollback.

## Troubleshooting

```bash
npm run prod:status
npm run prod:logs
```

Clean rebuild:

```bash
npm run prod:clean
npm run prod:deploy
```

If port `3001` is already in use, free it before deploying. The release script checks traffic through this port.
