#!/usr/bin/env bash
# Build the arm64 .deb for CardputerZero (in Docker unless already on aarch64 Linux).
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
PKG_NAME="kyoteimania"
VERSION="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' "${ROOT_DIR}/app-builder.json")"
ARCH="arm64"
DEB_NAME="${PKG_NAME}_${VERSION}_${ARCH}.deb"

mkdir -p "${ROOT_DIR}/build"

run_in_arm64() {
    if [ "$(uname -s)" = "Linux" ] && [ "$(uname -m)" = "aarch64" ] && command -v cargo >/dev/null 2>&1 && command -v dpkg-deb >/dev/null 2>&1; then
        bash -c "$1"
    else
        docker run --rm --platform linux/arm64 \
            -v "${ROOT_DIR}:/work" -w /work -e CARGO_TARGET_DIR=/work/target-arm64 rust:1-bookworm \
            bash -c "$1"
    fi
}

run_in_arm64 "
set -euo pipefail
cargo test --release about_info && cargo build --release

STAGE=/tmp/${PKG_NAME}-deb-stage
rm -rf \"\${STAGE}\"
mkdir -p \"\${STAGE}/DEBIAN\" \
         \"\${STAGE}/usr/bin\" \
         \"\${STAGE}/usr/share/APPLaunch/applications\" \
         \"\${STAGE}/usr/share/APPLaunch/share/images\" \
         \"\${STAGE}/usr/share/doc/${PKG_NAME}\"

install -m 0755 \"\${CARGO_TARGET_DIR:-target}/release/kyoteimania\" \"\${STAGE}/usr/bin/kyoteimania\"
install -m 0644 packaging/kyoteimania.desktop \"\${STAGE}/usr/share/APPLaunch/applications/kyoteimania.desktop\"
install -m 0644 packaging/kyoteimania.png \"\${STAGE}/usr/share/APPLaunch/share/images/kyoteimania.png\"
install -m 0644 LICENSE \"\${STAGE}/usr/share/doc/${PKG_NAME}/copyright\"

INSTALLED_KB=\$(du -sk \"\${STAGE}/usr\" | awk '{print \$1}')

cat > \"\${STAGE}/DEBIAN/control\" <<CTRL
Package: ${PKG_NAME}
Version: ${VERSION}
Section: utils
Priority: optional
Architecture: ${ARCH}
Maintainer: lafine1211 <lafine1211@users.noreply.github.com>
Installed-Size: \${INSTALLED_KB}
Depends: libc6 (>= 2.34), curl, fonts-noto-cjk
Recommends: anthy, libanthy1t64 | libanthy1
Homepage: https://github.com/lafine1211/KyoteiMania
Description: Previous-day trifecta prediction for Japanese boat racing
 Predicts every race from the official program and period statistics
 published the day before: four boats likely to finish in the top three,
 a six-combination main line and a confidence level. Each device downloads
 the official files itself. No betting function.
CTRL

cat > \"\${STAGE}/DEBIAN/postrm\" <<'POSTRM'
#!/bin/sh
# アンインストールすると、残したキャッシュと設定も消す
set -e
case \"\$1\" in
  remove|purge)
    rm -rf /dev/shm/kyoteimania
    for d in /root /home/*; do
      rm -rf \"\$d/.local/share/kyoteimania\" \"\$d/.config/kyoteimania\"
    done
    ;;
esac
exit 0
POSTRM
chmod 0755 \"\${STAGE}/DEBIAN/postrm\"

dpkg-deb --build --root-owner-group \"\${STAGE}\" \"build/${DEB_NAME}\"
rm -rf \"\${STAGE}\"
dpkg-deb -I \"build/${DEB_NAME}\"
dpkg-deb -c \"build/${DEB_NAME}\"
"

echo "Built: ${ROOT_DIR}/build/${DEB_NAME}"
