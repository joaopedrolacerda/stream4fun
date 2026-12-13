FROM rust:1-slim-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo build --release --locked -p stream4fun-server

FROM debian:bookworm-slim
RUN useradd --uid 1000 --no-create-home stream4fun \
    && mkdir /data && chown stream4fun:stream4fun /data
COPY --from=build /src/target/release/stream4fun-server /usr/local/bin/stream4fun-server
USER stream4fun
ENV STREAM4FUN_ADDR=0.0.0.0:8765 STREAM4FUN_DATA_DIR=/data
VOLUME /data
EXPOSE 8765
HEALTHCHECK --interval=30s --timeout=6s --start-period=20s CMD ["stream4fun-server", "--healthcheck"]
ENTRYPOINT ["stream4fun-server"]
