# fukurou cloud app — production image (deployed to Heroku as a container).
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

# 2. Server: Rust release binary (migrations are compiled into it)
FROM rust:1.100-slim AS server
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src src
COPY migrations migrations
RUN cargo build --release --locked

# 3. Runtime: just the binary, the static files and CA certificates
FROM debian:trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --no-create-home app
WORKDIR /app
COPY --from=server /app/target/release/fukurou-cloud /app/fukurou-cloud
COPY --from=web /web/build /app/web/build
ENV APP_ENV=production \
    WEB_DIR=/app/web/build
USER app
CMD ["/app/fukurou-cloud"]
