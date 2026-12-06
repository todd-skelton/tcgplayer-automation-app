# TCGPlayer Automation App

The app is a [Corten](https://github.com/corten-run/corten) server in Rust (`src/`): every screen and background job, over one PostgreSQL database. It serves no JSON API; the `/api` routes were retired ([Retiring the Node JSON routes](docs/node-route-retirement.md)). The repo includes checked-in SQL migrations (`db/migrations`), which the server applies as it starts when `MIGRATE_ON_START` is set, and Docker Compose files for the development database and production. The Node scripts in `scripts/` are tooling only: releases, migrations and the dev database refresh.

Inventory Manager supports background pricing and per-batch publication while entering new stock. See [Inventory intake queue](docs/inventory-intake-queue.md) for handoff, recovery, and rollout safeguards.

Data Management can sync only the products TCGplayer added since the last sync, using per-set counts instead of a full product line pass. See [Sync new products](docs/catalog-sync.md).

## Requirements

- Rust (stable) and the `corten` command at the version `Cargo.lock` pins (`corten --version` says which; `cargo install corten-cli`)
- Node.js 20 (for the `npm run` tooling)
- npm
- Docker Desktop or another Docker runtime for the PostgreSQL dev database and production containers

## Environment

The server uses `DATABASE_URL`. The host-run fallback default is:

```bash
postgresql://postgres:postgres@localhost:5433/tcgplayer_automation
```

That fallback is intended for host-based development against the standalone dev database in `docker-compose.db.yml`.

Optional startup flags:

```bash
DB_STARTUP_RETRIES=30
DB_STARTUP_DELAY_MS=2000
```

Optional EasyPost shipping flags:

```bash
EASYPOST_TEST_API_KEY=your_test_key
EASYPOST_PRODUCTION_API_KEY=your_production_key
```

The shipping exporter uses these server-side keys for direct postage purchase.
The selected EasyPost mode is stored in Shipping Configuration, defaults to
`test`, and falls back to CSV export when the corresponding key is missing.

For local development, keep shared settings such as `DATABASE_URL` in
`.env.local`, put the EasyPost test key in `.env.development.local`, and put
the live EasyPost key for deploys in `.env.production.local`. These files are
gitignored; use `.env.local.example`, `.env.development.local.example`, and
`.env.production.local.example` as the templates.

The server and the npm scripts load environment files by mode (`NODE_ENV`)
without overriding values that are already present in the shell:

```bash
development: .env.development.local, .env.local, .env.development, .env
production: .env.production.local, .env.production, .env
```

## Local Development

```bash
npm run dev
```

That starts the standalone PostgreSQL development container from `docker-compose.db.yml` (host port `5433`), applies the local migrations, and runs `corten dev --port 3000`. Open `http://localhost:3000`; it rebuilds and reloads on every change and reads the same `.env` files. With the database already up, `corten dev --port 3000` alone is enough.

`corten check` runs the formatter, clippy and the tests. Tests that need the dev database are ignored and run with `cargo test -- --ignored`; the parity tests among them compare with the Node app's answers recorded in `tests/fixtures` before it was retired.

Useful commands around local development:

```bash
npm run dev:db:up
npm run dev:db
npm test
```

`npm run dev:db:up` starts only the database, `npm run dev:db` opens `psql` in it, and `npm test` runs the tests of the release scripts. The compose file uses the explicit project name `tcgplayer-automation-db`, so it can run beside the production stack without sharing Docker networks.

## Database Commands

Apply migrations:

```bash
npm run db:migrate
```

It applies the same files the server applies under `MIGRATE_ON_START`, holding the same advisory lock.

Refresh the development database from the running production PostgreSQL container:

```bash
npm run dev:db:refresh
```

The refresh command creates a timestamped backup in `.artifacts/db-backups/` before replacing the development database, and starts the standalone database from `docker-compose.db.yml` if it is not running.

## Production Docker

Merging to `master` runs the GitHub Actions production gate but does not deploy. To request a release to the Linux mini PC from either development machine:

```bash
npm run prod:release
```

The production app is available on the Docker host at `http://127.0.0.1:3001`. Use a trusted HTTPS proxy on that host for remote access.
The production Docker stack reads `.env.production.local`, so production uses
the live EasyPost API on deploy.

The app answers only to `localhost`, IP addresses and the names listed in `HOSTS`; any other `Host` gets 421. When using Tailscale Serve to proxy to `http://127.0.0.1:3001`, set `HOSTS` in `.env.production.local` to the exact HTTPS hostname and restart. Restrict who can reach the app through tailnet policy; `HOSTS` is not authentication.

`prod:release` fast-forwards the dedicated mini PC checkout and runs the guarded update only after the gate passes for the exact `master` commit. `prod:deploy`, `prod:update`, `prod:start`, and `prod:restart` only run from that checkout and require it to be clean and at `origin/master`. Direct Docker Compose commands bypass these guards; do not use them to deploy.

Additional production workflow details are documented in `PRODUCTION_DOCKER.md`.
