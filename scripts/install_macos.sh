#!/bin/sh
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
destination=${AUTOTOC_INSTALL_DIR:-"$HOME/.local/bin"}

if [ "$(uname -s)" != "Darwin" ]; then
    printf '%s\n' "error: this installer currently supports macOS only" >&2
    exit 1
fi
if ! command -v cargo >/dev/null 2>&1; then
    printf '%s\n' "error: a Rust toolchain is required to build AutoTOC from source" >&2
    exit 1
fi

cd "$root"
./scripts/bootstrap_pdfium_macos.sh
target_dir=${CARGO_TARGET_DIR:-target}
cargo build --locked --release --target-dir "$target_dir"
mkdir -p "$destination"
for name in autotoc libpdfium.dylib; do
    path="$destination/$name"
    if [ -L "$path" ] || { [ -e "$path" ] && [ ! -f "$path" ]; }; then
        printf 'refusing to replace a symlink or non-file at %s\n' "$path" >&2
        exit 1
    fi
done

# Stage both files before replacing either one. A running executable can
# finish using the original inode while subsequent invocations use the new one.
stage=$(mktemp -d "$destination/.autotoc-install-XXXXXX")
trap 'rm -f "$stage/autotoc" "$stage/libpdfium.dylib"; rmdir "$stage"' EXIT
install -m 755 "$target_dir/release/autotoc" "$stage/autotoc"
install -m 755 vendor/pdfium/lib/libpdfium.dylib "$stage/libpdfium.dylib"
mv -f "$stage/libpdfium.dylib" "$destination/libpdfium.dylib"
mv -f "$stage/autotoc" "$destination/autotoc"

printf 'installed AutoTOC and PDFium in %s\n' "$destination"
shell_name=${SHELL:-}
shell_name=${shell_name##*/}
case ":$PATH:" in
    *":$destination:"*) ;;
    *)
        case "$shell_name" in
            zsh) shell_config="$HOME/.zshrc" ;;
            bash) shell_config="$HOME/.bashrc" ;;
            *) shell_config="your shell's startup file" ;;
        esac
        printf 'Add this line to %s:\n' "$shell_config"
        printf 'export PATH="%s:$PATH"\n' "$destination"
        case "$shell_name" in
            zsh|bash) printf 'Then run: source "%s"\n' "$shell_config" ;;
            *) printf '%s\n' "Then restart your shell." ;;
        esac
        ;;
esac
