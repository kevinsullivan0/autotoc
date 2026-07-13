# Source-publication readiness

This is a minimal audit for a possible source-only GitHub repository. It does
not authorize or perform publication.

## Ready

- MIT license is present at the repository root.
- `Cargo.lock` pins Rust dependencies.
- Local and CI builds use `--locked`.
- PDFium downloads are checksum-verified and its license/notices are packaged.
- Linked Rust dependency notices are collected reproducibly for local bundles.
- `target/`, `dist/`, `vendor/pdfium/`, `tmp/`, Python caches, and all real PDF
  corpus files/rendered pages under `test_pdfs/` are ignored.
- Synthetic fixtures remain reproducible from checked-in LaTeX sources.
- README contains bounded build, use, testing, licensing, and project-status
  guidance.
- A repository scan found no credential or private-key material in publishable
  source paths.

## Decisions intentionally deferred

- The repository is source-only: no GitHub binaries, Cargo publication, or
  Homebrew formula are planned. The artifact workflow has been replaced by
  test-only CI.
- Copyright-holder wording is confirmed as `Kevin Sullivan` without a middle
  initial.
- Repository name and short description.

No contribution guide, issue template, support policy machinery, or release
cadence is warranted for the stated personal, low-maintenance scope.

Linux remains a plausible port rather than a supported target. The Rust backend
already discovers the platform PDFium name, but Linux installation should not be
advertised until the pinned x86_64 and arm64 native archives have independently
verified checksums and an end-to-end Linux smoke test.
