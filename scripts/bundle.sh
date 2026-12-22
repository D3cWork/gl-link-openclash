#!/bin/sh
# Builds the extension for each router CPU and packs it as GL-Link installs it:
#   dist/<id>.tar.gz          <id>/manifest.json, <id>/locales/<lang>.json,
#                             <id>/bin/<target>/<exec>
#   dist/<id>.tar.gz.sha256   its SHA-256, which GL-Link pins
# Needs cargo-zigbuild and zig. The manifest's version must be Cargo.toml's.
set -eu
cd "$(dirname "$0")/.."
TARGETS="aarch64-unknown-linux-musl armv7-unknown-linux-musleabihf"
field() { sed -n "s/.*\"$1\": *\"\([^\"]*\)\".*/\1/p" manifest.json; }
id=$(field id); exec_name=$(field exec); version=$(field version)
cargo_version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
[ "$version" = "$cargo_version" ] || { echo "manifest.json says $version, Cargo.toml $cargo_version" >&2; exit 1; }
rm -rf dist && mkdir -p "dist/$id"
cp manifest.json "dist/$id/"
cp -R locales "dist/$id/"
for t in $TARGETS; do
    cargo zigbuild --release --target "$t" --quiet
    mkdir -p "dist/$id/bin/$t"
    cp "target/$t/release/$exec_name" "dist/$id/bin/$t/"
done
# Reproducible: no owner, no mtime, files in order. GNU tar (Linux, the release workflow) and
# bsdtar (macOS) name the owner flags differently.
if tar --version 2>/dev/null | grep -q GNU; then
    owner="--owner=0 --group=0 --numeric-owner"
else
    owner="--uid 0 --gid 0 --uname root --gname root"
fi
(cd dist && find "$id" -exec touch -h -t 202601010000 {} + && \
    find "$id" | LC_ALL=C sort > files && \
    COPYFILE_DISABLE=1 tar --no-recursion $owner -cf "$id.tar" -T files && \
    rm files && gzip -9nf "$id.tar")
# Never publish a bundle without its manifest, its languages and a program for each CPU.
listing=$(tar -tzf "dist/$id.tar.gz")
for need in "$id/manifest.json" $(cd locales && for l in *.json; do echo "$id/locales/$l"; done) $(for t in $TARGETS; do echo "$id/bin/$t/$exec_name"; done); do
    echo "$listing" | grep -qx "$need" || { echo "the bundle lacks $need" >&2; exit 1; }
done
rm -rf "dist/$id"
if command -v sha256sum >/dev/null; then sha256sum "dist/$id.tar.gz"; else shasum -a 256 "dist/$id.tar.gz"; fi | cut -d' ' -f1 > "dist/$id.tar.gz.sha256"
echo "dist/$id.tar.gz $version $(cat "dist/$id.tar.gz.sha256")"
