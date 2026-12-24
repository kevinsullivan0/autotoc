use autotoc::pdfium_extract::PdfiumBackend;
use lopdf::{Document as PdfDocument, dictionary};
use pdfium_render::prelude::*;
use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{OnceLock, mpsc},
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

type PdfiumJob = Box<dyn FnOnce(&Pdfium) + Send>;

static PDFIUM_WORKER: OnceLock<Option<mpsc::Sender<PdfiumJob>>> = OnceLock::new();

fn autotoc_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_autotoc"))
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("test_fixtures")
        .join(name)
}

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("autotoc-it-{label}-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_autotoc(args: &[&str], stdin_data: Option<&[u8]>) -> std::process::Output {
    let mut cmd = Command::new(autotoc_bin());
    cmd.args(["--color", "never"])
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if stdin_data.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd.spawn().expect("failed to spawn autotoc");
    if let Some(data) = stdin_data {
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(data)
            .expect("failed to write stdin");
    }
    child.wait_with_output().expect("failed to wait on autotoc")
}

fn count_link_annots(pdf: &PdfDocument, page_number: u32) -> usize {
    let pages = pdf.get_pages();
    let page_id = pages[&page_number];
    let dict = pdf.get_dictionary(page_id).unwrap();
    let Ok(annots_obj) = dict.get(b"Annots") else {
        return 0;
    };
    let annots = match annots_obj {
        lopdf::Object::Array(arr) => arr.clone(),
        lopdf::Object::Reference(id) => pdf.get_object(*id).unwrap().as_array().unwrap().clone(),
        _ => return 0,
    };
    annots
        .iter()
        .filter(|item| {
            let resolved = match item {
                lopdf::Object::Reference(id) => pdf.get_object(*id).ok(),
                other => Some(*other),
            };
            resolved
                .and_then(|o| o.as_dict().ok())
                .and_then(|d| d.get(b"Subtype").ok())
                .and_then(|s| s.as_name().ok())
                == Some(b"Link")
        })
        .count()
}

fn with_test_pdfium(f: impl FnOnce(&Pdfium) + Send + 'static) {
    let sender = PDFIUM_WORKER.get_or_init(|| {
        let lib = PdfiumBackend::discover()?;
        let (tx, rx) = mpsc::channel::<PdfiumJob>();
        thread::spawn(move || {
            let bindings = Pdfium::bind_to_library(&lib).expect("bind PDFium");
            let pdfium = Pdfium::new(bindings);
            while let Ok(job) = rx.recv() {
                job(&pdfium);
            }
        });
        Some(tx)
    });
    let Some(tx) = sender else {
        return;
    };
    let (done_tx, done_rx) = mpsc::channel::<Result<(), String>>();
    tx.send(Box::new(move |pdfium| {
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(pdfium))).map_err(
            |payload| {
                payload
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                    .unwrap_or_else(|| "panic inside PDFium verification".into())
            },
        );
        let _ = done_tx.send(res);
    }))
    .expect("PDFium worker thread exited");
    if let Err(msg) = done_rx.recv().expect("PDFium worker response") {
        panic!("{msg}");
    }
}

fn verify_links_with_pdfium(pdf_path: &Path, page_number: u32, expected_targets: &[u32]) {
    let pdf_path = pdf_path.to_path_buf();
    let expected_targets = expected_targets.to_vec();
    with_test_pdfium(move |pdfium| {
        let doc = pdfium
            .load_pdf_from_file(&pdf_path, None)
            .expect("PDFium load generated PDF");
        let page = doc
            .pages()
            .get((page_number - 1) as PdfPageIndex)
            .expect("get TOC page");
        let mut resolved_targets = Vec::new();
        for link in page.links().iter() {
            let rect = link.rect().expect("link rect");
            assert!(rect.width().value > 5.0 && rect.height().value > 3.0);
            if let Some(action) = link.action()
                && let Some(local) = action.as_local_destination_action()
                && let Ok(dest) = local.destination()
                && let Ok(idx) = dest.page_index()
            {
                resolved_targets.push(idx as u32 + 1);
            }
        }
        assert_eq!(
            resolved_targets, expected_targets,
            "PDFium resolved GoTo targets on page {page_number}"
        );
    });
}

#[test]
fn inspect_reports_outline_and_structure_metadata() {
    let pdf = fixture("printed_toc.pdf");
    let out = run_autotoc(&["inspect", pdf.to_str().unwrap(), "--outline"], None);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["page_count"], 10);
    assert_eq!(json["has_outline"], true);
    assert!(json["outline_count"].as_u64().unwrap() >= 10);
    assert!(json["outline"].as_array().unwrap().len() >= 10);
    assert!(json.get("has_struct_tree").is_some());
}

#[test]
fn composable_ir_pipeline_via_stdin_and_stdout() {
    let pdf = fixture("printed_toc.pdf");
    let infer = run_autotoc(
        &[
            "infer",
            pdf.to_str().unwrap(),
            "--pages",
            "all",
            "--format",
            "ir",
        ],
        None,
    );
    assert!(
        infer.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&infer.stderr)
    );

    // Pipe IR into `validate -`
    let validate = run_autotoc(&["validate", "-"], Some(&infer.stdout));
    assert!(
        validate.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&validate.stderr)
    );
    assert!(String::from_utf8_lossy(&validate.stdout).contains("valid autotoc-ir-v1"));

    // Pipe IR into `policy - --policy minimal`
    let pol = run_autotoc(&["policy", "-", "--policy", "minimal"], Some(&infer.stdout));
    assert!(
        pol.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&pol.stderr)
    );
    let minimal: Vec<Value> = serde_json::from_slice(&pol.stdout).unwrap();
    assert_eq!(minimal.len(), 4);

    // Pipe IR into `sidecar - --output -`
    let sidecar = run_autotoc(&["sidecar", "-", "--output", "-"], Some(&infer.stdout));
    assert!(
        sidecar.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&sidecar.stderr)
    );
    let lines: Vec<&str> = std::str::from_utf8(&sidecar.stdout)
        .unwrap()
        .lines()
        .collect();
    assert_eq!(lines.len(), 11);
    let first_record: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(first_record["policy"], "publisher");

    // Direct PDF preview works without pre-generating IR
    let preview = run_autotoc(&["preview", pdf.to_str().unwrap()], None);
    assert!(
        preview.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&preview.stderr)
    );
    assert!(String::from_utf8_lossy(&preview.stdout).contains("Foundations"));
}

#[test]
fn toc_links_end_to_end_add_missing_replace_preserve_and_dry_run() {
    let pdf = fixture("printed_toc.pdf");
    let src_bytes_before = fs::read(&pdf).unwrap();
    let dir = temp_dir("toc-links");

    // 1. Read-only `toc-links` inspection
    let inspect_links = run_autotoc(&["toc-links", pdf.to_str().unwrap()], None);
    assert!(
        inspect_links.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&inspect_links.stderr)
    );
    let plan: Value = serde_json::from_slice(&inspect_links.stdout).unwrap();
    assert_eq!(plan["schema_version"], "autotoc-toc-links-v1");
    assert_eq!(plan["parsed_count"], 15);
    assert_eq!(plan["existing_links_count"], 11);
    assert_eq!(plan["resolved"].as_array().unwrap().len(), 15);
    assert_eq!(plan["unresolved"].as_array().unwrap().len(), 0);

    // 2. `--dry-run --json` enforces preflight checks and writes nothing
    let dry_out = dir.join("should_not_exist.pdf");
    let dry_missing_mode = run_autotoc(
        &[
            "generate",
            pdf.to_str().unwrap(),
            "--output",
            dry_out.to_str().unwrap(),
            "--toc-links",
            "--dry-run",
            "--json",
        ],
        None,
    );
    assert!(
        !dry_missing_mode.status.success(),
        "dry-run must reject existing outline without preserve/merge/replace flag"
    );

    let dry_same_path = run_autotoc(
        &[
            "generate",
            pdf.to_str().unwrap(),
            "--output",
            pdf.to_str().unwrap(),
            "--replace-existing",
            "--dry-run",
        ],
        None,
    );
    assert!(
        !dry_same_path.status.success(),
        "dry-run must reject output == input"
    );

    let dry = run_autotoc(
        &[
            "generate",
            pdf.to_str().unwrap(),
            "--output",
            dry_out.to_str().unwrap(),
            "--replace-existing",
            "--toc-links",
            "--dry-run",
            "--json",
        ],
        None,
    );
    assert!(
        dry.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&dry.stderr)
    );
    assert!(!dry_out.exists(), "dry-run must not write output PDF");
    let dry_json: Value = serde_json::from_slice(&dry.stdout).unwrap();
    assert_eq!(dry_json["dry_run"], true);
    assert_eq!(dry_json["outline_preserved"], false);
    assert_eq!(dry_json["bookmarks_planned"], 11);
    assert_eq!(dry_json["toc_link_plan"]["resolved_count"], 15);
    assert_eq!(dry_json["toc_link_plan"]["existing_links_count"], 11);

    // 3. Default `add-missing` mode: preserves 11 existing links on p.2, adds 4 missing links on p.3
    let add_out = dir.join("add_missing.pdf");
    let add = run_autotoc(
        &[
            "generate",
            pdf.to_str().unwrap(),
            "--output",
            add_out.to_str().unwrap(),
            "--preserve-existing",
            "--toc-links",
            "--json",
        ],
        None,
    );
    assert!(
        add.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&add.stderr)
    );
    let add_json: Value = serde_json::from_slice(&add.stdout).unwrap();
    assert_eq!(add_json["outline_preserved"], true);
    assert_eq!(add_json["toc_links"]["links_added"], 4);
    assert_eq!(add_json["toc_links"]["skipped_existing"], 11);

    let loaded = PdfDocument::load(&add_out).unwrap();
    assert_eq!(count_link_annots(&loaded, 2), 11);
    assert_eq!(count_link_annots(&loaded, 3), 4);
    // Independent PDFium link readback on page 3: Assessment(p.8), Measures(p.8), Interpretation(p.8), Closing Notes(p.10)
    verify_links_with_pdfium(&add_out, 3, &[8, 8, 8, 10]);

    // 4. `replace` mode with `box` style: replaces p.2's 11 links cleanly and adds p.3's 4 links
    let rep_out = dir.join("replaced.pdf");
    let rep = run_autotoc(
        &[
            "generate",
            pdf.to_str().unwrap(),
            "--output",
            rep_out.to_str().unwrap(),
            "--replace-existing",
            "--toc-links",
            "--toc-link-mode",
            "replace",
            "--toc-link-style",
            "box",
            "--json",
        ],
        None,
    );
    assert!(
        rep.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&rep.stderr)
    );
    let rep_json: Value = serde_json::from_slice(&rep.stdout).unwrap();
    assert_eq!(rep_json["toc_links"]["links_added"], 15);
    assert_eq!(rep_json["toc_links"]["replaced_existing"], 11);
    let rep_doc = PdfDocument::load(&rep_out).unwrap();
    assert_eq!(count_link_annots(&rep_doc, 2), 11);
    assert_eq!(count_link_annots(&rep_doc, 3), 4);
    verify_links_with_pdfium(&rep_out, 2, &[4, 4, 4, 6, 6, 6, 7, 8, 8, 8, 10]);
    verify_links_with_pdfium(&rep_out, 3, &[8, 8, 8, 10]);

    // 5. Refuse overwrite
    let overwrite = run_autotoc(
        &[
            "generate",
            pdf.to_str().unwrap(),
            "--output",
            rep_out.to_str().unwrap(),
            "--replace-existing",
        ],
        None,
    );
    assert!(!overwrite.status.success());

    // Confirm source fixture is byte-for-byte untouched
    assert_eq!(src_bytes_before, fs::read(&pdf).unwrap());
    let _ = fs::remove_dir_all(&dir);
}

fn link_annot_rects(pdf: &PdfDocument, page_number: u32) -> Vec<[f64; 4]> {
    let pages = pdf.get_pages();
    let page_id = pages[&page_number];
    let dict = pdf.get_dictionary(page_id).unwrap();
    let Ok(annots_obj) = dict.get(b"Annots") else {
        return Vec::new();
    };
    let annots = match annots_obj {
        lopdf::Object::Array(arr) => arr.clone(),
        lopdf::Object::Reference(id) => pdf.get_object(*id).unwrap().as_array().unwrap().clone(),
        _ => return Vec::new(),
    };
    annots
        .iter()
        .filter_map(|item| {
            let resolved = match item {
                lopdf::Object::Reference(id) => pdf.get_object(*id).ok(),
                other => Some(other),
            }?;
            let d = resolved.as_dict().ok()?;
            if d.get(b"Subtype").ok()?.as_name().ok()? != b"Link" {
                return None;
            }
            let arr = d.get(b"Rect").ok()?.as_array().ok()?;
            let vals: Vec<f64> = arr
                .iter()
                .filter_map(|v| match v {
                    lopdf::Object::Real(f) => Some(*f as f64),
                    lopdf::Object::Integer(i) => Some(*i as f64),
                    _ => None,
                })
                .collect();
            (vals.len() == 4).then_some([vals[0], vals[1], vals[2], vals[3]])
        })
        .collect()
}

#[test]
fn cropped_and_rotated_pages_preserve_exact_user_space_link_rects() {
    let src = fixture("printed_toc.pdf");
    let dir = temp_dir("crop-rotate");

    // Baseline uncropped, unrotated page 3 link rects.
    let base_out = dir.join("base.pdf");
    let base_res = run_autotoc(
        &[
            "generate",
            src.to_str().unwrap(),
            "--output",
            base_out.to_str().unwrap(),
            "--replace-existing",
            "--toc-links",
            "--toc-link-mode",
            "replace",
        ],
        None,
    );
    assert!(
        base_res.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&base_res.stderr)
    );
    let base_doc = PdfDocument::load(&base_out).unwrap();
    let expected = link_annot_rects(&base_doc, 3);
    assert_eq!(expected.len(), 4);

    // Test both moderate and aggressive CropBox offsets on page 3 (where all TOC rows sit
    // at user-space y = 630..692, inside both CropBoxes).
    for (label, crop) in [
        ("crop_20_30", [20.0_f32, 30.0, 592.0, 762.0]),
        ("crop_50_80", [50.0_f32, 80.0, 562.0, 712.0]),
    ] {
        let mut doc = PdfDocument::load(&src).unwrap();
        let p3 = doc.get_pages()[&3];
        doc.get_dictionary_mut(p3).unwrap().set(
            "CropBox",
            lopdf::Object::Array(crop.into_iter().map(lopdf::Object::Real).collect()),
        );
        let in_path = dir.join(format!("{label}_in.pdf"));
        let out_path = dir.join(format!("{label}_out.pdf"));
        doc.save(&in_path).unwrap();

        let res = run_autotoc(
            &[
                "generate",
                in_path.to_str().unwrap(),
                "--output",
                out_path.to_str().unwrap(),
                "--replace-existing",
                "--toc-links",
                "--toc-link-mode",
                "replace",
            ],
            None,
        );
        assert!(
            res.status.success(),
            "{label} stderr: {}",
            String::from_utf8_lossy(&res.stderr)
        );
        let out_doc = PdfDocument::load(&out_path).unwrap();
        let actual = link_annot_rects(&out_doc, 3);
        assert_eq!(
            actual.len(),
            expected.len(),
            "{label}: expected 4 links on cropped page 3, got {actual:?}"
        );
        for (idx, (a, e)) in actual.iter().zip(expected.iter()).enumerate() {
            for c in 0..4 {
                assert!(
                    (a[c] - e[c]).abs() < 0.6,
                    "{label} link[{idx}] coord[{c}]: actual={a:?} expected={e:?}"
                );
            }
        }
        verify_links_with_pdfium(&out_path, 3, &[8, 8, 8, 10]);
    }

    // Build real spec-compliant rotated TOC PDFs (/Rotate 90, 180, 270) where the content
    // stream is rotated correspondingly via `cm` so text displays upright left-to-right.
    // Verify that generated /Link rects land directly on the rotated text objects and PDFium
    // resolves every GoTo target page accurately.
    for rot in [90_i64, 180, 270] {
        let mut doc = PdfDocument::with_version("1.7");
        let font_id = doc.add_object(lopdf::dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
        });
        let resources_id = doc.add_object(lopdf::dictionary! {
            "Font" => lopdf::dictionary! {
                "F1" => font_id,
            },
        });
        let pages_id = doc.add_object(lopdf::dictionary! {
            "Type" => "Pages",
            "Kids" => Vec::<lopdf::Object>::new(),
            "Count" => 4,
        });

        let (llx, lly, urx, ury) = (20.0_f64, 30.0_f64, 592.0_f64, 762.0_f64);
        let cm = match rot {
            90 => format!("0 1 -1 0 {urx} {lly} cm"),
            180 => format!("-1 0 0 -1 {urx} {ury} cm"),
            270 => format!("0 -1 1 0 {llx} {ury} cm"),
            _ => unreachable!(),
        };
        let vis_h = if matches!(rot, 90 | 270) {
            urx - llx
        } else {
            ury - lly
        };
        // Place TOC near top of visual page (y from visual bottom = vis_h - top).
        let toc_stream = format!(
            "q {cm} \
             BT /F1 16 Tf 50 {} Td (Contents) Tj ET \
             BT /F1 11 Tf 50 {} Td (1 Foundations . . . . . . . . . . 1) Tj ET \
             BT /F1 11 Tf 50 {} Td (2 Methods . . . . . . . . . . . . 2) Tj ET \
             BT /F1 11 Tf 50 {} Td (3 Conclusions . . . . . . . . . . 3) Tj ET \
             Q",
            vis_h - 60.0,
            vis_h - 100.0,
            vis_h - 120.0,
            vis_h - 140.0,
        );
        let toc_content = doc.add_object(lopdf::Stream::new(
            lopdf::dictionary! {},
            toc_stream.into_bytes(),
        ));
        let p1 = doc.add_object(lopdf::dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "CropBox" => vec![20.into(), 30.into(), 592.into(), 762.into()],
            "Rotate" => rot,
            "Resources" => resources_id,
            "Contents" => toc_content,
        });

        let mut kids = vec![lopdf::Object::Reference(p1)];
        for (heading, body) in [
            (
                "1 Foundations",
                "This section introduces foundational concepts and definitions for the work.",
            ),
            (
                "2 Methods",
                "This section describes experimental methods and mathematical derivations.",
            ),
            (
                "3 Conclusions",
                "This section summarizes findings and outlines directions for future study.",
            ),
        ] {
            let stream_bytes = format!(
                "BT /F1 16 Tf 72 700 Td ({heading}) Tj ET \
                 BT /F1 11 Tf 72 670 Td ({body}) Tj ET"
            )
            .into_bytes();
            let content = doc.add_object(lopdf::Stream::new(lopdf::dictionary! {}, stream_bytes));
            let page = doc.add_object(lopdf::dictionary! {
                "Type" => "Page",
                "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
                "Resources" => resources_id,
                "Contents" => content,
            });
            kids.push(lopdf::Object::Reference(page));
        }
        doc.get_dictionary_mut(pages_id).unwrap().set("Kids", kids);
        let catalog_id = doc.add_object(lopdf::dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
        });
        doc.trailer.set("Root", catalog_id);

        let in_path = dir.join(format!("rot{rot}_cropped_in.pdf"));
        let out_path = dir.join(format!("rot{rot}_cropped_out.pdf"));
        doc.save(&in_path).unwrap();

        let res = run_autotoc(
            &[
                "generate",
                in_path.to_str().unwrap(),
                "--output",
                out_path.to_str().unwrap(),
                "--toc-links",
                "--json",
            ],
            None,
        );
        assert!(
            res.status.success(),
            "rot{rot} stderr: {}",
            String::from_utf8_lossy(&res.stderr)
        );
        let summary: Value = serde_json::from_slice(&res.stdout).unwrap();
        assert_eq!(
            summary["toc_links"]["links_added"], 3,
            "rot{rot}: expected 3 TOC links, got {summary}"
        );

        // Verify with PDFium: links resolve to pages [2, 3, 4] AND every link rect overlaps
        // its corresponding text object in PDF user space!
        verify_links_with_pdfium(&out_path, 1, &[2, 3, 4]);
        let check_path = out_path.clone();
        with_test_pdfium(move |pdfium| {
            let pdoc = pdfium.load_pdf_from_file(&check_path, None).unwrap();
            let page = pdoc.pages().get(0).unwrap();
            let text_rects: Vec<[f64; 4]> = page
                .objects()
                .iter()
                .filter_map(|o| o.as_text_object().and_then(|t| t.bounds().ok()))
                .map(|b| {
                    [
                        b.left().value as f64,
                        b.bottom().value as f64,
                        b.right().value as f64,
                        b.top().value as f64,
                    ]
                })
                .collect();
            for link in page.links().iter() {
                let lr = link.rect().unwrap();
                let lbox = [
                    lr.left().value as f64,
                    lr.bottom().value as f64,
                    lr.right().value as f64,
                    lr.top().value as f64,
                ];
                let overlaps_text = text_rects.iter().any(|tb| {
                    let ix = lbox[2].min(tb[2]) - lbox[0].max(tb[0]);
                    let iy = lbox[3].min(tb[3]) - lbox[1].max(tb[1]);
                    ix > 5.0 && iy > 5.0
                });
                assert!(
                    overlaps_text,
                    "rot{rot}: link rect {lbox:?} did not overlap any PDFium text object {text_rects:?}"
                );
            }
        });
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn pdfium_is_discovered_when_invoked_outside_repo_root() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let vendor_lib = manifest_dir
        .join("vendor/pdfium/lib")
        .join(pdfium_render::prelude::Pdfium::pdfium_platform_library_name());
    if !vendor_lib.is_file() {
        return;
    }
    let sample_pdf = manifest_dir.join("test_fixtures/two_column.pdf");
    let output = Command::new(env!("CARGO_BIN_EXE_autotoc"))
        .current_dir(std::env::temp_dir())
        .env_remove("AUTOTOC_PDFIUM_LIB")
        .args(["inspect", sample_pdf.to_str().unwrap()])
        .output()
        .expect("run autotoc inspect from temp dir");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let parsed: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        parsed["pdfium_available"], true,
        "expected pdfium_available=true when invoked outside repo root, got {parsed}"
    );
}

#[test]
fn over_range_pages_clamp_cleanly_in_pdfium_and_reject_invalid_start() {
    let pdf = fixture("unnumbered.pdf"); // 3 pages
    // Default `--pages 1-10` and explicit `--pages 1-5` must succeed in PDFium without
    // emitting a Poppler fallback warning, and IR must record clamped page bounds [1, 3].
    let infer = run_autotoc(
        &[
            "infer",
            pdf.to_str().unwrap(),
            "--pages",
            "1-5",
            "--format",
            "ir",
        ],
        None,
    );
    assert!(
        infer.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&infer.stderr)
    );
    let stderr = String::from_utf8_lossy(&infer.stderr);
    assert!(
        !stderr.contains("falling back to Poppler"),
        "expected clean PDFium clamping without Poppler fallback, got stderr: {stderr}"
    );
    let ir: Value = serde_json::from_slice(&infer.stdout).unwrap();
    assert_eq!(ir["pages"], serde_json::json!([1, 3]));

    // Start page past end of PDF must error cleanly instead of returning empty success.
    let bad = run_autotoc(
        &["extract", pdf.to_str().unwrap(), "--pages", "10-12"],
        None,
    );
    assert!(
        !bad.status.success(),
        "expected error when start page exceeds PDF length"
    );
    assert!(
        String::from_utf8_lossy(&bad.stderr).contains("but the PDF has 3 pages"),
        "unexpected stderr: {}",
        String::from_utf8_lossy(&bad.stderr)
    );
}

#[test]
fn open_ranges_match_bounded_previews_and_reject_overflow() {
    let pdf = fixture("printed_toc.pdf");
    let preview =
        |pages: &str| run_autotoc(&["preview", pdf.to_str().unwrap(), "--pages", pages], None);
    let bounded = preview("4-999");
    let open = preview("4-");
    assert!(open.status.success() && bounded.status.success());
    assert!(!open.stdout.is_empty());
    assert_eq!(open.stdout, bounded.stdout);
    let bad = preview("4294967295");
    assert!(!bad.status.success());
    assert!(bad.stdout.is_empty());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("but the PDF has"));
}

#[test]
fn broken_pipe_exits_cleanly_without_panic() {
    let pdf = fixture("printed_toc.pdf");
    let mut child = Command::new(autotoc_bin())
        .args([
            "--color",
            "never",
            "extract",
            pdf.to_str().unwrap(),
            "--pages",
            "all",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn autotoc");
    // Read just 1 byte and immediately drop stdout to trigger EPIPE on the child.
    {
        use std::io::Read;
        let mut stdout = child.stdout.take().unwrap();
        let mut byte = [0u8; 1];
        let _ = stdout.read(&mut byte);
    }
    let output = child.wait_with_output().expect("wait on autotoc");
    assert!(
        output.status.success(),
        "expected clean exit 0 on broken pipe, got {:?}, stderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("panicked"),
        "broken pipe must not panic, got stderr: {stderr}"
    );
}

#[test]
fn long_extractions_keep_page_order_and_global_limits_across_batches() {
    if PdfiumBackend::discover().is_none() {
        return;
    }
    let dir = temp_dir("long-document");
    let input = dir.join("long.pdf");
    let mut pdf = PdfDocument::with_version("1.7");
    let font = pdf.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica"
    });
    let pages = pdf.new_object_id();
    let mut kids = Vec::new();
    for n in 1..=131 {
        let content = pdf.add_object(lopdf::Stream::new(
            dictionary! {},
            format!("BT /F 11 Tf 10 20 Td (Line {n}) Tj ET").into_bytes(),
        ));
        let page = pdf.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages, "Contents" => content,
            "MediaBox" => vec![0.into(),0.into(),128.into(),64.into()],
            "Resources" => dictionary! {"Font" => dictionary! {"F" => font}}
        });
        kids.push(page.into());
    }
    pdf.objects.insert(
        pages,
        dictionary! {
            "Type" => "Pages", "Kids" => kids, "Count" => 131
        }
        .into(),
    );
    let root = pdf.add_object(dictionary! {"Type"=>"Catalog", "Pages"=>pages});
    pdf.trailer.set("Root", root);
    pdf.save(&input).unwrap();

    let args = [
        "extract",
        input.to_str().unwrap(),
        "--backend",
        "pdfium",
        "--pages",
        "2-",
    ];
    let result = run_autotoc(&[&args[..], &["--visual-evidence"]].concat(), None);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let lines: Vec<Value> = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(lines.len(), 130);
    for (n, line) in (2..=131).zip(lines) {
        assert_eq!(line["page"], n);
        assert_eq!(line["text"], format!("Line {n}"));
        assert!(line["ink_density"].as_f64().unwrap() > 0.0);
    }
    let failure = run_autotoc(&[&args[..], &["--max-lines", "129"]].concat(), None);
    assert!(!failure.status.success());
    assert!(String::from_utf8_lossy(&failure.stderr).contains("memory guard"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn text_in_nested_forms_uses_page_coordinates_and_counts_toward_the_guard() {
    if PdfiumBackend::discover().is_none() {
        return;
    }
    use lopdf::{Object, Stream};
    let dir = temp_dir("nested-forms");
    let input = dir.join("nested.pdf");
    let mut pdf = PdfDocument::with_version("1.7");
    let font = pdf.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica"
    });
    let inner = pdf.add_object(Stream::new(dictionary! {
        "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(),0.into(),200.into(),100.into()],
        "Resources" => dictionary! {"Font" => dictionary! {"F" => font}}
    }, b"BT /F 10 Tf 10 20 Td (Inside) Tj ET".to_vec()));
    let outer = pdf.add_object(Stream::new(dictionary! {
        "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(),0.into(),240.into(),160.into()],
        "Resources" => dictionary! {"XObject" => dictionary! {"Inner" => inner}}
    }, b"q 1 0 0 1 20 30 cm /Inner Do Q".to_vec()));
    let content = pdf.add_object(Stream::new(
        dictionary! {},
        b"BT /F 9 Tf 30 750 Td (Header) Tj ET q 2 0 0 2 40 100 cm /Outer Do Q".to_vec(),
    ));
    let pages = pdf.new_object_id();
    let page = pdf.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages, "Contents" => content,
        "MediaBox" => vec![0.into(),0.into(),600.into(),800.into()],
        "Resources" => dictionary! {"Font"=>dictionary!{"F"=>font},"XObject"=>dictionary!{"Outer"=>outer}}
    });
    pdf.objects.insert(
        pages,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1
        }),
    );
    let root = pdf.add_object(dictionary! {"Type"=>"Catalog", "Pages"=>pages});
    pdf.trailer.set("Root", root);
    pdf.save(&input).unwrap();

    let args = ["extract", input.to_str().unwrap(), "--backend", "pdfium"];
    let result = run_autotoc(&args, None);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let lines: Vec<Value> = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(lines.len(), 2, "{lines:?}");
    let line = &lines[1];
    assert_eq!(line["text"], "Inside");
    // Baseline in page coordinates is (100, 200), at 20 pt.
    assert!(
        (99.0..105.0).contains(&line["x0"].as_f64().unwrap()),
        "{line}"
    );
    assert!(
        (598.0..602.0).contains(&line["bottom"].as_f64().unwrap()),
        "{line}"
    );
    assert_eq!(line["size"], 20.);
    let failure = run_autotoc(&[&args[..], &["--max-lines", "1"]].concat(), None);
    assert!(!failure.status.success());
    assert!(String::from_utf8_lossy(&failure.stderr).contains("memory guard"));
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn dry_run_never_launches_ocr_and_failed_runs_clean_up() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("ocr");
    let stub = dir.join("ocrmypdf");
    let input = fixture("ocr_scan_raster.pdf");
    let output = dir.join("out.pdf");
    let marker = dir.join("started");
    fs::write(&stub,b"#!/bin/sh\nfor arg do last=\"$arg\"; done\nprintf '%s' \"$last\" > \"$MARKER\"\nprintf partial > \"$last\"\nexit 17\n").unwrap();
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o700)).unwrap();
    let invoke = |args: &[&str]| {
        Command::new(autotoc_bin())
            .env("PATH", &dir)
            .env("MARKER", &marker)
            .env("TMPDIR", &dir)
            .arg("generate")
            .arg(&input)
            .arg("--output")
            .arg(&output)
            .args(["--ocr", "force", "--run-ocr", "--pages", "1", "--json"])
            .args(args)
            .output()
            .unwrap()
    };
    let dry = invoke(&["--dry-run"]);
    assert!(
        dry.status.success(),
        "{}",
        String::from_utf8_lossy(&dry.stderr)
    );
    let plan: Value = serde_json::from_slice(&dry.stdout).unwrap();
    assert_eq!(plan["ocr_plan"]["executed"], false);
    assert!(!marker.exists() && !output.exists());
    let result = invoke(&[]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("17"));
    let intermediate = PathBuf::from(fs::read_to_string(marker).unwrap());
    assert!(intermediate.starts_with(&dir));
    assert!(!intermediate.parent().unwrap().exists());
    assert!(!output.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn preserve_is_byte_identical_and_merge_is_idempotent() {
    let dir = temp_dir("preserve");
    let source = fixture("printed_toc.pdf");
    let original = fs::read(&source).unwrap();
    for mode in ["--preserve-existing", "--merge-existing"] {
        let output = dir.join(format!("{mode}.pdf"));
        let result = run_autotoc(
            &[
                "generate",
                source.to_str().unwrap(),
                "--output",
                output.to_str().unwrap(),
                mode,
                "--json",
            ],
            None,
        );
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(report["bookmarks_written"], 0);
        assert_eq!(report["outline_preserved"], true);
        assert_eq!(fs::read(&output).unwrap(), original);
        if mode == "--merge-existing" {
            let again = dir.join("again.pdf");
            let result = run_autotoc(
                &[
                    "generate",
                    output.to_str().unwrap(),
                    "--output",
                    again.to_str().unwrap(),
                    mode,
                    "--json",
                ],
                None,
            );
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            let repeated: Value = serde_json::from_slice(&result.stdout).unwrap();
            assert_eq!(repeated["bookmarks_written"], 0);
            assert_eq!(fs::read(&output).unwrap(), fs::read(again).unwrap());
        }
    }
    assert_eq!(fs::read(&source).unwrap(), original);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn failure_to_stage_sidecar_leaves_no_pdf_and_signatures_block_rewrites() {
    let dir = temp_dir("failure");
    let source = fixture("printed_toc.pdf");
    let output = dir.join("out.pdf");
    let sidecar = dir.join("missing").join("out.jsonl");
    let result = run_autotoc(
        &[
            "generate",
            source.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--sidecar",
            sidecar.to_str().unwrap(),
            "--replace-existing",
        ],
        None,
    );
    assert!(!result.status.success());
    assert!(!output.exists() && !sidecar.exists());
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);

    let mut pdf = PdfDocument::load(&source).unwrap();
    let signature = pdf.add_object(dictionary! {
        "Type"=>"Sig","ByteRange"=>vec![0.into(),20.into(),80.into(),100.into()],
        "Contents"=>lopdf::Object::string_literal("placeholder")
    });
    pdf.catalog_mut()
        .unwrap()
        .set("Perms", dictionary! {"DocMDP"=>signature});
    let signed = dir.join("signed.pdf");
    pdf.save(&signed).unwrap();
    let failure = run_autotoc(
        &[
            "generate",
            signed.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--replace-existing",
        ],
        None,
    );
    assert!(!failure.status.success());
    assert!(String::from_utf8_lossy(&failure.stderr).contains("signature"));
    assert!(!output.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn review_follows_identical_bytes_and_refuses_a_stale_path() {
    let dir = temp_dir("review");
    let source = dir.join("book.pdf");
    let moved = dir.join("moved book.pdf");
    let out = dir.join("tagged.pdf");
    fs::copy(fixture("two_column.pdf"), &source).unwrap();
    let infer = run_autotoc(
        &[
            "infer",
            source.to_str().unwrap(),
            "--pages",
            "all",
            "--format",
            "ir",
        ],
        None,
    );
    assert!(
        infer.status.success(),
        "{}",
        String::from_utf8_lossy(&infer.stderr)
    );
    let apply = |input: &Path, json: &[u8]| {
        run_autotoc(
            &[
                "generate-from-ir",
                "-",
                input.to_str().unwrap(),
                "--output",
                out.to_str().unwrap(),
                "--replace-existing",
            ],
            Some(json),
        )
    };
    fs::rename(&source, &moved).unwrap();
    fs::copy(fixture("printed_toc.pdf"), &source).unwrap();
    let changed = apply(&source, &infer.stdout);
    assert!(!changed.status.success());
    assert!(String::from_utf8_lossy(&changed.stderr).contains("has changed"));
    assert!(!out.exists());

    let mut legacy: Value = serde_json::from_slice(&infer.stdout).unwrap();
    let hash = legacy
        .as_object_mut()
        .unwrap()
        .remove("source_sha256")
        .unwrap();
    assert_eq!(hash.as_str().unwrap().len(), 64);
    let old = apply(&moved, &serde_json::to_vec(&legacy).unwrap());
    assert!(!old.status.success());
    assert!(String::from_utf8_lossy(&old.stderr).contains("does not match"));
    assert!(!out.exists());

    let result = apply(&moved, &infer.stdout);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        autotoc::outlines::read(&PdfDocument::load(&out).unwrap())
            .unwrap()
            .len(),
        8
    );
    fs::remove_dir_all(dir).unwrap();
}
