#!/bin/sh
set -eu
cd "$(dirname "$0")"
for name in unnumbered two_column inconsistent_typography legal_nested printed_toc ocr_scan; do
  pdflatex -interaction=batchmode -halt-on-error "$name.tex" >/dev/null
  pdflatex -interaction=batchmode -halt-on-error "$name.tex" >/dev/null
done
mv ocr_scan.pdf ocr_scan_source.pdf
mkdir -p .ocr_pages
pdftoppm -jpeg -r 170 ocr_scan_source.pdf .ocr_pages/page >/dev/null 2>&1
img2pdf .ocr_pages/page-*.jpg -o ocr_scan_raster.pdf
ocrmypdf --force-ocr --output-type pdf --quiet ocr_scan_raster.pdf ocr_scan.pdf
rm -rf .ocr_pages
rm -f ./*.aux ./*.log ./*.out ./*.toc
