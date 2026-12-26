# SPDX-License-Identifier: AGPL-3.0-or-later
FROM node:24-slim AS web
WORKDIR /w
COPY web/package.json web/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY web .
RUN npm run build

FROM rust:1-slim-trixie AS build
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends g++ pkg-config libssl-dev >/dev/null
WORKDIR /s
COPY Cargo.toml Cargo.lock ./
COPY core core
COPY worker worker
COPY sim sim
COPY --from=web /w/dist web/dist
RUN cargo build --release --locked -p printbay && mkdir /data

FROM gcr.io/distroless/cc-debian13
COPY LICENSE THIRD-PARTY.md /
COPY --from=build /s/target/release/printbay /printbay
COPY --from=build --chown=1000:1000 /data /data
ENV PB_DATA=/data PB_LISTEN=0.0.0.0:8090 MALLOC_ARENA_MAX=2 MALLOC_MMAP_THRESHOLD_=131072 MALLOC_TRIM_THRESHOLD_=131072
USER 1000:1000
EXPOSE 8090
HEALTHCHECK --interval=60s --timeout=5s --start-period=10s CMD ["/printbay", "health"]
ENTRYPOINT ["/printbay"]
