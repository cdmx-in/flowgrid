# Node only builds the web UI. Nothing of it reaches the final image but the built files.
FROM node:24.24.0-alpine@sha256:deb5d6677935319519001805859a80efb24b45a7e9e291f574809f3b938eba6f AS web
WORKDIR /web
COPY web/package.json web/package-lock.json web/.npmrc ./
RUN npm ci --ignore-scripts
COPY web ./
RUN npm run build

# The build stage runs on the target architecture, so the host target is already a static musl one.
FROM rust:1.100.1-alpine@sha256:1906bb6dd3d6de828a5b0707f06fb35c1f1de4e79c3bceb0193df54e7caa6d32 AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY migrations ./migrations
COPY build.rs ./
COPY --from=web /web/dist ./web/dist
COPY .sqlx ./.sqlx
# Queries are checked against the committed .sqlx data, without a database.
ENV SQLX_OFFLINE=true MILLGATE_REQUIRE_UI=1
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
