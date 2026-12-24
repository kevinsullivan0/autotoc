#!/bin/sh
set -eu

if [ "$(uname -s)" != Darwin ]; then
    printf '%s\n' "error: this PDFium bootstrap supports macOS only" >&2
    exit 1
fi
version=7763
x64_sha256=f455e0868ef7e5174a315de8789ee2b7a5544638d0ac7a3312ea7b68ebbc99cb
arm64_sha256=9acf49e46c68992cd40810e88264b1ad171805d02fd41c4cca336aad6653b333
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
destination="$root/vendor/pdfium"
download="$destination/download"
mkdir -p "$download"

case "$(uname -m)" in
    x86_64)
        archive="pdfium-mac-x64-${version}.tgz"
        upstream="pdfium-mac-x64.tgz"
        expected="$x64_sha256"
        ;;
    arm64)
        archive="pdfium-mac-arm64-${version}.tgz"
        upstream="pdfium-mac-arm64.tgz"
        expected="$arm64_sha256"
        ;;
    *)
        printf 'unsupported macOS architecture: %s\n' "$(uname -m)" >&2
        exit 2
        ;;
esac

path="$download/$archive"
url="https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F${version}/${upstream}"
verify() {
    actual=$(shasum -a 256 "$1" | awk '{print $1}')
    if [ "$actual" != "$expected" ]; then
        printf 'PDFium checksum mismatch: expected %s, got %s\n' "$expected" "$actual" >&2
        exit 1
    fi
}

if [ -f "$path" ]; then
    verify "$path"
else
    # Never cache a partial download or extract before verification.
    partial=$(mktemp "$download/.pdfium-XXXXXX")
    trap 'rm -f "$partial"' EXIT
    curl --fail --location --retry 2 --output "$partial" "$url"
    verify "$partial"
    mv "$partial" "$path"
fi

# A concurrent CLI may be loading the library. Extract to the same
# filesystem and rename only complete, changed files into place. The
# verified archives contain plain files and directories with simple names.
stage=$(mktemp -d "$destination/.unpack-XXXXXX")
trap 'rm -rf "$stage"' EXIT
tar -xzf "$path" -C "$stage"
test -s "$stage/lib/libpdfium.dylib"
(
    cd "$stage"
    find . -mindepth 1 -print | while IFS= read -r entry; do
        target="$destination/$entry"
        if [ -L "$target" ]; then
            printf 'refusing to replace symlink %s\n' "$target" >&2
            exit 1
        fi
        if [ -d "$entry" ]; then
            mkdir -p "$target"
        elif [ ! -f "$entry" ] || { [ -e "$target" ] && [ ! -f "$target" ]; }; then
            printf 'expected a regular file at %s\n' "$target" >&2
            exit 1
        elif ! cmp -s "$entry" "$target"; then
            mv -f "$entry" "$target"
        fi
    done
)
printf '%s\n' "$destination/lib/libpdfium.dylib"
