# fukurou relay — runs on the Pi next to Frigate (see ../docker-compose.yml).
FROM rust:1.100-slim AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src src
RUN cargo build --release --locked

FROM debian:trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10002 --user-group --no-create-home relay
COPY --from=build /src/target/release/fukurou-relay /usr/local/bin/fukurou-relay
USER relay
CMD ["fukurou-relay"]
