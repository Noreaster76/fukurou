#!/bin/sh
# Container entrypoint. Fly.io mounts the persistent volume at /data owned by
# root, so: hand /data to the unprivileged `app` user, then drop root and run
# the server (or whatever command was given) as `app`.
set -eu

if [ "$(id -u)" = 0 ]; then
  mkdir -p /data
  chown -R app:app /data
  exec setpriv --reuid=app --regid=app --init-groups --inh-caps=-all "$@"
fi
exec "$@"
