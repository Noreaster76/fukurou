# 🦉 fukurō — a private website for a backyard owl box

*fukurō is Japanese for "owl."*

Self-hosted, open-source viewing, recording and sharing for a **"Green
Backyard"** nest-box camera, replacing the stock Green Backyard app. A
Raspberry Pi at home records with [Frigate](https://docs.frigate.video/); a
small invitation-only website shows the visits, live video and alerts to the
people you invite. Nothing on the internet can connect into the home network.

<p align="center">
  <img src="docs/screenshot-visits.png" alt="fukurō's Visits page in dark mode: Watch live and Browse by date buttons, the camera's status, and a visit with its arrival clip and a still, each with Share and Pin" width="480">
</p>

## What it does

For everyone you invite (Google sign-in, or a code by email):

- **Visits:** each time something moves in the box, an arrival clip, a
  departure clip framed on the moment it leaves, and stills when there's
  motion. Browse by date on a calendar that marks days with visits, then by
  hour; open stills full size.
- **Watch live:** about 5–10 seconds behind, with sound; it streams only while
  someone is watching.
- **Alerts** by email and/or phone notification (not SMS), at most one a day
  per camera.
- **Share links** to a clip or still: work for 7 days without signing in, with
  a Download button and a preview picture in chats; turn them off any time.
- **About this camera:** the owner's text and photos, plus the camera's local
  time and weather (clear nights show the moon's phase).
- **Camera status** (working / no video / offline), and light or dark
  appearance.

For admins (changes need a passkey check): invite and remove people; rename
the camera, set its location and About page; review share links; a storage
budget with oldest-first deletion and pinning; connect the Gmail account that
sends email; outage emails if the camera stops sending video.

## How it fits together

```
 Nest box camera ──(home LAN only)──▶ Raspberry Pi 5
                                        ├─ Frigate: records on motion, detects animals
                                        ├─ relay: visits → clips/stills, live view, check-ins
                                        └─ firewall: keeps the camera off the internet
                                              │  outbound HTTPS only
                                              ▼
                                      fukurō on Fly.io (cloud/)
                                        ├─ Rust (Axum) + SvelteKit app, SQLite
                                        └─ Tigris bucket: clips, stills, backups
                                              ▲
                                     people's browsers & phones
```

- `config/` — Frigate's configuration. `docker-compose.yml` — Frigate and the
  relay on the Pi.
- `relay/` — the Pi-side service (Rust) that turns Frigate's recordings into
  visits and uploads them, and streams live view on demand.
- `host/` — the Pi's network isolation for the camera and its smart plug, and
  the camera watchdog (`sudo host/install.sh`).
- `cloud/` — the website and its API; see **[cloud/README.md](cloud/README.md)**
  for developing (`cloud/dev.sh` runs it all locally), testing and deploying.
- `tools/dvrip.py` — reads and changes the camera's settings over its native
  protocol.
- [`docs/design.md`](docs/design.md) — design decisions, motion findings, and
  the work queue.

## Camera facts

| | |
|---|---|
| IP | Static, matching a DHCP reservation on the router; set `FRIGATE_OWL_BOX_HOST` in `.env` |
| Protocols | RTSP `:554`, ONVIF `:8899`, XM "DVRIP" `:34567`, HTTP `:80` |
| Auth | RTSP digest, user `admin`, password set via the Green Backyard app |
| Main stream | 1920×1080, **H.264**, 8 fps, a keyframe every 2 s, PCM A-law audio |
| Sub stream | 800×448, H.264, 20 fps |
| Hardware | Goke GK7205V200 SoC, firmware `V5.00.R02.263739N7.10010.140d17` |

**RTSP URL shape** (password URL-encoded):

```
rtsp://admin:<pw>@<camera-ip>:554/user=admin&password=&channel=1&stream=0.sdp?real_stream
```

`stream=0` is the main feed, `stream=1` the sub feed.

### Gotchas

- **Use DVRIP, not RTSP.** The camera's RTSP server crashes its main process
  under load: with both streams over RTSP it went down every 4–10 minutes.
  Over the native XM DVRIP protocol (`dvrip://…:34567`, which go2rtc speaks
  natively) it ran for hours between crashes in testing. Each crash costs
  ~2 minutes (ports close, ping keeps answering) and Frigate reconnects on its
  own. If RTSP is ever needed again, keep `#backchannel=0` on the go2rtc
  source — without it this firmware drops the RTSP session every few minutes.
- **Codec: switched to H.264 on the camera itself.** It shipped sending H.265,
  which only Safari plays smoothly. The camera's ONVIF Media2 service offers
  H.264 too, so on 2026-11-23 the encoder was switched via
  `SetVideoEncoderConfiguration` (one setting applies to both streams) — no
  transcoding needed, and recordings play in any browser. If the camera is ever
  factory-reset or reconfigured by the Green Backyard app, re-check this.
- **The camera may not rejoin Wi-Fi on its own** after its access point
  restarts (seen once: offline until power-cycled).

### Address note

The camera's single NIC was once seen holding **two** DHCP leases at once, so
it now has DHCP off and a static address matching a reservation on the router
(TP-Link Deco); `.env` never needs an IP edit.

## Keeping the camera off the internet

The camera is cheap Xiongmai firmware that phones home (XMeye cloud,
`secu100.net`), so it is cut off from the internet without any router
features:

- **On the camera** (set over DVRIP with `tools/dvrip.py`): DHCP off (a static
  address matching the router's reservation), default gateway, DNS and NTP all
  pointing at the Pi, and the XMeye cloud connection (`NetWork.Nat`) disabled.
- **On the Pi** (`sudo host/install.sh`): nftables drops everything the camera
  sends off the LAN, logging a sample (`journalctl -k | grep
  fukurou-camera-egress`); ICMP redirects are off so the camera is never told
  to bypass the Pi; chrony serves time to the camera only.
- **The ping trick:** when the camera's "am I online?" pings (to
  114.114.114.114, 8.8.8.8, 180.76.76.76) fail, the firmware stops answering
  on the LAN until power-cycled. The Pi therefore answers those pings itself.

The camera's **Shelly smart plug** (Shelly Plug US Gen4, local-only: cloud,
Bluetooth, Matter and its setup AP off; password-protected; fixed IP with the
Pi as gateway) is isolated the same way. A **watchdog** on the Pi
(`fukurou-camera-watchdog.timer`, every minute) power-cycles the camera through
the plug if it hasn't answered for 5 minutes — "off, back on after 10 s", with
the back-on timer running on the plug itself — backing off between attempts.
Its log: `journalctl -u fukurou-camera-watchdog`.

Consequence: the Green Backyard app can no longer reach the camera from
outside the home. To undo, point the camera's gateway back at the router and
re-enable `NetWork.Nat` with `tools/dvrip.py patch`.

## The Pi: Frigate and the relay

Runs on a Raspberry Pi 5 (Raspberry Pi OS, wired Ethernet) with recordings on
a USB drive, from a copy of this repository at `~/fukurou`. Settings live in
its `.env` (camera address and password, the cloud app's URL and device token,
the Pi's network details; see `.env.example`), which is never committed.

**Frigate** (`config/config.yml`, pinned to `0.18.3`):

- Records **only motion** (no continuous recording), kept for up to a year or
  until the dedicated recordings partition fills, oldest first.
- Detects bird, cat and dog on the sub stream (800×448, 5 fps) on the Pi's
  CPU. Seen from above, the owl is usually labeled "cat", so the website just
  says "animal detected".
- A **motion mask** covers the camera's burned-in clock, whose ticking digits
  otherwise looked like constant motion.
- UI: `http://localhost:5000` on the Pi (bound to localhost only); the
  authenticated UI is on port 8971.

**The relay** (`relay/`, Compose profile `relay`):

- Every 15 s reads Frigate's recordings and groups activity into **visits**. A
  visit starts on significant motion (`RELAY_START_MOTION`, default 50) or a
  detection, and continues while motion stays at least `RELAY_MIN_MOTION`
  (default 10) with gaps under 2 minutes, so faint flicker (insects, infrared
  noise) never starts one.
- Uploads a still at the start and then only with motion (at most every 5
  minutes), a one-minute arrival clip, and a departure clip around the last
  significant motion. Files go straight to the bucket through signed URLs; a
  queue on disk retries with backoff, so outages and restarts lose nothing.
- **Live view:** keeps a long poll open to the website; when someone presses
  Watch live, ffmpeg copies the camera's stream into 2-second chunks (video
  copied, audio converted for browsers) until nobody is watching.
- Checks in every minute, saying whether Frigate is receiving video.
- `fukurou-relay replay <recordings.json>` runs the visit logic over saved
  Frigate data, for tuning the motion thresholds.
- Logs: `docker logs fukurou-relay`.

**Updating the Pi** (copy only the relay and the Compose file — never the
Pi's own `.env`). Use `tar` over ssh: macOS's bundled `rsync` (openrsync)
has been seen to skip changed files silently.

```sh
COPYFILE_DISABLE=1 tar -cf - --exclude target -C relay . | ssh <pi> 'tar -xf - -C ~/fukurou/relay'
scp docker-compose.yml <pi>:fukurou/
ssh <pi> 'cd ~/fukurou && docker compose build relay && docker compose up -d relay'
```

Then check the container restarted (`docker ps` shows a fresh "Up" time).

Building the relay takes 10–15 minutes on the Pi.

## Ideas for later

- Tell owls from other birds and animals (a dedicated detector or a Coral).
- Pull clips and stills stored on the camera itself over DVRIP.
- The camera's own clock runs about a minute slow: it's set to use the Pi for
  time but has never asked (watched with an nftables counter; cosmetic, since
  Frigate timestamps with the Pi's clock).

## License

[MIT](LICENSE) © 2026 Gabe Heafitz
