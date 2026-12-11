# The Drop Relay reference image (M138 T3): one process, one volume.
FROM rust:1-slim AS build
WORKDIR /src
COPY . /src
RUN cargo build --release -p braid-relay

FROM debian:stable-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/braid-relay /usr/local/bin/braid-relay
VOLUME ["/var/lib/braid-relay"]
EXPOSE 8080
# The secret and the read key are mounted files (never baked into the
# image); the TTL and the size cap are operator-owned.
ENTRYPOINT ["/usr/local/bin/braid-relay"]
CMD ["--data-dir", "/var/lib/braid-relay", "--secret-file", "/run/secrets/relay-secret", "--read-key-file", "/run/secrets/read-key"]
