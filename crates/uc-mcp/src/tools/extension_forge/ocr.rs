//! Local OCR tier readings for the forge workspace.
//!
//! The forge uses the existing UC-2 OCR tier unchanged: `LocalOcrTier` from
//! `uc_captcha::ocr`, which ships with its 11-judge panel (`PANEL_VARIANTS` in
//! `ai_captcha.ocr_engine`) and the 8-judge confirming panel enabled by
//! default. Each reading records the answer, its score, the judges that backed
//! it (`votes`), the panel confidence share, the agreeing judge count
//! (`agreement`), the preprocessing variant, the elapsed time and the panel's
//! other candidates; a refusal records the shortlist so the discovering AI can
//! adjudicate it instead of reading the image blind.
//!
//! Every record is appended to `ocr/readings.jsonl` and carries the image's
//! SHA-256 and visual fingerprint, so a sample can be linked to the exact
//! reading produced for its screenshot.

use std::path::PathBuf;

use serde_json::{json, Value};

use uc_captcha::ocr::{LocalOcrTier, OcrReading};
use uc_env::solvers::sha256_hex;

use crate::error::{ToolResult, UcMcpError};

use super::visual::fingerprint_bytes;
use super::workspace::{now_rfc3339, ForgeWorkspace};

/// OCR record id prefix.
pub const READING_ID_PREFIX: &str = "ocr-";

/// Panel configuration of the tier, recorded on every reading.
pub fn tier_json(tier: &LocalOcrTier) -> Value {
    let config = tier.config();
    json!({
        "tier": "local_ocr",
        "enabled": config.enabled,
        "mode": config.mode,
        "min_confidence": config.min_confidence,
        "early_exit_score": config.early_exit_score,
        "panel": config.panel,
        "vote_share": config.vote_share,
        "verify": config.verify,
        "verify_share": config.verify_share,
        "persistent": config.persistent,
        "judges": "the shipped 11-judge panel plus the 8-judge confirming panel when panel and verify are enabled",
    })
}

fn reading_json(reading: &OcrReading) -> Value {
    json!({
        "text": reading.text,
        "score": reading.score,
        "variant": reading.variant,
        "mode": reading.mode,
        "elapsed_ms": reading.elapsed_ms,
        "agreement": reading.agreement,
        "votes": reading.votes,
        "share": reading.share,
        "candidates": reading.candidates,
    })
}

fn next_reading_number(workspace: &ForgeWorkspace) -> u64 {
    workspace
        .read_jsonl(&workspace.readings_path())
        .map(|records| {
            records
                .iter()
                .filter_map(|record| record.get("id").and_then(Value::as_str))
                .filter_map(|id| id.strip_prefix(READING_ID_PREFIX))
                .filter_map(|digits| digits.parse::<u64>().ok())
                .max()
                .unwrap_or(0)
        })
        .unwrap_or(0)
        + 1
}

/// Resolve the images to read: explicit paths, or every captured screenshot.
pub fn resolve_images(workspace: &ForgeWorkspace, images: &[String]) -> ToolResult<Vec<PathBuf>> {
    let mut paths = Vec::new();
    if images.is_empty() {
        let directory = workspace.screenshots_dir();
        if directory.is_dir() {
            let mut found: Vec<PathBuf> = std::fs::read_dir(&directory)
                .map_err(|error| UcMcpError::io_at(&directory, error))?
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.extension()
                        .map(|extension| extension.eq_ignore_ascii_case("png"))
                        .unwrap_or(false)
                })
                .collect();
            found.sort();
            paths = found;
        }
        if paths.is_empty() {
            return Err(UcMcpError::InvalidArgument(format!(
                "no images to read: pass images, or capture evidence first so {} holds a screenshot",
                workspace.screenshots_dir().display()
            )));
        }
        return Ok(paths);
    }
    for raw in images {
        let path = workspace.resolve_path(raw);
        if !path.is_file() {
            return Err(UcMcpError::InvalidArgument(format!(
                "image '{raw}' does not exist at {}",
                path.display()
            )));
        }
        paths.push(path);
    }
    Ok(paths)
}

/// Run the local OCR tier on `images` and record every reading.
pub fn run_ocr(
    workspace: &ForgeWorkspace,
    images: &[String],
    previous: &[String],
) -> ToolResult<Value> {
    let tier = LocalOcrTier::from_env();
    run_ocr_with_tier(workspace, &tier, images, previous)
}

/// Run an explicit tier (used by tests with a deterministic backend and by
/// [`run_ocr`] with the environment-configured tier).
pub fn run_ocr_with_tier(
    workspace: &ForgeWorkspace,
    tier: &LocalOcrTier,
    images: &[String],
    previous: &[String],
) -> ToolResult<Value> {
    let paths = resolve_images(workspace, images)?;
    workspace.create_dirs()?;
    let backend_warm = if tier.enabled() {
        tier.prewarm()
    } else {
        false
    };
    let at = now_rfc3339();
    let mut records = Vec::new();
    let mut accepted_count = 0u64;

    for (number, path) in (next_reading_number(workspace)..).zip(paths.iter()) {
        let bytes = std::fs::read(path).map_err(|error| UcMcpError::io_at(path, error))?;
        let visual = match fingerprint_bytes(&bytes) {
            Ok(fingerprint) => Some(fingerprint.to_json()),
            Err(_) => None,
        };
        let (reading, candidates) = if tier.enabled() {
            tier.inspect(&bytes, previous)
        } else {
            (None, Vec::new())
        };
        if reading.is_some() {
            accepted_count += 1;
        }
        let record = json!({
            "id": format!("{READING_ID_PREFIX}{number:04}"),
            "at": at,
            "image": workspace.relative(path),
            "image_path": path.display().to_string(),
            "image_sha256": sha256_hex(&bytes),
            "image_bytes": bytes.len(),
            "visual": visual,
            "tier": tier_json(tier),
            "accepted": reading.is_some(),
            "reading": reading.as_ref().map(reading_json),
            "candidates": candidates,
        });
        workspace.append_jsonl(&workspace.readings_path(), &record)?;
        records.push(record);
    }

    let mut session = workspace.load_session()?;
    session.ocr_runs += records.len() as u64;
    session.updated_at = at.clone();
    workspace.save_session(&session)?;

    let refused = records.len() as u64 - accepted_count;
    Ok(json!({
        "images": records.len(),
        "accepted": accepted_count,
        "refused": refused,
        "backend_warm": backend_warm,
        "tier": tier_json(tier),
        "readings": records,
        "note": if records.is_empty() {
            "no images were read"
        } else if accepted_count == 0 && tier.enabled() && !backend_warm {
            "the OCR tier is enabled but its backend could not start (rapidocr and onnxruntime are optional); install requirements-ocr.txt or set UC_OCR_COMMAND to a backend that speaks the stdin/stdout JSON contract"
        } else if accepted_count == 0 {
            "the OCR tier declined every image; the panel shortlist is recorded under candidates"
        } else {
            "the local OCR tier read the images with its shipped judge panel; readings are recorded under ocr/readings.jsonl"
        },
    }))
}

/// Find one recorded OCR reading by id.
pub fn reading_by_id(workspace: &ForgeWorkspace, id: &str) -> ToolResult<Option<Value>> {
    let records = workspace.read_jsonl(&workspace.readings_path())?;
    Ok(records
        .into_iter()
        .find(|record| record.get("id").and_then(Value::as_str) == Some(id)))
}

/// Find the latest recorded OCR reading for an image (by SHA-256, then by
/// workspace-relative path).
pub fn latest_reading_for_image(
    workspace: &ForgeWorkspace,
    image_sha256: Option<&str>,
    image_relative: Option<&str>,
) -> ToolResult<Option<Value>> {
    let records = workspace.read_jsonl(&workspace.readings_path())?;
    let mut best: Option<Value> = None;
    for record in records {
        let sha_match = image_sha256
            .map(|sha| record.get("image_sha256").and_then(Value::as_str) == Some(sha))
            .unwrap_or(false);
        let path_match = image_relative
            .map(|path| record.get("image").and_then(Value::as_str) == Some(path))
            .unwrap_or(false);
        if sha_match || path_match {
            best = Some(record);
        }
    }
    Ok(best)
}

/// The compact OCR summary embedded on a sample.
pub fn summarize_reading(record: &Value) -> Value {
    let reading = record.get("reading");
    json!({
        "reading_id": record.get("id").cloned().unwrap_or(Value::Null),
        "accepted": record.get("accepted").cloned().unwrap_or(Value::Bool(false)),
        "text": reading.and_then(|value| value.get("text")).cloned().unwrap_or(Value::Null),
        "score": reading.and_then(|value| value.get("score")).cloned().unwrap_or(Value::Null),
        "votes": reading.and_then(|value| value.get("votes")).cloned().unwrap_or(Value::Null),
        "share": reading.and_then(|value| value.get("share")).cloned().unwrap_or(Value::Null),
        "agreement": reading.and_then(|value| value.get("agreement")).cloned().unwrap_or(Value::Null),
        "variant": reading.and_then(|value| value.get("variant")).cloned().unwrap_or(Value::Null),
        "elapsed_ms": reading.and_then(|value| value.get("elapsed_ms")).cloned().unwrap_or(Value::Null),
        "candidates": record.get("candidates").cloned().unwrap_or_else(|| json!([])),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use uc_captcha::ocr::{OcrAnswer, OcrBackend, OcrConfig};

    /// A deterministic backend that answers like the Python judge panel does
    /// when all eleven judges agree: the real `LocalOcrTier` gate, candidate
    /// filtering and reading construction run unchanged.
    struct PanelBackend {
        answer: OcrAnswer,
        calls: Arc<AtomicUsize>,
    }

    impl OcrBackend for PanelBackend {
        fn read(&self, _image: &[u8]) -> Option<OcrAnswer> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Some(self.answer.clone())
        }
        fn prewarm(&self) -> bool {
            true
        }
    }

    fn panel_tier(answer: OcrAnswer) -> (LocalOcrTier, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let config = OcrConfig {
            panel: true,
            verify: true,
            vote_share: 0.85,
            min_confidence: 0.62,
            ..OcrConfig::default()
        };
        let tier = LocalOcrTier::with_backend(
            config,
            Box::new(PanelBackend {
                answer,
                calls: calls.clone(),
            }),
        );
        (tier, calls)
    }

    fn workspace_with_session(dir: &std::path::Path) -> ForgeWorkspace {
        let workspace = ForgeWorkspace::open(dir.join("ws"));
        workspace.create_dirs().unwrap();
        let at = now_rfc3339();
        let session = crate::tools::extension_forge::workspace::ForgeSession {
            schema_version: 1,
            slug: "acme-widget".into(),
            family: "image_grid".into(),
            family_source: "image_grid".into(),
            canonical_kind: Some("image_grid".into()),
            family_known: true,
            name: "Acme Widget".into(),
            version: "1.0.0".into(),
            description: "test".into(),
            host_patterns: vec![],
            capabilities: vec!["image_grid".into()],
            secret_fields: vec![],
            priority: None,
            status: "triggered".into(),
            skill_sha256: "0".repeat(64),
            created_at: at.clone(),
            updated_at: at,
            evidence: None,
            ocr_runs: 0,
            samples: 0,
            trials: 0,
            policies: 0,
            promoted_policy: None,
            validation: None,
            package: None,
            registration: None,
            events: Vec::new(),
        };
        workspace.save_session(&session).unwrap();
        workspace
    }

    fn png_fixture() -> Vec<u8> {
        super::super::visual::tests::encode_png(24, 24, &vec![128u8; 24 * 24 * 4])
    }

    #[test]
    fn an_accepted_reading_records_the_panel_votes_share_and_candidates() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = workspace_with_session(dir.path());
        let image = workspace.screenshots_dir().join("challenge.png");
        std::fs::write(&image, png_fixture()).unwrap();

        let mut answer = OcrAnswer::new("K7XQ2", 0.99);
        answer.votes = 11;
        answer.share = 0.985;
        answer.agreement = 11;
        answer.candidates = vec!["K7X02".into(), "K7XO2".into()];
        let (tier, calls) = panel_tier(answer);

        let result = run_ocr_with_tier(
            &workspace,
            &tier,
            &["evidence/screenshots/challenge.png".into()],
            &[],
        )
        .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(result["images"], 1);
        assert_eq!(result["accepted"], 1);
        assert_eq!(result["backend_warm"], true);
        assert_eq!(result["tier"]["panel"], true);
        assert_eq!(result["tier"]["verify"], true);
        let reading = &result["readings"][0];
        assert_eq!(reading["id"], "ocr-0001");
        assert_eq!(reading["accepted"], true);
        assert_eq!(reading["image"], "evidence/screenshots/challenge.png");
        assert_eq!(reading["image_sha256"].as_str().unwrap().len(), 64);
        assert_eq!(reading["visual"]["width"], 24);
        assert_eq!(reading["reading"]["text"], "K7XQ2");
        assert_eq!(reading["reading"]["votes"], 11);
        assert_eq!(reading["reading"]["share"], 0.985);
        assert_eq!(reading["reading"]["agreement"], 11);
        assert_eq!(reading["reading"]["candidates"], json!(["K7X02", "K7XO2"]));

        let session = workspace.load_session().unwrap();
        assert_eq!(session.ocr_runs, 1);
        let stored = workspace.read_jsonl(&workspace.readings_path()).unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0]["reading"]["text"], "K7XQ2");
    }

    #[test]
    fn a_refusal_records_the_shortlist_and_a_low_score_is_declined() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = workspace_with_session(dir.path());
        let image = workspace.screenshots_dir().join("challenge.png");
        std::fs::write(&image, png_fixture()).unwrap();

        let mut answer = OcrAnswer::new("K7XQ2", 0.40);
        answer.candidates = vec!["K7X02".into()];
        let (tier, _) = panel_tier(answer);
        let result = run_ocr_with_tier(&workspace, &tier, &[], &[]).unwrap();
        assert_eq!(result["images"], 1);
        assert_eq!(result["accepted"], 0);
        assert_eq!(result["refused"], 1);
        assert_eq!(result["readings"][0]["accepted"], false);
        assert_eq!(result["readings"][0]["reading"], Value::Null);
        assert_eq!(result["readings"][0]["candidates"], json!(["K7X02"]));
    }

    #[test]
    fn previous_answers_are_not_read_again_and_ids_increment() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = workspace_with_session(dir.path());
        let image = workspace.screenshots_dir().join("challenge.png");
        std::fs::write(&image, png_fixture()).unwrap();

        let mut answer = OcrAnswer::new("K7XQ2", 0.99);
        answer.votes = 9;
        let (tier, _) = panel_tier(answer.clone());
        let first = run_ocr_with_tier(&workspace, &tier, &[], &[]).unwrap();
        assert_eq!(first["accepted"], 1);
        let second = run_ocr_with_tier(&workspace, &tier, &[], &["K7XQ2".into()]).unwrap();
        assert_eq!(second["accepted"], 0);
        assert_eq!(second["readings"][0]["id"], "ocr-0002");
        assert_eq!(second["readings"][0]["accepted"], false);

        let latest =
            latest_reading_for_image(&workspace, None, Some("evidence/screenshots/challenge.png"))
                .unwrap()
                .unwrap();
        assert_eq!(latest["id"], "ocr-0002");
        let by_id = reading_by_id(&workspace, "ocr-0001").unwrap().unwrap();
        assert_eq!(by_id["reading"]["text"], "K7XQ2");
        let summary = summarize_reading(&by_id);
        assert_eq!(summary["votes"], 9);
        assert_eq!(summary["text"], "K7XQ2");
    }

    #[test]
    fn a_disabled_tier_and_missing_images_are_explained() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = workspace_with_session(dir.path());
        let error = run_ocr(&workspace, &[], &[]).unwrap_err();
        assert!(error.to_string().contains("no images to read"), "{error}");
        let error = run_ocr(&workspace, &["missing.png".into()], &[]).unwrap_err();
        assert!(error.to_string().contains("does not exist"), "{error}");

        let image = workspace.screenshots_dir().join("challenge.png");
        std::fs::write(&image, png_fixture()).unwrap();
        let config = OcrConfig {
            enabled: false,
            ..OcrConfig::default()
        };
        let tier = LocalOcrTier::with_backend(
            config,
            Box::new(PanelBackend {
                answer: OcrAnswer::new("X", 1.0),
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        let result = run_ocr_with_tier(&workspace, &tier, &[], &[]).unwrap();
        assert_eq!(result["accepted"], 0);
        assert_eq!(result["tier"]["enabled"], false);
        assert_eq!(result["backend_warm"], false);
    }
}
