#!/usr/bin/env bash
# Builds the Linux packages of BASIR Station (.deb and AppImage) inside Docker, without
# installing build packages on this computer:   tools/build-linux.sh [--debug]
# Output: $CARGO_TARGET_DIR/release/bundle/{deb,appimage}/  (see tools/env.sh)
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
source "$here/tools/env.sh"
NV_REAL=$(readlink -f /home/jabbari/nv2/basir_build)
NODE_DIR=$(dirname "$(dirname "$(readlink -f "$(command -v node)")")")
IMG=basir-station-builder
if ! docker image inspect $IMG >/dev/null 2>&1; then
  docker build --network host --build-arg http_proxy="${HTTP_PROXY:-}" --build-arg https_proxy="${HTTPS_PROXY:-}" \
    -t $IMG -f "$here/tools/docker/Dockerfile.linux" "$here/tools/docker"
fi
mode=${1:-}
args=""
[ "$mode" = "--debug" ] && args="--debug"
docker run --rm --network host --user "$(id -u):$(id -g)" \
  -e HOME=/tmp/home -e RUSTUP_HOME=/rustup -e CARGO_HOME=/nv2/cargo-home -e CARGO_TARGET_DIR=/nv2/station2-target-docker \
  -e PATH=/cargo-bin:/node/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
  -e APPIMAGE_EXTRACT_AND_RUN=1 -e NO_STRIP=true \
  -e HTTP_PROXY="${HTTP_PROXY:-}" -e HTTPS_PROXY="${HTTPS_PROXY:-}" -e NO_PROXY="${NO_PROXY:-}" \
  -v "$here":/src -v "$NV_REAL":/nv2 -v "$HOME/.rustup":/rustup -v "$HOME/.cargo/bin":/cargo-bin:ro -v "$NODE_DIR":/node:ro \
  -w /src $IMG bash -c "mkdir -p /tmp/home && npx tauri build $args"
