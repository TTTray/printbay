# SPDX-License-Identifier: AGPL-3.0-or-later
# OrcaSlicer's own release, unpacked, plus its printer profiles as plain files.
FROM debian:trixie-slim AS get
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends ca-certificates curl git >/dev/null
WORKDIR /g
ARG ORCA_SHA256=aea86c5739040cec064a9e39b60ed3ac2eaa9e8955d2f5a72a2dc021cb91f594
RUN curl -fsSL -o o.AppImage https://github.com/OrcaSlicer/OrcaSlicer/releases/download/v2.5.4/OrcaSlicer_Linux_AppImage_Ubuntu2404_V2.5.4.AppImage \
 && echo "$ORCA_SHA256  o.AppImage" | sha256sum -c - && chmod +x o.AppImage && ./o.AppImage --appimage-extract >/dev/null && mv squashfs-root /orca
FROM scratch
COPY --from=get /orca /orca
