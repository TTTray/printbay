# SPDX-License-Identifier: AGPL-3.0-or-later
FROM debian:trixie-slim AS profiles
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends ca-certificates git >/dev/null
RUN git clone -q --depth 1 --branch v2.5.4 --filter=blob:none --sparse https://github.com/OrcaSlicer/OrcaSlicer /o 2>/dev/null && cd /o && git sparse-checkout set --no-cone '/resources/profiles/**/*.json' '/resources/profiles/*.json' && mv resources/profiles /profiles

FROM rust:1-slim-trixie AS build
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends g++ >/dev/null
WORKDIR /s
COPY Cargo.toml Cargo.lock ./
COPY core core
COPY worker worker
COPY sim sim
COPY bambu-host bambu-host
RUN cargo build --release --locked -p printbay-worker && g++ -std=c++17 -O2 -s -o bambu-host/host bambu-host/main.cpp -ldl && mkdir /data

FROM printbay-orca AS orca

FROM debian:trixie-slim
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends ca-certificates libavformat61 libavcodec61 libswscale8 libavutil59 libgl1 libegl1 libglu1-mesa \
  libgtk-3-0t64 libwebkit2gtk-4.1-0 libgstreamer1.0-0 libgstreamer-plugins-base1.0-0 libsecret-1-0 libspnav0 libmspack0t64 libosmesa6 libxkbcommon0 libsm6 libice6 >/dev/null && rm -rf /var/lib/apt/lists/*
COPY --from=orca /orca /opt/orca
COPY --from=profiles /profiles /app/profiles
COPY --from=build /s/target/release/printbay-worker /s/bambu-host/host /app/
COPY --from=build --chown=1000:1000 /data /data
COPY worker/model /app/model
COPY LICENSE THIRD-PARTY.md /app/
RUN mkdir /app/cert && cp /opt/orca/resources/cert/slicer_base64.cer /app/cert/
# Bambu's plugin looks for certificates in a folder that exists only on its maker's computer.
ENV SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt
ENV PW_DATA=/data PW_LISTEN=0.0.0.0:8091 PW_MODEL=/app/model/light.onnx PW_BAMBU_HOST=/app/host PW_ORCA_VERSION="OrcaSlicer 2.5.4" MALLOC_ARENA_MAX=2 MALLOC_MMAP_THRESHOLD_=131072 MALLOC_TRIM_THRESHOLD_=131072
USER 1000:1000
HEALTHCHECK --interval=60s --timeout=5s --start-period=10s CMD ["/app/printbay-worker", "health"]
ENTRYPOINT ["/app/printbay-worker"]
