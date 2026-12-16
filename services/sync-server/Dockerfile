FROM rust:1.100.0-slim-bookworm AS build
RUN apt-get update && apt-get install -y --no-install-recommends build-essential pkg-config ca-certificates && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY vendor ./vendor
COPY src ./src
COPY docs ./docs
COPY processor/prompts ./processor/prompts
RUN --mount=type=cache,id=pts-sync-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=pts-sync-target,target=/src/target \
    CARGO_BUILD_JOBS=2 cargo build --release --locked && cp target/release/pts-sync-server /usr/local/bin/pts-sync-server

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl && rm -rf /var/lib/apt/lists/* && mkdir -p /data && chown 65532:65532 /data
COPY --from=build /usr/local/bin/pts-sync-server /usr/local/bin/pts-sync-server
USER 65532:65532
ENV PTS_SERVER_DEFAULT_DATA=/data PTS_SERVER_DEFAULT_BIND=0.0.0.0:8000
EXPOSE 8000
HEALTHCHECK --interval=10s --timeout=3s --start-period=10s --retries=6 CMD ["curl","--fail","--silent","http://127.0.0.1:8000/health"]
ENTRYPOINT ["pts-sync-server"]
CMD ["serve"]
