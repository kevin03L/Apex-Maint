#!/bin/sh
# Construction native amd64 ou arm64, sans téléchargement de dépendance Cargo.
set -eu
cd "$(dirname "$0")/../.."
arch=$(dpkg --print-architecture)
case "$arch" in amd64|arm64) ;; *) echo "Architecture non prise en charge : $arch" >&2; exit 1;; esac
version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -1)
cargo build --release --offline --locked -p apex-server -p apex-maint-admin
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT HUP INT TERM
install -d "$root/DEBIAN" "$root/usr/bin" "$root/usr/share/apex-maint/static" "$root/usr/share/applications" "$root/usr/share/polkit-1/rules.d" "$root/lib/systemd/system" "$root/usr/share/doc/apex-maint" "$root/etc/apex-maint"
install -m755 target/release/apex-maint target/release/apex-maint-admin "$root/usr/bin/"
cp -R static/. "$root/usr/share/apex-maint/static/"
# Droits fixes : une copie depuis un volume Windows rendrait les fichiers web exécutables.
find "$root/usr/share/apex-maint/static" -type d -exec chmod 755 {} +
find "$root/usr/share/apex-maint/static" -type f -exec chmod 644 {} +
install -m644 packaging/linux/systemd/apex-maint.service "$root/lib/systemd/system/"
install -m644 packaging/linux/polkit/50-apex-maint.rules "$root/usr/share/polkit-1/rules.d/"
install -m644 packaging/linux/apex-maint-admin.desktop "$root/usr/share/applications/"
install -m644 README.md docs/INSTALLATION.md docs/ADMINISTRATION.md docs/IMPORT-ET-IA.md docs/MISE-EN-PRODUCTION.md "$root/usr/share/doc/apex-maint/"
# Chemin cité par IMPORT-ET-IA.md : demo/donnees-demo.json.
install -d "$root/usr/share/doc/apex-maint/demo"
install -m644 docs/demo/donnees-demo.json "$root/usr/share/doc/apex-maint/demo/"
install -m644 packaging/linux/copyright "$root/usr/share/doc/apex-maint/copyright"
install -m644 crates/apex-core/assets/fonts/LICENSE-LiberationSans.txt "$root/usr/share/doc/apex-maint/"
install -d "$root/usr/share/icons/hicolor/scalable/apps" "$root/usr/share/icons/hicolor/256x256/apps"
install -m644 packaging/icons/apex-maint.svg "$root/usr/share/icons/hicolor/scalable/apps/"
install -m644 packaging/icons/apex-maint-256.png "$root/usr/share/icons/hicolor/256x256/apps/apex-maint.png"
for script in postinst prerm postrm; do install -m755 "packaging/linux/debian/$script" "$root/DEBIAN/$script"; done
cat > "$root/DEBIAN/control" <<EOF
Package: apex-maint
Version: $version
Architecture: $arch
Maintainer: kevin03L
Depends: ca-certificates, libc6, libgcc-s1, libstdc++6, libx11-6, libxcb1, libxkbcommon0, libwayland-client0, libvulkan1, adduser
Section: utils
Priority: optional
Description: GMAO multi-sites Apex Maint
 Moteur, interface web et utilitaire d'administration.
EOF
mkdir -p dist
dpkg-deb --root-owner-group --build "$root" "dist/apex-maint_${version}_${arch}.deb"
# Nom seul dans l'empreinte : « sha256sum -c » doit fonctionner à côté du fichier téléchargé.
(cd dist && sha256sum "apex-maint_${version}_${arch}.deb" > "apex-maint_${version}_${arch}.deb.sha256")
