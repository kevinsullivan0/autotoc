# Local release checks

The project ships as source. A local release check creates no remote tag,
upload or package publication.

## Build and inspect

- Use `cargo build --locked --release` with the checked-in lockfile. The
  package manifest disables Cargo publication. Its include list limits the
  source archive to implementation, tests, scripts, documentation and
  generated fixtures.
- Follow the [development checks](../README.md#check-the-build). The CI
  matrix exercises PDFium on macOS and Poppler on Linux. It runs tests
  without publishing artifacts. A local macOS run cannot verify the remote
  runners or a Linux PDFium installation.
- Use `./scripts/release_local.sh` for a local host bundle. On macOS this
  includes the verified PDFium library, upstream notices, target-specific
  Rust notices, usage, release notes, project README and MIT license. From
  the new directory run `shasum -a 256 -c SHA256SUMS`, then `./autotoc
  --version` and a PDFium preview without `AUTOTOC_PDFIUM_LIB`.
- An existing, different bundle is left untouched. Use a fresh
  `AUTOTOC_DIST_DIR` to compare builds.

## Check the source boundary

```sh
git status --short
git ls-files '*.pdf'
git diff --cached --check
cargo package --locked --list
```

Only the eight generated PDFs under `test_fixtures/` belong in the source
tree. Keep `test_pdfs/` samples, `validation.local.json`, `tmp/`, `target/`,
`dist/`, downloaded PDFium and interpreter caches out of Git. Inspect new
paths and staged changes for private sample names, extracted content,
local machine paths and credentials. Use `--allow-dirty` only for a preliminary
package listing while preparing changes.

Copyright is held by Kevin Sullivan. The historical wrapper is retained as
a reference. See [licensing](../README.md#licensing) for its relationship
to the separately installed `pdf.tocgen` program. Distribution channels,
Windows support and a maintenance schedule remain outside the current scope.
