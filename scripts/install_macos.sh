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
cargo build --locked --release
mkdir -p "$destination"
cp target/release/autotoc "$destination/autotoc"
cp vendor/pdfium/lib/libpdfium.dylib "$destination/libpdfium.dylib"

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
