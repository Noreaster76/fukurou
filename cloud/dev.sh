#!/usr/bin/env bash
# Run fukurō locally, end to end, for trying changes before they ship:
#   - a local S3-compatible bucket (Docker), so uploads and images work
#   - the Rust server on :3000 (dev sign-in enabled; data/dev.db)
#   - the hot-reloading front end on :5173  ← open this one
#   - the Pi's relay, for live view, streaming a test pattern (needs ffmpeg)
#
# Usage:  cloud/dev.sh [--seed [image.jpg…]]
#   --seed   add a sample camera and visits (JPEGs become stills, an MP4 clips)
# Stop with Ctrl-C. Production is never touched.
set -euo pipefail
cd "$(dirname "$0")"

ADMIN="${DEV_ADMIN_EMAIL:-dev@example.com}"

# The local bucket (the same code paths as Tigris: signed URLs, HEAD, PUT).
docker compose -f dev/compose.yml up -d --quiet-pull >/dev/null
export BUCKET_NAME=fukurou-dev AWS_ACCESS_KEY_ID=devkey AWS_SECRET_ACCESS_KEY=devsecret-not-a-real-secret \
       AWS_REGION=us-east-1 S3_ENDPOINT=http://localhost:7070 S3_PATH_STYLE=1
for _ in $(seq 1 30); do curl -s -o /dev/null http://localhost:7070/ && break; sleep 0.5; done
# Create the bucket if it isn't there yet (an S3 CreateBucket call; "already
# owned" answers are fine).
curl -s -o /dev/null --aws-sigv4 "aws:amz:$AWS_REGION:s3" --user "$AWS_ACCESS_KEY_ID:$AWS_SECRET_ACCESS_KEY" \
     -X PUT "$S3_ENDPOINT/$BUCKET_NAME" || true
export APP_ENV=development DEV_LOGIN=1 PUBLIC_URL=http://localhost:5173
# Lets the page load images/video from the local bucket (dev builds only).
export FUKUROU_DEV_BUCKET_ORIGIN=http://localhost:7070

sqlx migrate run >/dev/null
cargo build -q
./target/debug/fukurou-cloud create-admin "$ADMIN" >/dev/null
if [ "${1:-}" = "--seed" ]; then
  shift
  ./target/debug/fukurou-cloud dev-seed "$@"
fi

./target/debug/fukurou-cloud & server=$!
(cd web && npm run dev -- --port 5173 --strictPort) & web=$!
relay=
# Live view: run the relay against this server with a test pattern instead
# of a camera (no visit tracking). A fresh device token each run.
if command -v ffmpeg >/dev/null && sqlite3 data/dev.db "SELECT 1 FROM camera WHERE slug = 'owl-box'" | grep -q 1; then
  ./target/debug/fukurou-cloud revoke-device-tokens owl-box >/dev/null
  token=$(./target/debug/fukurou-cloud issue-device-token owl-box 2>/dev/null)
  (cd ../relay && cargo build -q && \
   FUKUROU_CLOUD_URL=http://localhost:3000 FUKUROU_DEVICE_TOKEN="$token" RELAY_RECORDINGS=0 \
   RELAY_STATE=../cloud/data/dev-relay-state.json \
   RELAY_LIVE_SOURCE="lavfi:testsrc2=size=1280x720:rate=8" exec ./target/debug/fukurou-relay) & relay=$!
  sqlite3 data/dev.db "UPDATE camera SET checked_in_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE slug = 'owl-box'"
fi
trap 'kill $server $web $relay 2>/dev/null; wait 2>/dev/null' EXIT INT TERM

sleep 3
cat <<MSG

  fukurō is running locally.
  Sign in (as admin, passkey check skipped):
    http://localhost:5173/api/auth/dev-login?email=$ADMIN&step_up=1
  Ctrl-C to stop.

MSG
wait
