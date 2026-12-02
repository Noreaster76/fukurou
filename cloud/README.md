# fukurou cloud app

The web portal: sign-in, admin pages, the visit list, sharing, alerts, and the
device API the Pi's relay talks to. Design: [`../docs/design.md`](../docs/design.md).

- **Server:** Rust — [Axum](https://docs.rs/axum) for HTTP, [sqlx](https://docs.rs/sqlx)
  with SQLite (one file, WAL mode), migrations in `migrations/` (applied
  automatically at startup).
- **Hosting:** [Fly.io](https://fly.io), app `fukurou` → https://fukurou.fly.dev,
  one always-on machine in Newark (`ewr`) with the database on a 1 GB volume.
- **Front end:** SvelteKit (TypeScript) in `web/`, built to static files that
  the Rust server serves. Single-page app; the server returns `index.html` for
  any non-API path.

## Develop

Prerequisites: Rust (`rustup`), Node 24+, Docker (a local bucket),
sqlx-cli.

### The whole app, locally (start here)

```sh
cloud/dev.sh --seed [photo.jpg …]   # first time: sample camera + visits; photos become stills
cloud/dev.sh                        # later runs
```

Open http://localhost:5173 and sign in with the link it prints
(`/api/auth/dev-login?email=dev@example.com&step_up=1`: an admin, passkey check
skipped). It runs a local S3-compatible bucket in Docker
(`dev/compose.yml`), the Rust server on :3000 with `DEV_LOGIN=1`, and the
hot-reloading front end on :5173. Uploads, signed URLs and images work exactly
as in production. Data: `data/dev.db` and a Docker volume. Production is never
touched.

### Workflow (fukurō is in production)

1. Work on a branch, committing in small steps.
2. Try it locally with `cloud/dev.sh`; run the tests (`cargo test`,
   `cd web && npx playwright test`).
3. Once it's been reviewed locally: merge to `main`, push, `fly deploy`
   (and copy `relay/` to the Pi if it changed).

### Pieces separately

```sh
cd cloud
cp .env.example .env                          # local settings (database: data/dev.db)
(cd web && npm install && npm run build)      # front end -> web/build
cargo run                                     # http://localhost:3000
```

For front-end work with hot reload, run `npm run dev` in `web/` as well and
open http://localhost:5173 — it forwards `/api` and `/healthz` to the Rust
server on :3000.

## Database queries

Queries use sqlx's macros (`sqlx::query!`, `query_as!`, `query_scalar!`), which
check the SQL against the real schema **at compile time**: wrong column names,
types or NULL-handling are build errors. Builds without a database (Docker,
CI) use the saved metadata in `.sqlx/` (`SQLX_OFFLINE=true`).

After adding or changing a query or migration:

```sh
cd cloud
sqlx migrate run          # bring data/dev.db up to date (sqlx-cli: cargo install sqlx-cli --no-default-features --features sqlite,rustls)
cargo sqlx prepare        # refresh .sqlx/ — commit it with the change
```

SQLite's query analysis sometimes can't prove a column is non-NULL (notably
`id` in `RETURNING id` or some lookups); assert it with `AS "id!"`.

## Test

```sh
cd cloud
set -a; . ./.env; set +a
cargo test                      # Rust: each test gets its own throwaway SQLite database
cd web
npm run check                   # TypeScript / Svelte type check
npm run test:e2e                # Playwright: real browser (desktop + phone)
                                # against the built app + Rust server
```

Playwright needs its browser once: `npx playwright install chromium`.

## Alerts

A brand-new visit alerts everyone who opted in for that camera (the Alerts
card: **Email me** and/or **Notifications on this device**; off by
default), at most **once per person per camera per rolling 24 hours** —
later visits are counted and mentioned in the next alert. Links go to the
visit (`/#visit-N`) and need a sign-in. Push uses Web Push with a VAPID key
(`VAPID_PRIVATE_KEY` in `fly secrets`; make one with
`fukurou-cloud generate-vapid-key`); subscriptions are accepted only for the
major push services. On iPhone/iPad, notifications work once fukurō is added
to the Home Screen (the site is an installable web app).

## Live view

**Watch live** on the Visits page asks the Pi to stream. The Pi's relay
keeps a long poll open to this app (`GET /api/device/live`, outbound like
everything else), so it hears at once. It runs ffmpeg on Frigate's restream
— video copied as is (the camera sends a keyframe every 2 s), audio
converted to AAC — and uploads 2-second MPEG-TS chunks. This app keeps only
the last six in memory (nothing is recorded or stored) and serves them as
HLS to signed-in viewers: hls.js, or natively on iPhone. Viewers renew
their interest every 15 s; about 45 s after the last one leaves, the relay
stops. Delay: roughly 5–10 s. Locally, `dev.sh` runs the relay with a
test pattern (`RELAY_LIVE_SOURCE=lavfi:…`) in place of a camera.

## Camera health

The Pi's relay checks in every minute, saying whether Frigate is receiving
video. The Visits page shows each camera's status (working / no video /
offline). When a camera has had no video for an hour, every active admin is
emailed — telling a silent Pi apart from a camera without video — at most
**once per outage and once a day**.

## Storage budget and pinning

Clips and stills live in the bucket under a **budget** (default 10 GB;
admins change it in the Storage panel, 1–1000 GB). At startup and hourly the
server deletes the **oldest unpinned** media until usage fits
(`src/retention.rs`); visits stay listed even when their media are gone.
Anyone signed in can **pin** a clip or still to keep it forever; if pins
alone exceed the budget, nothing pinned is deleted and admins see a warning.

## Backups (Litestream)

The server runs under [Litestream](https://litestream.io) (`litestream.yml`,
`docker-entrypoint.sh`), which streams every database change to the private
Tigris bucket (`litestream/fukurou.db`) once a minute, with a daily snapshot
and **30 days** of history — so the database can be restored to any point in
the last month, losing at most about a minute of changes.

- **Lost or replaced volume:** nothing to do. At boot, an empty `/data` is
  restored from the bucket automatically before the server starts.
- **Check it's running:** `fly logs` shows `replicating to … bucket=fukurou-media`
  at startup.
- **Test a restore** (to a scratch file; the live database is untouched):
  ```sh
  fly ssh console -C "sh -c 'unset AWS_ENDPOINT_URL_S3; litestream restore -config /app/litestream.yml -integrity-check full -o /tmp/restored.db /data/fukurou.db'"
  ```
- **Point-in-time restore:** add `-timestamp 2026-11-29T12:00:00Z` to the
  command above, then (with the app stopped) put the file in place of
  `/data/fukurou.db`.

Fly quirk: after `fly storage create`, the bucket's secrets were listed as
deployed but never reached the machine (the server ran without Litestream).
Re-setting any one of them — e.g. `fly secrets set BUCKET_NAME=fukurou-media`
— pushed the whole set. If the startup logs lack `replicating to`, check that.

## Sign-in and admin commands

Access is invite-only (see `src/auth.rs`): "Sign in with Google" checks the
verified email address against `app_user`; anything else lands on
`/not-invited`. Sessions are server-side (SQLite `session` table) behind an
`HttpOnly`, `SameSite=Lax` (and, in production, `Secure`) cookie, and every
state-changing API request must come from our own origin.

People without a Google account can sign in with a **6-digit code by email**
(`src/email_login.rs`): 10-minute codes, stored only as keyed hashes, 5
guesses per code, 3 codes per user per 15 minutes, per-IP limits, and the same
answer whether or not an address is invited.

**Email** goes out through the Gmail API from the owner's account
(`src/email.rs`): an admin clicks **Connect Gmail** on the home page once,
granting send-only access; the refresh token is stored encrypted with
`APP_SECRET_KEY`. Outside production the `log` backend writes emails to the
server log instead (`EMAIL_BACKEND=gmail|log` overrides).

Create or promote an admin (the first one, or a recovery) from a terminal:

```sh
# production
fly ssh console -C "/app/docker-entrypoint.sh /app/fukurou-cloud create-admin you@example.com"
# local
cargo run -- create-admin you@example.com
```

Cameras and the Pi's upload credential (same `fly ssh console` form):

```sh
fukurou-cloud create-camera owl-box Owl box     # once per camera
fukurou-cloud issue-device-token owl-box        # prints an fkd_… token ONCE → Pi's .env
fukurou-cloud revoke-device-tokens owl-box      # e.g. if a Pi is lost
```

The Pi's relay uses the token for the device API (`src/device_api.rs`):
create/update a visit, get a signed upload URL (the server picks the object
key, under the camera's prefix), upload straight to the bucket, then register
the file — which the server verifies in the bucket (and size-limits) before
recording it. Signed-in people see visits via `GET /api/visits`.

Lost an admin's passkey? `reset-passkeys you@example.com` (same way) removes
all of their passkeys; the next admin action walks them through enrolling a
new one.

Day to day, admins manage people at **/admin/users** ("Manage users" on the
home page): invite (optionally emailing an invitation), switch roles,
deactivate or reactivate. Changes need a passkey check; nobody can deactivate
themselves, and the last admin can't be demoted or removed.

Locally (never in production), `DEV_LOGIN=1` enables
`/api/auth/dev-login?email=…`, a Google-free sign-in used by the tests
(`&step_up=1` also marks the session as passkey-checked).

## Deploy

```sh
cd cloud
fly deploy          # builds the Dockerfile on Fly's builders, rolls out
fly logs            # server logs
fly status          # machine health
fly ssh console     # shell on the machine (database: /data/fukurou.db)
```

The image (`Dockerfile`) has three stages: build the front end, build the
Rust binary, copy both into a slim Debian image. `docker-entrypoint.sh` takes
ownership of the `/data` volume, then drops root and runs the server as the
unprivileged `app` user. Configuration is environment variables (see
`src/config.rs`): `DATABASE_URL`, `PORT`, `APP_ENV=production` (enables
HSTS), `PUBLIC_URL`, `WEB_DIR` — set in `fly.toml` `[env]`. Secrets go in
`fly secrets`:

- `GOOGLE_CLIENT_ID`, `GOOGLE_CLIENT_SECRET` — the Google Cloud OAuth client.
- `VAPID_PRIVATE_KEY` — signs Web Push notifications (base64url P-256 key).
- `APP_SECRET_KEY` — 32 random bytes, base64 (`openssl rand -base64 32`);
  losing it only means reconnecting Gmail.
- `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_ENDPOINT_URL_S3`,
  `AWS_REGION`, `BUCKET_NAME` — the private Tigris bucket `fukurou-media`,
  set by `fly storage create` (billed on the Fly invoice).
