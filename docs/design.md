# fukurō — system design

Status: **in production** since 2026-11-30 (first invited users). This
document describes the system as built; decisions are dated in
[Decided](#decided). It started as a plan on 2026-11-25.

## 1. What it is

A self-hosted replacement for the Green Backyard app for one (or a few)
nest-box cameras:

- A **Raspberry Pi at home** ingests the camera, records activity, and is the
  only thing that talks to the camera.
- A **small cloud app** lets invited people see visits (clips and stills),
  watch live, get alerts, and share clips — without anyone (including us) ever
  needing a way *into* the home network.

Each installation is a **separate copy**: one home site, one cloud app, one
set of users. Another organization would deploy its own Pi and cloud app from
this repository. No multi-tenancy.

### Goals

- Excellent security: no component becomes a path into the home network.
- Cheap: **≤ $15/month** of cloud spend (actual: a few dollars).
- Works on phones and desktops in any modern browser; plain language for
  people who aren't technical.
- Runs unattended for months.

### Non-goals (for now)

- Telling owls from starlings or other animals (the stock detector sees an owl
  from above as "cat"; the site just says "animal detected").
- SMS alerts (shelved — US carrier registration makes them costly to set up).
- Multi-tenant hosting; two-way audio, PTZ, or changing camera settings from
  the cloud.

## 2. Architecture

```
 HOME NETWORK — nothing here accepts connections from the internet
┌──────────────────────────────────────────────────────────────────────┐
│  [camera] ── no internet: its gateway is the Pi, which drops its      │
│      │       off-LAN traffic                                          │
│      │  DVRIP (:34567), H.264                                         │
│      ▼                                                                │
│  Raspberry Pi 5                                                       │
│   ├─ Frigate   records on motion → USB drive; detects bird/cat/dog    │
│   ├─ relay     visits → clips/stills; live view on demand; check-ins ───┐
│   └─ host      nftables isolation, chrony, smart-plug camera watchdog │   │ outbound HTTPS only
└──────────────────────────────────────────────────────────────────────┘   │
                                                                            ▼
 CLOUD                                                     ┌──────────────────────────┐
┌───────────────────────────────────────────────┐ presign │ Tigris bucket (private)   │
│ Fly.io: web app + SQLite (volume, Litestream) │────────▶│ clips, stills, About      │
│  • visits, live view (relayed from memory)    │         │ photos, database backups  │
│  • invite-only sign-in, admin pages           │         └──────────────────────────┘
│  • alerts: Web Push + email (Gmail API)       │                      ▲ short-lived
│  • share links, About, weather (Open-Meteo)   │                      │ signed URLs
│  • device API for the relay                   │                      │
└───────────────────────────────────────────────┘                      │
        ▲                                                              │
        └──────────── viewers' browsers / phones ──────────────────────┘
```

The rule that makes this safe: **the Pi only ever makes outbound HTTPS
connections.** No port forwarding, no inbound tunnel. When the cloud needs the
Pi now ("someone pressed Watch live"), the relay already has a **long poll**
open (`GET /api/device/live`) that answers at once. The only thing the cloud
can tell the Pi is "someone wants to watch" — there are no commands.

### Components

| Component | Runs on | Job |
|---|---|---|
| Camera | nest box | Xiongmai firmware; H.264 1080p at 8 fps, keyframe every 2 s, G.711 audio. Gateway, DNS and NTP point at the Pi; vendor cloud off. |
| Frigate 0.18.3 | Pi (Docker) | Pulls the camera over DVRIP via go2rtc; records the main stream on motion; detects on the sub stream (CPU); localhost-only UI (authenticated UI on :8971, LAN/Tailscale). |
| relay | Pi (Docker, unprivileged) | Rust. Polls Frigate every 15 s, groups activity into visits, uploads clips and stills through signed URLs (queue on disk with backoff), streams live view with ffmpeg on demand, checks in every minute. |
| Host setup | Pi (`host/install.sh`) | nftables: drops the camera's and plug's off-LAN traffic, answers the camera's connectivity pings; chrony serves time; no ICMP redirects; watchdog power-cycles a hung camera through its Shelly plug. |
| Web app | Fly.io, one shared-cpu-1x 256 MB machine in `ewr`, always on | Rust (Axum) + SvelteKit (§2.1). Serves the site, the API, share pages with link-preview tags, and live view; sends alerts; enforces the storage budget hourly. |
| Database | SQLite (STRICT, WAL) on a 1 GB Fly volume | Litestream streams it to the bucket (1-minute sync, daily snapshots, 30 days of history); restored automatically if the volume is empty. |
| Object storage | Tigris bucket `fukurou-media` (private), billed through Fly | Clips, stills, About photos, backups. Access only via signed URLs (upload 5 min, view 1 h). No egress fees. |
| Email | Gmail API, send-only, on the owner's account (same Google Cloud project as sign-in) | Invitations, sign-in codes, alerts, outage emails. |
| Weather | Open-Meteo (free, no key) | Current conditions at the camera's rounded location; asked only by the server, cached 10 min. |

### Why these choices

- **Rust (Axum) + SvelteKit** — see §2.1.
- **Media in object storage** — clips and stills never pass through the app
  server: the Pi uploads straight to the bucket, browsers download straight
  from it. Tigris has no egress fees.
- **Live view through the app's memory** (not the bucket) — no bucket writes
  per chunk, nothing stored, no CORS or cleanup; Fly's outbound data
  (~$0.02/GB) is the only cost, and the stream is tiny (~0.1–1 Mbit/s).
- **Long poll, not a WebSocket** — simpler, survives proxies, and carries one
  bit ("wanted").
- **Always-on machine** — the relay's long poll, in-memory live view and prompt
  alerts need it (~$2/month).
- **Polling Frigate's API, not MQTT** — no broker to run.
- **SQLite + Litestream, not Postgres** — one file, no database server, plenty
  for a handful of users; a lost machine or volume costs about a minute of data.

### 2.1 Web stack

| Concern | Choice |
|---|---|
| HTTP server | Axum (tokio) |
| Sessions | tower-sessions with a SQLite store; secure, HttpOnly, SameSite cookies |
| Login state, roles | axum-login |
| Google sign-in | openidconnect (OIDC with PKCE, state, nonce) |
| Email sign-in codes | in-house: 6-digit code, HMAC-stored, 10-minute expiry, rate-limited |
| Passkeys (admin step-up) | webauthn-rs |
| Database | sqlx + SQLite; queries checked against the schema at compile time (`.sqlx/` metadata for offline builds); migrations at startup |
| Object storage | rusty-s3 (signs URLs locally) + reqwest |
| Web Push | web-push-native (VAPID, aes128gcm; pure Rust) |
| Time zones | jiff |
| Front end | SvelteKit (TypeScript), static build served by Axum from the same origin as its JSON API — plain cookies, no tokens in the browser, no CORS. Tailwind + shadcn-svelte. |
| Front-end libraries | hls.js (live view), marked + DOMPurify (About text), all pinned |
| Admin pages | hand-written: Users, Camera, Sharing, Storage, Email, Security |
| relay (Pi) | Rust, one small binary in a container, plus ffmpeg |

Local development: `cloud/dev.sh` runs everything — a local S3 server
(versitygw in Docker), the app with a dev-only sign-in shortcut, the
hot-reloading front end, and the relay streaming a test pattern. Deploy: the
multi-stage `cloud/Dockerfile` via `fly deploy`. Workflow since going live:
feature branch → local review → merge → deploy.

## 3. Security model

### Trust boundaries

| If this is compromised… | …the attacker can | …but cannot |
|---|---|---|
| **Cloud app** (Fly machine, DB) | See footage and users' emails; make the Pi stream live; send alerts | Reach the home network: the Pi accepts no connections, and the only thing it takes from the cloud is "someone wants to watch". |
| **Bucket credentials** | Read or delete stored media and backups | Reach the home network. |
| **The Pi's device token** | Upload junk visits/media or live chunks for that camera | Read data or act as a user. Revocable (`revoke-device-tokens`). |
| **The Pi itself** | Whatever on the LAN the Pi can reach | — so the Pi is hardened and accepts nothing from the internet. |
| **The camera** (weak firmware class) | Attack LAN devices | Phone home or be reached from the internet. |
| **A viewer's account** | See footage, make share links, start live view | Admin functions (role-checked, passkey-gated), anything on the Pi. |
| **A share link** | View and download that one item until it expires (7 days) or is turned off | Anything else. |

### Controls

**Home side**
- Pi: SSH keys only, no root login, unattended security upgrades, Tailscale
  for remote admin; no ports forwarded on the router.
- Frigate: unauthenticated UI bound to `127.0.0.1`; authenticated UI on the
  LAN/Tailscale only.
- Camera and its Shelly plug: static addresses with the Pi as gateway; the Pi
  drops all their off-LAN traffic (logging a sample) and answers the camera's
  connectivity pings so its firmware doesn't hang; vendor clouds off.
- Watchdog: power-cycles the camera through the plug after 5 minutes
  unreachable, with backoff.
- relay: unprivileged container holding only its device token (stored hashed
  in the cloud). Live view runs only while the cloud says someone is watching,
  and stops after 20 s without video.

**Cloud side**
- HTTPS only (Fly's certificates), HSTS; secure, HttpOnly, SameSite cookies;
  a same-origin check on every state-changing request (device API excepted:
  bearer tokens, no cookies).
- Content-Security-Policy: scripts only from the site itself (hashed bootstrap,
  no inline scripts — the theme script is a file); media only from the site
  and the bucket; `frame-ancestors 'none'`. Permissions-Policy: camera and
  microphone off, geolocation for the site's own pages only.
- Bucket private; upload URLs 5 minutes and one object; view URLs 1 hour.
- Hashed secrets: device tokens and share-link tokens (SHA-256), sign-in codes
  (HMAC); the Gmail refresh token encrypted at rest.
- Rate limits on sign-in-code requests and attempts.
- Admin changes need a passkey check (valid 12 hours per session);
  `reset-passkeys` from the command line for recovery.
- Audit log: invitations, role changes, deactivations, passkeys, Gmail,
  storage budget, pins, camera name/About/photos/location, share links,
  device tokens, deletions.
- Uploaded photos: type judged by their bytes (no SVG); the browser shrinks and
  re-saves them first, which strips embedded GPS data.
- About text rendered with marked and sanitized with DOMPurify.
- Push subscriptions only for the major push services (the server POSTs to
  them).
- Share pages and their API are `noindex`; dead links all look alike.
- Secrets only in `fly secrets` and the Pi's `.env`, never in git; dependencies
  pinned.

## 4. Accounts and access

- **Invite-only.** An admin enters an email and role; the person gets an
  invitation email. No public sign-up.
- **Sign-in:** "Sign in with Google", or a one-time code by email.
- **Roles:** `admin` and `viewer`. Everyone sees all cameras of the
  installation (one today). Admins enroll passkeys, needed for admin changes.
- **Profile:** display name, alerts, share links, appearance (light, dark, or
  the device's setting — remembered per device), sign out.
- Removing someone's access ends their sessions and disables their share links.

## 5. Key flows

### 5.1 Activity → a visit

Frigate records the main stream whenever there's motion (a mask hides the
camera's burned-in clock). Every 15 s the relay reads Frigate's recording
segments (motion score and detections per ~10 s):

- A **visit starts** on significant motion (`RELAY_START_MOTION`, default 50)
  or a detection, and **continues** while motion stays ≥ `RELAY_MIN_MOTION`
  (default 10) with gaps under 2 minutes. Faint flicker never starts one.
- **Stills:** one at the start, then one with significant motion at most
  every 5 minutes — a sleeping owl gives one still, not one every 5 minutes.
- **Arrival clip:** the first minute (5 s before the first motion), uploaded
  once recorded, so alerts go out promptly.
- **Departure clip:** 45 s before to 15 s after the *last significant* motion
  (when the animal leaves), skipped if the arrival clip already covers it.
- Each upload: ask the app for a signed URL (the server picks the key, inside
  the camera's prefix), PUT to the bucket, report it; the app checks the object
  exists and its size. An on-disk queue retries with backoff.

`fukurou-relay replay <recordings.json>` runs this logic over saved Frigate
data, for tuning; see [Motion findings](#motion-findings-2026-11-29-from-nov-2629-footage).

### 5.2 Alerts

- Sent when Frigate **detects an animal** in a visit (its first detection),
  never for motion alone.
- Email and Web Push, each on/off per person per camera, **off by default**.
- **At most one alert per person per camera per rolling 24 hours**; later
  visits are counted and mentioned in the next alert ("…and 3 more visits since
  your last alert").
- An alert reads e.g. "🦉 Activity at Screech Owl McMansion — Sun 9:42 PM" and
  links to the visit (sign-in required). Notifications are app notifications,
  not SMS — the site says so.
- iPhone: web notifications work once the site is added to the Home Screen
  (the site is an installable web app); the Alerts card explains this.
- **Outage emails** to admins when a camera has had no video for an hour —
  one per outage, at most one a day — telling a silent Pi apart from a camera
  without video.

### 5.3 Viewing

- Visits, newest first: time, duration, "animal detected", clips (play in
  place) and stills (open full size; arrow keys step through).
- **Browse by date:** a calendar marking days with visits and how many, then
  an hour-by-hour strip; in the viewer's own time zone.
- Camera status line (working / no video since… / offline), and **About this
  camera**: the admin's Markdown with inline photos, plus the camera's local
  time and weather (moon phase on clear nights).

### 5.4 Sharing

- Anyone signed in can share one clip or still: `https://<app>/s/<token>`,
  where the token is 128 random bits in base62 (22 characters); only its hash
  is stored. No third-party shortener.
- Links work for **7 days**; the creator or an admin can turn them off sooner
  (Profile, Admin → Sharing). They stop working if their creator loses access.
- The page needs no account: the clip or still, its time, and a Download
  button (saves e.g. `fukuro-…-2026-11-30-165112.mp4`).
- **Link previews:** the server fills in Open Graph tags (title, time,
  picture) for an active link; the picture's address is fukurō's own and
  answers with a fresh signed URL, so it works exactly as long as the link.
  Previews already shown in chats can't be withdrawn; the Share dialog says so.
- Opens aren't counted (chat apps' preview fetches would blur any count).
- An active link keeps its media from being deleted by the storage budget.
- On phones, Share… uses the system share sheet.

### 5.5 Live view (about 5–10 s behind)

- **Watch live** asks the server; the relay's long poll answers at once; the
  relay runs ffmpeg on Frigate's restream — video **copied** (keyframes every
  2 s), audio converted to AAC — and uploads 2-second MPEG-TS chunks.
- The server keeps the last six chunks **in memory** and serves them as HLS to
  signed-in viewers (hls.js; natively on iPhone). Nothing is recorded.
- Viewers renew every 15 s; ~45 s after the last one leaves (or Stop, or a
  hidden tab), the relay stops. Startup ≈ 5 s.

### 5.6 Storage

- **Cloud:** a budget (default 10 GB, admin-set 1–1000 GB). Hourly, the oldest
  media that aren't pinned or shared are deleted until under budget. Anyone can
  pin. About photos don't count and are never deleted.
- **Pi:** a dedicated 100 GB partition on the USB drive; Frigate keeps motion
  recordings up to a year and deletes the oldest when the partition runs low.

### 5.7 Public live page (later)

- Per-camera switch, off by default, admin-only, audit-logged:
  `https://<app>/live/<camera-slug>`, live view only. Same pipeline; cost is
  Fly's outbound data per viewer, so cap concurrent viewers if it gets busy.

## 6. Data model

Conventions: foreign keys `<table>_id`; nullable timestamps instead of
booleans where "when" is useful (`deactivated_at`, `revoked_at`, `pinned_at`,
`*_enabled_at`); times as RFC 3339 UTC text with milliseconds.

```
app_user(id, email, name, role, invited_by_user_id, created_at, first_signed_in_at,
         last_active_at, deactivated_at)               -- "user" is reserved in SQL
session(id, data, expires_at)                           -- tower-sessions
login_code(id, user_id, code_hmac, created_at, expires_at, attempts, used_at)
email_sender(id=1, email, refresh_token_enc, connected_by_user_id, connected_at)
passkey(id, user_id, credential_id, passkey, name, created_at, last_used_at)
audit_log(id, actor_user_id, action, target, details, created_at)
camera(id, slug, name, timezone, public_live_enabled_at, checked_in_at, streaming_at,
       offline_alert_at, about_markdown, about_updated_at, about_updated_by_user_id,
       latitude, longitude, created_at)
camera_photo(id, camera_id, object_key, content_type, bytes, uploaded_by_user_id, created_at)
device_token(id, camera_id, token_hash, created_at, revoked_at, last_seen_at)
visit(id, camera_id, visit_key, started_at, ended_at, label, alerted_at, created_at)
media(id, visit_id, kind, object_key, content_type, bytes, captured_at,
      pinned_by_user_id, pinned_at, created_at)
share_link(id, media_id, created_by_user_id, token_hash, created_at, expires_at,
           revoked_at, revoked_by_user_id)
alert_pref(user_id, camera_id, email_enabled_at, push_enabled_at, last_alert_at, held_back)
push_subscription(id, user_id, endpoint, p256dh, auth, created_at)
setting(key, value, updated_at)                         -- e.g. the storage budget
```

## 7. Cost (monthly)

| Item | Cost |
|---|---|
| Fly.io machine, shared-cpu-1x 256 MB, always on | ~$2.19 |
| Fly.io volume, 1 GB | $0.15 |
| Tigris storage + requests (5 GB and 10k uploads free; ~$0.02/GB beyond) | < $1 |
| Live view: Fly outbound data (~$0.02/GB; tens of MB per viewer-hour) | cents |
| Email (Gmail API), weather (Open-Meteo), Web Push | $0 |
| Custom domain | none (`fukurou.fly.dev` has HTTPS) |
| **Total** | **≈ $3–5** (budget $15) |

Prices as published in Nov 2026; re-check before relying on them.

## 8. Repository layout

```
config/            Frigate configuration
docker-compose.yml Frigate + relay on the Pi
relay/             the Pi-side service (Rust)
host/              the Pi's camera isolation, time server and watchdog
tools/dvrip.py     camera settings over DVRIP
cloud/             the web app (Rust crate, web/ SvelteKit app, migrations,
                   Dockerfile, fly.toml, dev.sh)
docs/              this document, README screenshot
```

## 9. Phases

0. **Home setup** ✅ — camera on DVRIP and H.264; Pi 5 on Ethernet with a 5 A
   supply; 100 GB recordings partition; motion-only recording with the clock
   masked; camera and plug cut off from the internet; smart-plug watchdog.
1. **Cloud skeleton** ✅ 2026-11-28 — Fly.io, SQLite + Litestream, invite-only
   sign-in (Google + email codes), admin passkeys, security headers.
2. **Clips** ✅ 2026-11-29 — relay, device API, bucket, visits page, storage
   budget and pinning.
3. **Alerts** ✅ 2026-11-29 — Web Push and email, 24-hour cap.
4. **Sharing** ✅ 2026-12-02 — share links with previews.
5. **Live view** ✅ 2026-12-02.
6. **Later:** public live page; packaging for other organizations
   (`fly launch`, setup guides).

Also shipped: separate Visits / Profile / Admin pages; browse by date;
full-size stills; camera health and outage emails; About this camera; camera
rename; local time and weather; light/dark appearance; local dev environment.

## 10. Ideas and open items

- **Owl detection:** a COCO detector sees an owl from above as "cat"; a
  dedicated model (or a Coral) could tell owls from other visitors.
- **Spider web** in the box causes some night-time false visits; clean it out
  in person while the box is empty (not masked: masking risks missing the owl).
- **Camera clock** runs ~60 s slow and has never asked for time — parked; watch
  `sudo nft list counter inet fukurou_camera camera_ntp`.
- "Get the full video": ask the Pi to upload a longer, bounded time range.
- Skip near-duplicate stills by comparing images on the Pi.
- A "synced" badge for passkeys backed up to a password manager.
- Dependency update alerts (Dependabot or similar) on the repository.
- Pull clips stored on the camera itself over DVRIP.

## Decided

- 2026-11-26: no custom domain; any user may pin; 5 s pre-roll / 10 s
  post-roll; 1-minute clip cap; Pi storage capped by size; stills share links
  default 7 days; `*_id` foreign keys and timestamps-over-booleans in the
  schema; Pi-initiated WebSocket for cloud→Pi commands; Postgres (superseded
  2026-11-28).
- 2026-11-27: Rust (Axum, axum-login, openidconnect, webauthn-rs, sqlx) +
  SvelteKit static front end; hand-written admin screens; visits with arrival
  and departure clips plus periodic stills; 100 GB recordings partition on the
  Seagate drive alongside its existing Mac partition; smart-plug power
  watchdog.
- 2026-11-28: hosting on Fly.io (Heroku account gone); SQLite + Litestream
  instead of Postgres; email via the Gmail API on the owner's Google account.
- 2026-11-29: object storage on Tigris via Fly (no extra account; Fly plan
  moved to Pay As You Go, which add-ons require).

- 2026-11-30: in production with invited users; development on branches,
  reviewed locally (`cloud/dev.sh`) before merging and deploying.
- 2026-12-01: About this camera (Markdown + photos, GPS stripped in the
  browser); camera rename; location → time zone and Open-Meteo weather.
- 2026-12-05: alerts only when Frigate detects an animal (first detection in
  a visit), not on motion; the Visits page shows only such visits unless
  asked. Motion-only visits were all light (entrance hole, sunbeams, day/night
  switching). The camera's day/night click is its IR-cut filter, not the
  speaker: left on automatic switching. Speaker left untouched (nothing uses
  it: voice and beep alarm actions are off).
- 2026-12-02: live view relayed through the app's memory over a long poll
  (not a bucket + WebSocket); share links fixed at 7 days, no open counts,
  with link previews (option A); light/dark theme per device.

## Motion findings (2026-11-29, from Nov 26–29 footage)

Data: Frigate's recordings API (per-10 s segment `motion`, `objects`, and a
16×16 `motion_heatmap`), replayed through the relay's tracker with
`fukurou-relay replay`.

- **The camera clock was the main false positive.** Until Frigate restarted
  with the clock mask (Nov 29, 3:21 PM), 50–100% of each hour's motion sat
  in the heatmap cells over the burned-in clock's seconds digits; Frigate
  recorded ~100% of every night and ~30% of every day. Since the restart:
  zero clock motion, and nights are nearly silent.
- **What's left is faint flicker** in the empty box at night (motion 5–10,
  near the wire mesh: insects or infrared noise), 1–2 segments at a time.
  The relay used to make each one a visit (threshold 1).
- **Real activity is loud**: the owl's 74-minute dusk visit had median
  motion 136, peaks ~600, and 33 segments with detections.
- **Relay thresholds** (now): a visit starts at motion ≥ 50 or a detection
  (`RELAY_START_MOTION`) and continues while motion ≥ 10
  (`RELAY_MIN_MOTION`). Replaying the post-mask footage: 8 visits → 3 (the
  five night flickers gone, all real ones kept); stills 24 → 18.
- **Departure clips**: the owl's exit (heavy motion stopping at 4:56:23 PM)
  was followed by ~40 s of faint motion that stretched the visit's end; the
  old clip (last minute before the end) left the exit in its first seconds.
  The clip is now 45 s before to 15 s after the last significant motion.
- **The camera's clock runs 60 s slow**: it's set to use the Pi for NTP
  (at its LAN address, allowed by chrony) but has never queried it — nor any
  other time server (the egress log shows no NTP attempts in 4 days).
  Cosmetic only — Frigate timestamps with the Pi's clock. **Parked**
  (2026-11-30): watch the firewall counter
  `sudo nft list counter inet fukurou_camera camera_ntp` for any request.
- **Right-edge flicker (Nov 29, 9–10 PM)**: motion up to 82 at the frame's
  right edge, about a fifth of the way down, with nothing visible — likely
  a spider web catching the infrared light. Not masked (masking risks
  missing the owl); to be cleaned out of the box in person while it's
  unoccupied.
- **The owl can be in the box at any hour**, day or night; nothing in the
  relay or the clean-up depends on time of day.
- **Clean-up (2026-11-30)**: deleted the 6 uploaded visits with no detection
  and peak non-clock motion under 25 (`fukurou-cloud delete-visits`); kept
  every visit above that, including two likely spider-web ones.

