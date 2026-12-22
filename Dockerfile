# The build stage runs on the target architecture, so the host target is already a static musl one.
FROM rust:1.100.1-alpine@sha256:1906bb6dd3d6de828a5b0707f06fb35c1f1de4e79c3bceb0193df54e7caa6d32 AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY migrations ./migrations
COPY templates ./templates
COPY static ./static
COPY .sqlx ./.sqlx
# Queries are checked against the committed .sqlx data, without a database.
ENV SQLX_OFFLINE=true
RUN cargo build --release --locked && mkdir /data

FROM gcr.io/distroless/static-debian13:nonroot@sha256:8ce6dd87e9823c5b48dcfb2c8604714ccb351ce59607327bcc4957448da279b5
COPY --from=build /src/target/release/millgate /usr/local/bin/millgate
COPY --from=build --chown=65532:65532 /data /data
# 0.0.0.0 is inside the container. The server still refuses it without TLS, unless
# MILLGATE_INSECURE_HTTP=true says that the published port is loopback or behind a TLS proxy.
ENV MILLGATE_DATA_DIR=/data MILLGATE_LISTEN=0.0.0.0:8080
EXPOSE 8080
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/millgate"]
CMD ["server"]
