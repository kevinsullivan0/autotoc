# Bounded legal validation

The legal validation PDFs are authoritative public documents downloaded from
U.S. government websites. The files themselves remain ignored; the reproducible
test metadata and source URLs are retained here.

| Case | Source | Tested pages | Expected behavior |
|---|---|---:|---|
| *Goldey v. Fields*, 606 U.S. ___ (2025) | `https://www.supremecourt.gov/opinions/24pdf/606us2r67_8nka.pdf` | 1-6 | No false navigation headings from case citations or the centered proof stamp |
| Federal Rules of Evidence (Dec. 1, 2024) | `https://www.uscourts.gov/sites/default/files/2025-02/federal-rules-of-evidence-dec-1-2024_0.pdf` | 1-20 | Recover Rules 101-107, 201, 301-302, and 401-406 under Articles |
| Federal Rules of Civil Procedure (Dec. 1, 2024) | `https://www.uscourts.gov/sites/default/files/2025-02/federal-rules-of-civil-procedure-dec-1-2024_0.pdf` | 1-20 | Recover Rules 1-4 beneath Titles I-II |

Run `python3 prototype/legal_validation.py` after placing these files under
`test_pdfs/legal_validation/` with the filenames declared by the script. Missing
private/local files are skipped; tested disagreements fail the command.
