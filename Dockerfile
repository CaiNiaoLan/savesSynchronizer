FROM rust:1-bookworm AS builder
WORKDIR /src

# Optional crates.io mirror for environments where crates.io is slow.
# Override with: --build-arg CARGO_REGISTRY_MIRROR=
ARG CARGO_REGISTRY_MIRROR=https://mirrors.ustc.edu.cn/crates.io-index/
RUN if [ -n "$CARGO_REGISTRY_MIRROR" ]; then \
        mkdir -p /usr/local/cargo && \
        printf '[source.crates-io]\nreplace-with = "ustc"\n[source.ustc]\nregistry = "sparse+%s"\n' "$CARGO_REGISTRY_MIRROR" > /usr/local/cargo/config.toml; \
    fi

COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY assets ./assets

RUN cargo build --release --locked -p savesync-server

FROM debian:bookworm-slim

RUN mkdir -p /data && chown 10001:10001 /data

COPY --from=builder /src/target/release/savesync-server /usr/local/bin/savesync-server

USER 10001:10001
VOLUME ["/data"]
EXPOSE 8787
EXPOSE 8788/udp

ENV RUST_LOG=savesync_server=info,tower_http=info

ENTRYPOINT ["savesync-server", "--data", "/data", "--bind", "0.0.0.0:8787"]
CMD ["serve"]
