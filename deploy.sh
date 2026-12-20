#!/bin/sh
# Build for aarch64 in Docker and install on a CardputerZero over ssh (passwordless sudo).
# Usage: ./deploy.sh user@host
set -eu
HOST="${1:?usage: ./deploy.sh user@host}"
cd "$(dirname "$0")"
docker run --rm --platform linux/arm64 -v "$PWD:/w" -v kyotei-cargo:/usr/local/cargo/registry -w /w \
  -e CARGO_TARGET_DIR=/w/target-arm64 rust:1-bookworm sh -c 'cargo test --release about_info && cargo build --release'
scp -q target-arm64/release/kyoteimania packaging/kyoteimania.desktop packaging/kyoteimania.png "$HOST:/tmp/"
ssh "$HOST" 'sudo install -m 0755 /tmp/kyoteimania /usr/bin/kyoteimania &&
  sudo install -m 0644 /tmp/kyoteimania.desktop /usr/share/APPLaunch/applications/kyoteimania.desktop &&
  sudo install -m 0644 /tmp/kyoteimania.png /usr/share/APPLaunch/share/images/kyoteimania.png &&
  rm -f /tmp/kyoteimania /tmp/kyoteimania.desktop /tmp/kyoteimania.png'
echo installed
