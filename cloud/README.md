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

Prerequisites: Rust (`rustup`), Node 24+. (Docker only for building the
production image locally.)

```sh
cd cloud
cp .env.example .env                          # local settings (database: data/dev.db)
(cd web && npm install && npm run build)      # front end -> web/build
cargo run                                     # http://localhost:3000
```

For front-end work with hot reload, run `npm run dev` in `web/` as well and
open http://localhost:5173 — it forwards `/api` and `/healthz` to the Rust
server on :3000.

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

## Sign-in and admin commands

Access is invite-only (see `src/auth.rs`): "Sign in with Google" checks the
verified email address against `app_user`; anything else lands on
`/not-invited`. Sessions are server-side (SQLite `session` table) behind an
`HttpOnly`, `SameSite=Lax` (and, in production, `Secure`) cookie, and every
state-changing API request must come from our own origin.

Create or promote an admin (the first one, or a recovery) from a terminal:

```sh
# production
fly ssh console -C "/app/docker-entrypoint.sh /app/fukurou-cloud create-admin you@example.com"
# local
cargo run -- create-admin you@example.com
```

Locally (never in production), `DEV_LOGIN=1` enables
`/api/auth/dev-login?email=…`, a Google-free sign-in used by the Playwright
tests.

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
HSTS), `WEB_DIR` — set in `fly.toml` `[env]`; secrets go in `fly secrets`.
