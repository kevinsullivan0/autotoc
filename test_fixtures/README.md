# Synthetic PDF outline fixtures

Small deterministic documents for exercising automatic bookmark generation. Build with `./build.sh`. The expected outline and fixture traits are recorded in `manifest.json`.

`ocr_scan.pdf` is rasterized from `ocr_scan_source.pdf` and passed through OCRmyPDF, so it has an OCR text layer but no bookmarks. Its expected outline is still listed as ground truth.
