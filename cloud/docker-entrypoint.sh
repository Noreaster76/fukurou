#!/bin/sh
# Container entrypoint.
#
# 1. As root: hand the /data volume (Fly mounts it owned by root) to the
#    unprivileged `app` user, then re-run this script as `app`.
# 2. As `app`, when starting the server and a backup bucket is configured:
#    restore the database from the bucket if the volume is empty (e.g. a new
#    or replaced volume), then run the server under Litestream, which streams
#    every change to the bucket.
# 3. Anything else (e.g. `fukurou-cloud create-admin …`) just runs as `app`.
set -eu

if [ "$(id -u)" = 0 ]; then
  mkdir -p /data
  chown -R app:app /data
  exec setpriv --reuid=app --regid=app --init-groups --inh-caps=-all "$0" "$@"
fi

if [ "$*" = "/app/fukurou-cloud" ] && [ -n "${BUCKET_NAME:-}" ]; then
  # Litestream must not see this (it bypasses Litestream's Tigris handling;
  # the endpoint is set in litestream.yml). The server doesn't use it.
  unset AWS_ENDPOINT_URL_S3
  litestream restore -config /app/litestream.yml -if-db-not-exists -if-replica-exists /data/fukurou.db
  exec litestream replicate -config /app/litestream.yml -exec "/app/fukurou-cloud"
fi

exec "$@"
