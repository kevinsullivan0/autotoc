#!/bin/sh
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"

cargo build --locked --release
version=$(./target/release/autotoc --version | awk '{print $2}')
target=$(rustc -vV | awk '/^host:/ {print $2}')
dist="dist/autotoc-${version}-${target}"
mkdir -p "$dist"
cp target/release/autotoc "$dist/autotoc"
cp LICENSE "$dist/LICENSE"
python3 scripts/collect_rust_licenses.py "$dist/licenses/rust"
if [ -f vendor/pdfium/lib/libpdfium.dylib ]; then
    cp vendor/pdfium/lib/libpdfium.dylib "$dist/libpdfium.dylib"
    mkdir -p "$dist/licenses/pdfium"
    cp vendor/pdfium/LICENSE "$dist/licenses/pdfium/LICENSE"
    cp -R vendor/pdfium/licenses/. "$dist/licenses/pdfium/"
fi

if command -v shasum >/dev/null 2>&1; then
    if [ -f "$dist/libpdfium.dylib" ]; then
        (cd "$dist" && shasum -a 256 autotoc libpdfium.dylib > SHA256SUMS)
    else
        (cd "$dist" && shasum -a 256 autotoc > SHA256SUMS)
    fi
else
    if [ -f "$dist/libpdfium.dylib" ]; then
        (cd "$dist" && sha256sum autotoc libpdfium.dylib > SHA256SUMS)
    else
        (cd "$dist" && sha256sum autotoc > SHA256SUMS)
    fi
fi

printf '%s\n' "$dist"
