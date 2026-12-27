#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Builds the images. "build.sh core" makes only the dashboard; everything Klipper works with just that.
# ORCA_DIR=/opt/orca-slicer uses an unpacked OrcaSlicer 2.5.4 you already have instead of downloading it (201 MB).
set -e
cd "$(dirname "$0")/.."
[ -f docker/.env ] || (umask 077; echo "WORKER_KEY=$(head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n')" > docker/.env)
mkdir -p docker/data/core docker/data/worker docker/data/folder
docker build -t printbay-core -f docker/core.Dockerfile .
[ "$1" = core ] && exit
if [ -n "$ORCA_DIR" ]; then tar -C "$ORCA_DIR" --transform 's,^\.,orca,' -c . | docker import - printbay-orca
else docker build -t printbay-orca -f docker/orca.Dockerfile docker; fi
docker build -t printbay-worker -f docker/worker.Dockerfile .
