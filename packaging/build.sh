#!/bin/sh
# Builds the download: target/package/phosphor-linux-x86_64.tar.xz and its checksum. Needs what building
# Phosphor needs, and python3. Programs run on systems with the same glibc as this one or newer, so
# releases are built in an older Debian (.github/workflows/release.yml).
set -eu
cd "$(dirname "$0")/.."
PATH="$PATH:$HOME/.cargo/bin"
NAME=phosphor-linux-x86_64
OUT=target/package
BUILT="${CARGO_TARGET_DIR:-target}/dist"
VERSION=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)

cargo build --locked --profile dist

rm -rf "$OUT"
P="$OUT/phosphor"
mkdir -p "$P/bin"
cp "$BUILT/phosphor" "$P/bin/"
# every plugin: its folder without the source, and its program
find plugins -name plugin.toml | sort | while read -r toml; do
  dir=$(dirname "$toml")
  prog=$(sed -n 's/^command = \["\([^"]*\)"\].*/\1/p' "$toml")
  cp "$BUILT/$prog" "$P/bin/"
  mkdir -p "$P/$dir"
  (cd "$dir" && tar -cf - --exclude=./src --exclude=./Cargo.toml .) | tar -xf - -C "$P/$dir"
done
cp -r web themepacks install-deps.sh LICENSE THIRD_PARTY_NOTICES.md "$P/"
cp packaging/run.sh "$P/"
sed "s/@VERSION@/$VERSION/" packaging/README.txt > "$P/README.txt"
python3 packaging/licenses.py > "$P/THIRD_PARTY_LICENSES.txt"
chmod +x "$P/run.sh" "$P/install-deps.sh"

# xz: the programs share most of their code, which gzip cannot see (90 MB instead of 18)
tar -C "$OUT" --owner=0 --group=0 --numeric-owner --sort=name -cf - phosphor | xz -9e -T1 > "$OUT/$NAME.tar.xz"
(cd "$OUT" && sha256sum "$NAME.tar.xz" > "$NAME.tar.xz.sha256")
du -h "$OUT/$NAME.tar.xz"
