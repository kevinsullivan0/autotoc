#!/bin/sh
# Assemble a local, host-specific bundle. No upload or publication.
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"

if [ "$(uname -s)" = Darwin ]; then
    ./scripts/bootstrap_pdfium_macos.sh
fi
target_dir=${CARGO_TARGET_DIR:-target}
cargo build --locked --release --target-dir "$target_dir"
python3 scripts/package_release.py "$target_dir/release/autotoc" "${AUTOTOC_DIST_DIR:-dist}"
