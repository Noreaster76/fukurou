# fukurou cloud app — production image (deployed to Fly.io).
# Build context: the cloud/ directory.
#
#   docker build -t fukurou-cloud cloud/

# 1. Front end: SvelteKit -> static files in /web/build
FROM node:24-slim AS web
WORKDIR /web
COPY web/package.json web/package-lock.json ./
RUN npm ci --ignore-scripts
COPY web/ ./
RUN npm run build

# 2. Server: Rust release binary (migrations and SQLite are compiled into it)
FROM rust:1.100-slim AS server
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src src
COPY migrations migrations
# SQL queries are checked at compile time against the committed metadata in
# .sqlx/ (refresh it with `cargo sqlx prepare` after changing a query).
COPY .sqlx .sqlx
ENV SQLX_OFFLINE=true
RUN cargo build --release --locked

# 3. Runtime: just the binary, the static files and CA certificates
FROM debian:trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --user-group --no-create-home app
WORKDIR /app
COPY --from=server /app/target/release/fukurou-cloud /app/fukurou-cloud
COPY --from=web /web/build /app/web/build
# Litestream: continuous database backups to the Tigris bucket.
COPY --from=litestream/litestream:0.5.18 /usr/local/bin/litestream /usr/local/bin/litestream
COPY litestream.yml /app/litestream.yml
COPY docker-entrypoint.sh /app/docker-entrypoint.sh
ENV APP_ENV=production \
    WEB_DIR=/app/web/build \
    DATABASE_URL=sqlite:///data/fukurou.db
# The entrypoint starts as root only to take ownership of the /data volume,
# then drops to the unprivileged `app` user; with a bucket configured it runs
# the server under Litestream (see docker-entrypoint.sh).
ENTRYPOINT ["/app/docker-entrypoint.sh"]
CMD ["/app/fukurou-cloud"]
