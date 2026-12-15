use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};
use tokio::sync::{watch, Mutex, Semaphore};

use crate::google::{ApiError, ErrorKind, GeneratedImage};
use crate::session::{self, AttemptRecord, JobView, Manifest};

// TASK-DEV-004 GA 이미지 모델 목록 (TASK-DEV-006에서 batchGenerateContent 지원 확인)
pub const IMAGE_MODELS: [&str; 5] = [
    "gemini-nano-banana-3",
    "gemini-nano-banana-2.1",
    "gemini-3-pro-image",
    "gemini-3.1-flash-image",
    "gemini-3.1-flash-lite-image",
];
pub const PRICE_BASIS: &str = "2026-12-14";
const MAX_RETRIES: u32 = 3;
const MOCK_DELAY_MS: u64 = 1500;

static RUN_SEQ: AtomicU32 = AtomicU32::new(0);

#[derive(Default)]
pub struct ExecutionRuns {
    pub(crate) map: Arc<Mutex<HashMap<String, watch::Sender<bool>>>>,
    pub(crate) active_sessions: Arc<Mutex<HashSet<String>>>,
}

pub fn batch_supported(model: &str) -> bool {
    IMAGE_MODELS.contains(&model)
}

// 가격표 (TASK-PM-003 확정, 기준일 PRICE_BASIS, USD/장). 확인되지 않은 조합은 None으로 반환함.
pub fn price_per_image(model: &str, resolution: &str, mode: &str) -> Option<f64> {
    let parallel = match model {
        "gemini-3.1-flash-image" => match resolution {
            "1K" => Some(0.0336),
            "2K" => Some(0.0504),
            "4K" => Some(0.113),
            _ => None,
        },
        "gemini-3-pro-image" => match resolution {
            "1K" | "2K" => Some(0.134),
            "4K" => Some(0.24),
            _ => None,
        },
        "gemini-3.1-flash-lite-image" | "gemini-nano-banana-2.1" | "gemini-nano-banana-3" => {
            match resolution {
                "1K" => Some(0.0336),
                _ => None,
            }
        }
        _ => None,
    };
    if mode == "batch" {
        return match model {
            "gemini-3.1-flash-image" | "gemini-3.1-flash-lite-image" | "gemini-nano-banana-2.1"
            | "gemini-nano-banana-3" => match resolution {
                "1K" => Some(0.0168),
                _ => None,
            },
            _ => None,
        };
    }
    parallel
}

fn resolution_of(view: &JobView) -> String {
    session::preset_parts(&view.preset).map(|(_, res)| res).unwrap_or_else(|| "1K".to_string())
}

#[derive(Serialize)]
pub struct EstimateView {
    pub model: String,
    pub mode: String,
    pub runnable_count: u32,
    pub skipped_count: u32,
    pub per_job_usd: Option<f64>,
    pub total_usd: Option<f64>,
    pub unknown_price: bool,
    pub used_usd: f64,
    pub cap_usd: Option<f64>,
    pub over_cap: bool,
    pub batch_supported: bool,
    pub price_basis: String,
}

#[derive(Clone)]
struct SelectedJob {
    id: String,
    prompt: String,
    preset: String,
    output: String,
    position: usize,
    resume: Option<ResumeInfo>,
}

#[derive(Clone)]
struct ResumeInfo {
    attempt_n: u32,
    batch_name: String,
    index: usize,
}

fn load_context(path: &str) -> Result<(PathBuf, Manifest, HashMap<String, JobView>), String> {
    let root = PathBuf::from(path);
    if !root.is_dir() {
        return Err(format!("세션 폴더가 없습니다: {path}"));
    }
    let (manifest, errors) = session::read_manifest(&root);
    let manifest = manifest.ok_or_else(|| errors.join("; "))?;
    // read_manifest 중복 호출과 실행에 쓰지 않는 artifact stat을 생략함
    let jobs = session::load_validated_job_files(&root);
    let mut valid: HashMap<String, JobView> = HashMap::new();
    for job in jobs {
        if job.errors.is_empty() {
            if let Some(id) = &job.id {
                valid.insert(id.clone(), job);
            }
        }
    }
    Ok((root, manifest, valid))
}

fn select_runnable(
    root: &Path,
    manifest: &Manifest,
    valid: &HashMap<String, JobView>,
    requested: &[String],
) -> (Vec<SelectedJob>, Vec<String>) {
    let requested_set: HashSet<String> = requested.iter().cloned().collect();
    let mut runnable: Vec<SelectedJob> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    for manifest_job in &manifest.jobs {
        if !requested_set.is_empty() && !requested_set.contains(&manifest_job.id) {
            continue;
        }
        let view = match valid.get(&manifest_job.id) {
            Some(view) => view,
            None => continue,
        };
        let latest = manifest_job.attempts.last();
        enum Action {
            Skip,
            Resume(u32, String, usize),
            Fresh,
        }
        let action = match latest {
            Some(attempt) if attempt.status == "succeeded" => {
                let exists = attempt
                    .artifact_path
                    .as_ref()
                    .map(|artifact| root.join(artifact).exists())
                    .unwrap_or(false);
                if exists { Action::Skip } else { Action::Fresh }
            }
            Some(attempt)
                if matches!(attempt.status.as_str(), "queued" | "running" | "retrying" | "interrupted")
                    && attempt.batch_name.is_some() =>
            {
                Action::Resume(
                    attempt.n,
                    attempt.batch_name.clone().unwrap_or_default(),
                    attempt.batch_request_index.unwrap_or(0),
                )
            }
            _ => Action::Fresh,
        };
        match action {
            Action::Skip => skipped.push(manifest_job.id.clone()),
            Action::Resume(attempt_n, batch_name, index) => runnable.push(SelectedJob {
                id: manifest_job.id.clone(),
                prompt: view.prompt.clone(),
                preset: view.preset.clone(),
                output: view.output.clone(),
                position: runnable.len(),
                resume: Some(ResumeInfo { attempt_n, batch_name, index }),
            }),
            Action::Fresh => runnable.push(SelectedJob {
                id: manifest_job.id.clone(),
                prompt: view.prompt.clone(),
                preset: view.preset.clone(),
                output: view.output.clone(),
                position: runnable.len(),
                resume: None,
            }),
        }
    }
    (runnable, skipped)
}

#[tauri::command]
pub fn estimate_execution(
    path: String,
    job_ids: Vec<String>,
    model: String,
    mode: String,
) -> Result<EstimateView, String> {
    let (root, manifest, valid) = load_context(&path)?;
    let (runnable, skipped) = select_runnable(&root, &manifest, &valid, &job_ids);
    let mut total = 0.0f64;
    let mut unknown = false;
    let mut first_price: Option<f64> = None;
    let mut same_price = true;
    for job in &runnable {
        if job.resume.is_some() {
            continue;
        }
        let view = match valid.get(&job.id) {
            Some(view) => view,
            None => continue,
        };
        match price_per_image(&model, &resolution_of(view), &mode) {
            Some(price) => {
                total += price;
                match first_price {
                    None => first_price = Some(price),
                    Some(existing) => {
                        if (existing - price).abs() > 1e-12 {
                            same_price = false;
                        }
                    }
                }
            }
            None => unknown = true,
        }
    }
    let used = manifest.total_estimated_cost_usd;
    let cap = manifest.session.cost_cap_usd;
    let total_usd = if unknown { None } else { Some(total) };
    let over_cap = matches!((cap, total_usd), (Some(cap_value), Some(total_value)) if used + total_value > cap_value + 1e-9);
    Ok(EstimateView {
        model: model.clone(),
        mode: mode.clone(),
        runnable_count: runnable.len() as u32,
        skipped_count: skipped.len() as u32,
        per_job_usd: if same_price { first_price } else { None },
        total_usd,
        unknown_price: unknown,
        used_usd: used,
        cap_usd: cap,
        over_cap,
        batch_supported: batch_supported(&model),
        price_basis: PRICE_BASIS.to_string(),
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Real,
    Mock,
}

#[derive(Clone)]
struct Sink {
    app: AppHandle,
    run_id: String,
}

#[derive(Serialize, Clone)]
struct ProgressPayload {
    run_id: String,
    job_id: Option<String>,
    attempt_n: Option<u32>,
    status: String,
    retry_count: u32,
    message: String,
    used_usd: f64,
    max_concurrent: u32,
}

#[derive(Serialize, Clone)]
struct FinishedPayload {
    run_id: String,
    status: String,
    succeeded: u32,
    failed: u32,
    cancelled: u32,
    skipped: u32,
    blocked: u32,
    used_usd: f64,
    max_concurrent: u32,
    message: String,
}

#[derive(Default)]
struct GenStats {
    current: AtomicU32,
    max: AtomicU32,
}

impl GenStats {
    fn enter(&self) {
        let now = self.current.fetch_add(1, Ordering::SeqCst) + 1;
        self.max.fetch_max(now, Ordering::SeqCst);
    }
    fn exit(&self) {
        self.current.fetch_sub(1, Ordering::SeqCst);
    }
    fn max(&self) -> u32 {
        self.max.load(Ordering::SeqCst)
    }
}

fn is_cancelled(rx: &watch::Receiver<bool>) -> bool {
    *rx.borrow()
}

async fn sleep_or_cancel(duration: std::time::Duration, rx: &mut watch::Receiver<bool>) {
    tokio::select! {
        _ = tokio::time::sleep(duration) => {}
        _ = rx.changed() => {}
    }
}

fn get_used_usd(used_usd: &Arc<std::sync::Mutex<f64>>) -> f64 {
    *used_usd.lock().unwrap_or_else(|e| e.into_inner())
}

fn set_used_usd(used_usd: &Arc<std::sync::Mutex<f64>>, value: f64) {
    *used_usd.lock().unwrap_or_else(|e| e.into_inner()) = value;
}

fn emit_progress(
    sink: &Sink,
    used_usd: &Arc<std::sync::Mutex<f64>>,
    stats: &GenStats,
    job_id: Option<String>,
    attempt_n: Option<u32>,
    status: &str,
    retry_count: u32,
    message: &str,
) {
    let payload = ProgressPayload {
        run_id: sink.run_id.clone(),
        job_id,
        attempt_n,
        status: status.to_string(),
        retry_count,
        message: message.to_string(),
        used_usd: get_used_usd(used_usd),
        max_concurrent: stats.max(),
    };
    let _ = sink.app.emit("execution-progress", payload);
}

fn update_attempt(
    root: &Path,
    job_id: &str,
    attempt_n: u32,
    apply: impl FnOnce(&mut AttemptRecord),
) -> Result<(), String> {
    session::update_manifest(root, |manifest| {
        if let Some(manifest_job) = manifest.jobs.iter_mut().find(|entry| entry.id == job_id) {
            if let Some(attempt) = manifest_job.attempts.iter_mut().find(|entry| entry.n == attempt_n) {
                apply(attempt);
                return Ok(((), true));
            }
        }
        Ok(((), false))
    })
}

fn create_attempt(
    root: &Path,
    used_usd: &Arc<std::sync::Mutex<f64>>,
    job: &SelectedJob,
    model: &str,
    estimated: Option<f64>,
    cap: Option<f64>,
) -> Result<Option<u32>, String> {
    let created = session::update_manifest(root, |manifest| {
        // 상한 검사와 충전을 같은 단일 writer 락에서 수행해 동시 통과와 타 조작 유실을 함께 막음
        if cap_exceeded(manifest.total_estimated_cost_usd, estimated, cap) {
            return Ok((None, false));
        }
        let manifest_job = manifest
            .jobs
            .iter_mut()
            .find(|entry| entry.id == job.id)
            .ok_or_else(|| format!("manifest에 Job이 없습니다: {}", job.id))?;
        let n = manifest_job.attempts.iter().map(|attempt| attempt.n).max().unwrap_or(0) + 1;
        manifest_job.attempts.push(AttemptRecord {
            n,
            status: "running".to_string(),
            model: Some(model.to_string()),
            preset: Some(job.preset.clone()),
            started_at: Some(session::now_iso()),
            finished_at: None,
            error_kind: None,
            error_message: None,
            artifact_path: None,
            selected: false,
            in_trash: false,
            estimated_cost_usd: estimated,
            retry_count: 0,
            batch_name: None,
            batch_request_index: None,
        });
        if let Some(value) = estimated {
            manifest.total_estimated_cost_usd += value;
        }
        Ok((Some((n, manifest.total_estimated_cost_usd)), true))
    })?;
    if let Some((n, next_used)) = created {
        set_used_usd(used_usd, next_used);
        Ok(Some(n))
    } else {
        Ok(None)
    }
}

fn cap_exceeded(used: f64, estimated: Option<f64>, cap: Option<f64>) -> bool {
    match (estimated, cap) {
        (Some(est), Some(cap_value)) => used + est > cap_value + 1e-9,
        _ => false,
    }
}

const MOCK_PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=";

fn mock_image() -> GeneratedImage {
    let bytes = STANDARD.decode(MOCK_PNG_B64).unwrap_or_default();
    GeneratedImage { bytes, mime_type: "image/png".to_string(), ext: "png".to_string() }
}

fn mock_outcome(scenario: &str, position: usize, try_idx: u32) -> Result<GeneratedImage, ApiError> {
    match scenario {
        "all_success" => Ok(mock_image()),
        "all_transient" => Err(ApiError::transient("rate_limit", "Mock 일시적 실패(429)".to_string())),
        _ => {
            // mixed: 첫 Job은 일시적 실패 뒤 성공, 둘째 Job은 정책 거부, 나머지는 성공
            if position == 0 && try_idx == 0 {
                Err(ApiError::transient("rate_limit", "Mock 일시적 실패(429)".to_string()))
            } else if position == 1 {
                Err(ApiError::permanent("policy", "Mock 정책 거부".to_string()))
            } else {
                Ok(mock_image())
            }
        }
    }
}

async fn mock_generate(
    scenario: &str,
    position: usize,
    try_idx: u32,
    rx: &mut watch::Receiver<bool>,
) -> Result<GeneratedImage, ApiError> {
    sleep_or_cancel(std::time::Duration::from_millis(MOCK_DELAY_MS), rx).await;
    if is_cancelled(rx) {
        return Err(ApiError::cancelled());
    }
    mock_outcome(scenario, position, try_idx)
}

async fn generate_for(
    source: Source,
    scenario: &str,
    model: &str,
    job: &SelectedJob,
    position: usize,
    try_idx: u32,
    stats: &GenStats,
    rx: &mut watch::Receiver<bool>,
) -> Result<GeneratedImage, ApiError> {
    stats.enter();
    let result = match source {
        Source::Real => {
            let (ratio, size) = session::preset_parts(&job.preset).unwrap_or_else(|| ("1:1".to_string(), "1K".to_string()));
            crate::google::generate_image_bytes(&job.prompt, model, &ratio, &size).await
        }
        Source::Mock => mock_generate(scenario, position, try_idx, rx).await,
    };
    stats.exit();
    result
}

#[derive(Clone, Copy, PartialEq)]
enum JobOutcome {
    Success,
    Failed,
    Cancelled,
    Blocked,
}

struct ParallelCtx {
    root: PathBuf,
    used_usd: Arc<std::sync::Mutex<f64>>,
    model: String,
    source: Source,
    scenario: String,
    cap: Option<f64>,
    stats: Arc<GenStats>,
    cap_hit: Arc<AtomicBool>,
    sink: Sink,
}

async fn execute_one_parallel(
    ctx: Arc<ParallelCtx>,
    job: SelectedJob,
    semaphore: Arc<Semaphore>,
    rx: watch::Receiver<bool>,
) -> JobOutcome {
    let mut rx = rx;
    let permit = tokio::select! {
        biased;
        _ = rx.changed() => {
            emit_progress(&ctx.sink, &ctx.used_usd, &ctx.stats, Some(job.id.clone()), None, "cancelled", 0, "취소됨(시작 전)");
            return JobOutcome::Cancelled;
        }
        acquired = semaphore.acquire_owned() => acquired,
    };
    let _permit = match permit {
        Ok(permit) => permit,
        Err(_) => return JobOutcome::Failed,
    };
    if is_cancelled(&rx) {
        emit_progress(&ctx.sink, &ctx.used_usd, &ctx.stats, Some(job.id.clone()), None, "cancelled", 0, "취소됨(시작 전)");
        return JobOutcome::Cancelled;
    }
    let (_, resolution) = session::preset_parts(&job.preset).unwrap_or_else(|| ("1:1".to_string(), "1K".to_string()));
    let estimated = price_per_image(&ctx.model, &resolution, "parallel");
    let attempt_n = match create_attempt(&ctx.root, &ctx.used_usd, &job, &ctx.model, estimated, ctx.cap) {
        Ok(Some(n)) => n,
        Ok(None) => {
            ctx.cap_hit.store(true, Ordering::SeqCst);
            emit_progress(&ctx.sink, &ctx.used_usd, &ctx.stats, Some(job.id.clone()), None, "blocked", 0, "비용 상한 도달로 대기");
            return JobOutcome::Blocked;
        }
        Err(error) => {
            emit_progress(&ctx.sink, &ctx.used_usd, &ctx.stats, Some(job.id.clone()), None, "failed", 0, &error);
            return JobOutcome::Failed;
        }
    };
    emit_progress(&ctx.sink, &ctx.used_usd, &ctx.stats, Some(job.id.clone()), Some(attempt_n), "running", 0, "실행 시작");
    let mut try_idx: u32 = 0;
    loop {
        if is_cancelled(&rx) {
            let _ = update_attempt(&ctx.root, &job.id, attempt_n, |attempt| {
                attempt.status = "cancelled".to_string();
                attempt.error_kind = Some("cancelled".to_string());
                attempt.finished_at = Some(session::now_iso());
            });
            emit_progress(&ctx.sink, &ctx.used_usd, &ctx.stats, Some(job.id.clone()), Some(attempt_n), "cancelled", try_idx, "취소됨");
            return JobOutcome::Cancelled;
        }
        match generate_for(ctx.source, &ctx.scenario, &ctx.model, &job, job.position, try_idx, &ctx.stats, &mut rx).await {
            Ok(image) => {
                if is_cancelled(&rx) {
                    let _ = update_attempt(&ctx.root, &job.id, attempt_n, |attempt| {
                        attempt.status = "cancelled".to_string();
                        attempt.error_kind = Some("cancelled".to_string());
                        attempt.finished_at = Some(session::now_iso());
                    });
                    emit_progress(&ctx.sink, &ctx.used_usd, &ctx.stats, Some(job.id.clone()), Some(attempt_n), "cancelled", try_idx, "응답 수신 후 취소되어 폐기함");
                    return JobOutcome::Cancelled;
                }
                match session::save_artifact(&ctx.root, &job.output, attempt_n, &image.bytes, &image.ext) {
                    Ok(relative) => {
                        let _ = update_attempt(&ctx.root, &job.id, attempt_n, |attempt| {
                            attempt.status = "succeeded".to_string();
                            attempt.artifact_path = Some(relative.clone());
                            attempt.retry_count = try_idx;
                            attempt.error_kind = None;
                            attempt.error_message = None;
                            attempt.finished_at = Some(session::now_iso());
                        });
                        emit_progress(&ctx.sink, &ctx.used_usd, &ctx.stats, Some(job.id.clone()), Some(attempt_n), "succeeded", try_idx, "완료");
                        return JobOutcome::Success;
                    }
                    Err(error) => {
                        let _ = update_attempt(&ctx.root, &job.id, attempt_n, |attempt| {
                            attempt.status = "failed".to_string();
                            attempt.error_kind = Some("invalid".to_string());
                            attempt.error_message = Some(error.clone());
                            attempt.retry_count = try_idx;
                            attempt.finished_at = Some(session::now_iso());
                        });
                        emit_progress(&ctx.sink, &ctx.used_usd, &ctx.stats, Some(job.id.clone()), Some(attempt_n), "failed", try_idx, &error);
                        return JobOutcome::Failed;
                    }
                }
            }
            Err(error) => {
                if is_cancelled(&rx) {
                    let _ = update_attempt(&ctx.root, &job.id, attempt_n, |attempt| {
                        attempt.status = "cancelled".to_string();
                        attempt.error_kind = Some("cancelled".to_string());
                        attempt.finished_at = Some(session::now_iso());
                    });
                    emit_progress(&ctx.sink, &ctx.used_usd, &ctx.stats, Some(job.id.clone()), Some(attempt_n), "cancelled", try_idx, "취소됨");
                    return JobOutcome::Cancelled;
                }
                let transient = error.kind == ErrorKind::Transient;
                if transient && try_idx < MAX_RETRIES {
                    let retry_count = try_idx + 1;
                    let message = error.message.clone();
                    let label = error.label.clone();
                    let _ = update_attempt(&ctx.root, &job.id, attempt_n, |attempt| {
                        attempt.status = "retrying".to_string();
                        attempt.error_kind = Some(label);
                        attempt.error_message = Some(message.clone());
                        attempt.retry_count = retry_count;
                    });
                    emit_progress(&ctx.sink, &ctx.used_usd, &ctx.stats, Some(job.id.clone()), Some(attempt_n), "retrying", retry_count, &message);
                    let backoff = std::time::Duration::from_secs(1u64 << try_idx);
                    sleep_or_cancel(backoff, &mut rx).await;
                    try_idx += 1;
                    continue;
                }
                let message = error.message.clone();
                let label = error.label.clone();
                let _ = update_attempt(&ctx.root, &job.id, attempt_n, |attempt| {
                    attempt.status = "failed".to_string();
                    attempt.error_kind = Some(label);
                    attempt.error_message = Some(message.clone());
                    attempt.retry_count = try_idx;
                    attempt.finished_at = Some(session::now_iso());
                });
                emit_progress(&ctx.sink, &ctx.used_usd, &ctx.stats, Some(job.id.clone()), Some(attempt_n), "failed", try_idx, &message);
                return JobOutcome::Failed;
            }
        }
    }
}

struct BatchRef {
    job: SelectedJob,
    attempt_n: u32,
    index: usize,
}

struct BatchOutcome {
    job_id: String,
    attempt_n: u32,
    status: String,
    error_kind: Option<String>,
    error_message: Option<String>,
    artifact_path: Option<String>,
    progress_message: Option<String>,
}

struct BatchCtx {
    root: PathBuf,
    used_usd: Arc<std::sync::Mutex<f64>>,
    model: String,
    source: Source,
    scenario: String,
    stats: Arc<GenStats>,
    sink: Sink,
}

// Batch 제출 전 신규 attempt 생성과 비용 누적을 단일 manifest 쓰기로 일괄 처리함
fn create_batch_attempts(
    root: &Path,
    fresh_jobs: &[SelectedJob],
    model: &str,
) -> Result<(Vec<BatchRef>, u32, Option<f64>), String> {
    if fresh_jobs.is_empty() {
        return Ok((Vec::new(), 0, None));
    }
    session::update_manifest(root, |manifest| {
        let mut refs: Vec<BatchRef> = Vec::with_capacity(fresh_jobs.len());
        let mut failed_count = 0u32;
        let now = session::now_iso();
        for job in fresh_jobs {
            let (_, resolution) =
                session::preset_parts(&job.preset).unwrap_or_else(|| ("1:1".to_string(), "1K".to_string()));
            let estimated = price_per_image(model, &resolution, "batch");
            let Some(manifest_job) = manifest.jobs.iter_mut().find(|entry| entry.id == job.id) else {
                failed_count += 1;
                continue;
            };
            let n = manifest_job.attempts.iter().map(|attempt| attempt.n).max().unwrap_or(0) + 1;
            manifest_job.attempts.push(AttemptRecord {
                n,
                status: "running".to_string(),
                model: Some(model.to_string()),
                preset: Some(job.preset.clone()),
                started_at: Some(now.clone()),
                finished_at: None,
                error_kind: None,
                error_message: None,
                artifact_path: None,
                selected: false,
                in_trash: false,
                estimated_cost_usd: estimated,
                retry_count: 0,
                batch_name: None,
                batch_request_index: None,
            });
            if let Some(value) = estimated {
                manifest.total_estimated_cost_usd += value;
            }
            let index = refs.len();
            refs.push(BatchRef {
                job: job.clone(),
                attempt_n: n,
                index,
            });
        }
        let dirty = !refs.is_empty();
        let next_used = if dirty { Some(manifest.total_estimated_cost_usd) } else { None };
        Ok(((refs, failed_count, next_used), dirty))
    })
}

// Batch 제출 직후 모든 요청의 batch_name·batch_request_index를 단일 manifest 쓰기로 기록함 (중단 재개 근거)
fn attach_batch_metadata(root: &Path, refs: &[BatchRef], batch_name: &str) -> Result<(), String> {
    if refs.is_empty() {
        return Ok(());
    }
    session::update_manifest(root, |manifest| {
        let mut updated = false;
        for reference in refs {
            if let Some(manifest_job) = manifest.jobs.iter_mut().find(|entry| entry.id == reference.job.id) {
                if let Some(attempt) = manifest_job.attempts.iter_mut().find(|entry| entry.n == reference.attempt_n) {
                    attempt.batch_name = Some(batch_name.to_string());
                    attempt.batch_request_index = Some(reference.index);
                    updated = true;
                }
            }
        }
        Ok(((), updated))
    })
}

// Batch 그룹 전체의 동일 종료 상태(실패·취소·시간 초과)를 단일 manifest 쓰기로 반영함
fn mark_batch_group_uniform(
    root: &Path,
    refs: &[BatchRef],
    status: &str,
    label: Option<String>,
    message: Option<String>,
) -> Result<(), String> {
    if refs.is_empty() {
        return Ok(());
    }
    let now = session::now_iso();
    session::update_manifest(root, |manifest| {
        let mut updated = false;
        for reference in refs {
            if let Some(manifest_job) = manifest.jobs.iter_mut().find(|entry| entry.id == reference.job.id) {
                if let Some(attempt) = manifest_job.attempts.iter_mut().find(|entry| entry.n == reference.attempt_n) {
                    attempt.status = status.to_string();
                    attempt.error_kind = label.clone();
                    attempt.error_message = message.clone();
                    attempt.finished_at = Some(now.clone());
                    updated = true;
                }
            }
        }
        Ok(((), updated))
    })
}

// Batch 그룹의 항목별 성공/실패 결과를 단일 manifest 쓰기로 일괄 반영함
fn apply_batch_outcomes(root: &Path, outcomes: &[BatchOutcome]) -> Result<(), String> {
    if outcomes.is_empty() {
        return Ok(());
    }
    let now = session::now_iso();
    session::update_manifest(root, |manifest| {
        let mut updated = false;
        for outcome in outcomes {
            if let Some(manifest_job) = manifest.jobs.iter_mut().find(|entry| entry.id == outcome.job_id) {
                if let Some(attempt) = manifest_job.attempts.iter_mut().find(|entry| entry.n == outcome.attempt_n) {
                    attempt.status = outcome.status.clone();
                    attempt.error_kind = outcome.error_kind.clone();
                    attempt.error_message = outcome.error_message.clone();
                    if outcome.artifact_path.is_some() {
                        attempt.artifact_path = outcome.artifact_path.clone();
                    }
                    attempt.finished_at = Some(now.clone());
                    updated = true;
                }
            }
        }
        Ok(((), updated))
    })
}

async fn run_batch(ctx: Arc<BatchCtx>, runnable: Vec<SelectedJob>, skipped_count: u32, rx: watch::Receiver<bool>) -> FinishedPayload {
    let mut rx = rx;
    let mut succeeded = 0u32;
    let mut failed = 0u32;
    let mut cancelled = 0u32;
    let blocked = 0u32;
    // 신규 attempt는 제출 전에 단계별 1회 쓰기로 생성하고 batch 이름을 일괄 기록함 (중단 시 재개 근거)
    let mut fresh_jobs: Vec<SelectedJob> = Vec::new();
    let mut resume_groups: Vec<(String, Vec<BatchRef>)> = Vec::new();
    for job in &runnable {
        match &job.resume {
            Some(resume) => {
                let entry = resume_groups.iter_mut().find(|(name, _)| name == &resume.batch_name);
                let reference = BatchRef { job: job.clone(), attempt_n: resume.attempt_n, index: resume.index };
                match entry {
                    Some((_, refs)) => refs.push(reference),
                    None => resume_groups.push((resume.batch_name.clone(), vec![reference])),
                }
            }
            None => fresh_jobs.push(job.clone()),
        }
    }
    let fresh_refs = match create_batch_attempts(&ctx.root, &fresh_jobs, &ctx.model) {
        Ok((refs, failed_count, next_used)) => {
            failed += failed_count;
            if let Some(value) = next_used {
                set_used_usd(&ctx.used_usd, value);
            }
            refs
        }
        Err(_) => {
            failed += fresh_jobs.len() as u32;
            Vec::new()
        }
    };
    let mut groups: Vec<(String, Vec<BatchRef>)> = resume_groups;
    if !fresh_refs.is_empty() {
        if ctx.source == Source::Mock {
            let name = format!("mock-{}", ctx.sink.run_id);
            let _ = attach_batch_metadata(&ctx.root, &fresh_refs, &name);
            for reference in &fresh_refs {
                emit_progress(&ctx.sink, &ctx.used_usd, &ctx.stats, Some(reference.job.id.clone()), Some(reference.attempt_n), "running", 0, "Mock Batch 제출됨");
            }
            groups.push((name, fresh_refs));
        } else {
            let specs: Vec<crate::google::BatchRequestSpec> = fresh_refs
                .iter()
                .map(|reference| {
                    let (ratio, size) = session::preset_parts(&reference.job.preset).unwrap_or_else(|| ("1:1".to_string(), "1K".to_string()));
                    crate::google::BatchRequestSpec { prompt: reference.job.prompt.clone(), aspect_ratio: ratio, image_size: size }
                })
                .collect();
            match crate::google::batch_create_specified(&ctx.model, &specs).await {
                Ok(name) => {
                    let _ = attach_batch_metadata(&ctx.root, &fresh_refs, &name);
                    for reference in &fresh_refs {
                        emit_progress(&ctx.sink, &ctx.used_usd, &ctx.stats, Some(reference.job.id.clone()), Some(reference.attempt_n), "running", 0, "Batch 제출됨");
                    }
                    groups.push((name, fresh_refs));
                }
                Err(error) => {
                    let _ = mark_batch_group_uniform(&ctx.root, &fresh_refs, "failed", Some(error.label.clone()), Some(error.message.clone()));
                    for reference in &fresh_refs {
                        emit_progress(&ctx.sink, &ctx.used_usd, &ctx.stats, Some(reference.job.id.clone()), Some(reference.attempt_n), "failed", 0, &error.message);
                        failed += 1;
                    }
                }
            }
        }
    }
    for (name, refs) in &groups {
        if ctx.source == Source::Mock {
            // Mock Batch: 짧게 대기한 뒤 요청별 결과를 확정함
            sleep_or_cancel(std::time::Duration::from_millis(MOCK_DELAY_MS), &mut rx).await;
            if is_cancelled(&rx) {
                let _ = mark_batch_group_uniform(&ctx.root, refs, "cancelled", Some("cancelled".to_string()), Some("취소됨".to_string()));
                for reference in refs {
                    emit_progress(&ctx.sink, &ctx.used_usd, &ctx.stats, Some(reference.job.id.clone()), Some(reference.attempt_n), "cancelled", 0, "취소됨");
                    cancelled += 1;
                }
                continue;
            }
            let mut outcomes: Vec<BatchOutcome> = Vec::with_capacity(refs.len());
            for reference in refs {
                match mock_outcome(&ctx.scenario, reference.job.position, 0) {
                    Ok(image) => {
                        match session::save_artifact(&ctx.root, &reference.job.output, reference.attempt_n, &image.bytes, &image.ext) {
                            Ok(relative) => {
                                outcomes.push(BatchOutcome {
                                    job_id: reference.job.id.clone(),
                                    attempt_n: reference.attempt_n,
                                    status: "succeeded".to_string(),
                                    error_kind: None,
                                    error_message: None,
                                    artifact_path: Some(relative),
                                    progress_message: Some("완료".to_string()),
                                });
                                succeeded += 1;
                            }
                            Err(error) => {
                                outcomes.push(BatchOutcome {
                                    job_id: reference.job.id.clone(),
                                    attempt_n: reference.attempt_n,
                                    status: "failed".to_string(),
                                    error_kind: Some("invalid".to_string()),
                                    error_message: Some(error.clone()),
                                    artifact_path: None,
                                    progress_message: Some(error),
                                });
                                failed += 1;
                            }
                        }
                    }
                    Err(error) => {
                        outcomes.push(BatchOutcome {
                            job_id: reference.job.id.clone(),
                            attempt_n: reference.attempt_n,
                            status: "failed".to_string(),
                            error_kind: Some(error.label.clone()),
                            error_message: Some(error.message.clone()),
                            artifact_path: None,
                            progress_message: Some(error.message),
                        });
                        failed += 1;
                    }
                }
            }
            let _ = apply_batch_outcomes(&ctx.root, &outcomes);
            for outcome in &outcomes {
                if let Some(message) = &outcome.progress_message {
                    emit_progress(&ctx.sink, &ctx.used_usd, &ctx.stats, Some(outcome.job_id.clone()), Some(outcome.attempt_n), &outcome.status, 0, message);
                }
            }
            continue;
        }
        // 실제 Batch 폴링
        let mut polls = 0u32;
        loop {
            if is_cancelled(&rx) {
                let _ = crate::google::batch_cancel(name).await;
                let _ = mark_batch_group_uniform(&ctx.root, refs, "cancelled", Some("cancelled".to_string()), Some("취소됨".to_string()));
                for reference in refs {
                    emit_progress(&ctx.sink, &ctx.used_usd, &ctx.stats, Some(reference.job.id.clone()), Some(reference.attempt_n), "cancelled", 0, "취소됨");
                    cancelled += 1;
                }
                break;
            }
            match crate::google::batch_get_classified(name).await {
                Ok(value) => {
                    let state = crate::google::batch_state(&value);
                    if state.contains("SUCCEEDED") {
                        let responses = crate::google::batch_responses(&value);
                        let mut outcomes: Vec<BatchOutcome> = Vec::with_capacity(refs.len());
                        for reference in refs {
                            let entry = responses.get(reference.index);
                            match entry {
                                None => {
                                    outcomes.push(BatchOutcome {
                                        job_id: reference.job.id.clone(),
                                        attempt_n: reference.attempt_n,
                                        status: "failed".to_string(),
                                        error_kind: Some("invalid".to_string()),
                                        error_message: Some("Batch 응답이 요청 수보다 부족합니다".to_string()),
                                        artifact_path: None,
                                        progress_message: None,
                                    });
                                    failed += 1;
                                }
                                Some(entry) => {
                                    if let Some(entry_error) = entry.get("error") {
                                        let message = entry_error.to_string().chars().take(400).collect::<String>();
                                        outcomes.push(BatchOutcome {
                                            job_id: reference.job.id.clone(),
                                            attempt_n: reference.attempt_n,
                                            status: "failed".to_string(),
                                            error_kind: Some("permanent".to_string()),
                                            error_message: Some(message.clone()),
                                            artifact_path: None,
                                            progress_message: Some(message),
                                        });
                                        failed += 1;
                                    } else if let Some(response) = entry.get("response") {
                                        match crate::google::image_from_response(response) {
                                            Ok(image) => {
                                                match session::save_artifact(&ctx.root, &reference.job.output, reference.attempt_n, &image.bytes, &image.ext) {
                                                    Ok(relative) => {
                                                        outcomes.push(BatchOutcome {
                                                            job_id: reference.job.id.clone(),
                                                            attempt_n: reference.attempt_n,
                                                            status: "succeeded".to_string(),
                                                            error_kind: None,
                                                            error_message: None,
                                                            artifact_path: Some(relative),
                                                            progress_message: Some("완료".to_string()),
                                                        });
                                                        succeeded += 1;
                                                    }
                                                    Err(error) => {
                                                        outcomes.push(BatchOutcome {
                                                            job_id: reference.job.id.clone(),
                                                            attempt_n: reference.attempt_n,
                                                            status: "failed".to_string(),
                                                            error_kind: Some("invalid".to_string()),
                                                            error_message: Some(error),
                                                            artifact_path: None,
                                                            progress_message: None,
                                                        });
                                                        failed += 1;
                                                    }
                                                }
                                            }
                                            Err(error) => {
                                                outcomes.push(BatchOutcome {
                                                    job_id: reference.job.id.clone(),
                                                    attempt_n: reference.attempt_n,
                                                    status: "failed".to_string(),
                                                    error_kind: Some(error.label.clone()),
                                                    error_message: Some(error.message.clone()),
                                                    artifact_path: None,
                                                    progress_message: Some(error.message),
                                                });
                                                failed += 1;
                                            }
                                        }
                                    } else {
                                        outcomes.push(BatchOutcome {
                                            job_id: reference.job.id.clone(),
                                            attempt_n: reference.attempt_n,
                                            status: "failed".to_string(),
                                            error_kind: Some("invalid".to_string()),
                                            error_message: Some("Batch 응답 형식을 해석하지 못했습니다".to_string()),
                                            artifact_path: None,
                                            progress_message: None,
                                        });
                                        failed += 1;
                                    }
                                }
                            }
                        }
                        let _ = apply_batch_outcomes(&ctx.root, &outcomes);
                        for outcome in &outcomes {
                            if let Some(message) = &outcome.progress_message {
                                emit_progress(&ctx.sink, &ctx.used_usd, &ctx.stats, Some(outcome.job_id.clone()), Some(outcome.attempt_n), &outcome.status, 0, message);
                            }
                        }
                        break;
                    } else if state.contains("FAILED") {
                        let message = format!("Batch 실패 상태: {state}");
                        let _ = mark_batch_group_uniform(&ctx.root, refs, "failed", Some("permanent".to_string()), Some(message.clone()));
                        for reference in refs {
                            emit_progress(&ctx.sink, &ctx.used_usd, &ctx.stats, Some(reference.job.id.clone()), Some(reference.attempt_n), "failed", 0, &message);
                            failed += 1;
                        }
                        break;
                    } else if state.contains("CANCELLED") {
                        let _ = mark_batch_group_uniform(&ctx.root, refs, "cancelled", Some("cancelled".to_string()), Some("서버에서 취소됨".to_string()));
                        cancelled += refs.len() as u32;
                        break;
                    }
                }
                Err(error) => {
                    if error.kind == ErrorKind::Transient {
                        for reference in refs {
                            emit_progress(&ctx.sink, &ctx.used_usd, &ctx.stats, Some(reference.job.id.clone()), Some(reference.attempt_n), "running", 0, "Batch 상태 조회 재시도 중");
                        }
                    } else {
                        let _ = mark_batch_group_uniform(&ctx.root, refs, "failed", Some(error.label.clone()), Some(error.message.clone()));
                        failed += refs.len() as u32;
                        break;
                    }
                }
            }
            polls += 1;
            if polls > 480 {
                let _ = mark_batch_group_uniform(&ctx.root, refs, "failed", Some("timeout".to_string()), Some("Batch 폴링 시간 초과(2시간)".to_string()));
                failed += refs.len() as u32;
                break;
            }
            sleep_or_cancel(std::time::Duration::from_secs(15), &mut rx).await;
        }
    }
    let used = get_used_usd(&ctx.used_usd);
    let status = if is_cancelled(&rx) {
        "cancelled".to_string()
    } else if blocked > 0 {
        "cap_reached".to_string()
    } else {
        "completed".to_string()
    };
    FinishedPayload {
        run_id: ctx.sink.run_id.clone(),
        status,
        succeeded,
        failed,
        cancelled,
        skipped: skipped_count,
        blocked,
        used_usd: used,
        max_concurrent: ctx.stats.max(),
        message: "Batch 실행 종료".to_string(),
    }
}

#[tauri::command]
pub async fn execute_jobs(
    app: AppHandle,
    runs: State<'_, ExecutionRuns>,
    path: String,
    job_ids: Vec<String>,
    model: String,
    mode: String,
    concurrency: Option<u32>,
    source: String,
    mock_scenario: Option<String>,
) -> Result<String, String> {
    let source_kind = match source.as_str() {
        "real" => Source::Real,
        "mock" => Source::Mock,
        other => return Err(format!("지원하지 않는 실행 원본입니다: {other}")),
    };
    if mode != "parallel" && mode != "batch" {
        return Err(format!("지원하지 않는 실행 방식입니다: {mode}"));
    }
    if mode == "batch" && !batch_supported(&model) {
        return Err(format!("Batch를 지원하지 않는 모델입니다: {model}"));
    }
    let session_key = path.clone();
    {
        let mut active = runs.active_sessions.lock().await;
        if active.contains(&session_key) {
            return Err("이미 실행 중인 세션입니다".to_string());
        }
        active.insert(session_key.clone());
    }
    let cleanup_session = |active: Arc<Mutex<HashSet<String>>>, key: String| async move {
        active.lock().await.remove(&key);
    };
    let (root, mut manifest, valid) = match load_context(&path) {
        Ok(context) => context,
        Err(error) => {
            cleanup_session(runs.active_sessions.clone(), session_key).await;
            return Err(error);
        }
    };
    // 이전 프로세스에서 중단된 attempt를 interrupted로 확정함
    let has_interrupted = manifest.jobs.iter().any(|manifest_job| {
        manifest_job
            .attempts
            .iter()
            .any(|attempt| matches!(attempt.status.as_str(), "queued" | "running" | "retrying"))
    });
    if has_interrupted {
        manifest = match session::update_manifest(&root, |latest| {
            let mut changed = false;
            for manifest_job in &mut latest.jobs {
                for attempt in &mut manifest_job.attempts {
                    if matches!(attempt.status.as_str(), "queued" | "running" | "retrying") {
                        attempt.status = "interrupted".to_string();
                        attempt.finished_at = Some(session::now_iso());
                        changed = true;
                    }
                }
            }
            Ok((latest.clone(), changed))
        }) {
            Ok(updated) => updated,
            Err(error) => {
                cleanup_session(runs.active_sessions.clone(), session_key).await;
                return Err(error);
            }
        };
    }
    let (runnable, skipped) = select_runnable(&root, &manifest, &valid, &job_ids);
    if runnable.is_empty() {
        cleanup_session(runs.active_sessions.clone(), session_key).await;
        return Err("실행할 Job이 없습니다. 완료되었거나 선택이 비어 있거나 명세가 잘못되었을 수 있습니다".to_string());
    }
    let batch_estimate = if mode == "batch" {
        let mut total = 0.0f64;
        let mut unknown = false;
        for job in &runnable {
            if job.resume.is_some() {
                continue;
            }
            if let Some(view) = valid.get(&job.id) {
                match price_per_image(&model, &resolution_of(view), "batch") {
                    Some(price) => total += price,
                    None => unknown = true,
                }
            }
        }
        Some((total, unknown))
    } else {
        None
    };
    let (concurrency_value, initial_cap, initial_used_usd, batch_cap_error) = match session::update_manifest(&root, |latest| {
        let conc = concurrency
            .unwrap_or(latest.session.concurrency)
            .clamp(1, 10);
        latest.session.concurrency = conc;
        latest.session.image_model = model.clone();
        latest.session.mode = mode.clone();
        let mut over_cap_msg: Option<String> = None;
        if let Some((total, unknown)) = batch_estimate {
            // Batch 제출 전에 최신 디스크 manifest 기준으로 상한을 한 번에 검사함 (가격이 확인된 경우만)
            if !unknown {
                if let Some(cap_value) = latest.session.cost_cap_usd {
                    if latest.total_estimated_cost_usd + total > cap_value + 1e-9 {
                        over_cap_msg = Some(format!(
                            "예상 금액이 비용 상한을 초과합니다. 누적 ${:.4} + 예상 ${:.4} > 상한 ${:.4}",
                            latest.total_estimated_cost_usd, total, cap_value
                        ));
                    }
                }
            }
        }
        Ok(((conc, latest.session.cost_cap_usd, latest.total_estimated_cost_usd, over_cap_msg), true))
    }) {
        Ok(result) => result,
        Err(error) => {
            cleanup_session(runs.active_sessions.clone(), session_key).await;
            return Err(error);
        }
    };
    if let Some(error) = batch_cap_error {
        cleanup_session(runs.active_sessions.clone(), session_key).await;
        return Err(error);
    }
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let run_id = format!("run-{millis}-{}", RUN_SEQ.fetch_add(1, Ordering::SeqCst));
    let (cancel_tx, cancel_rx) = watch::channel(false);
    runs.map.lock().await.insert(run_id.clone(), cancel_tx);
    let shared_used_usd = Arc::new(std::sync::Mutex::new(initial_used_usd));
    let stats = Arc::new(GenStats::default());
    let sink = Sink { app: app.clone(), run_id: run_id.clone() };
    let runs_map = runs.map.clone();
    let active_sessions = runs.active_sessions.clone();
    let cleanup_run_id = run_id.clone();
    let scenario = mock_scenario.unwrap_or_else(|| "mixed".to_string());
    let skipped_count = skipped.len() as u32;
    tokio::spawn(async move {
        let finished = if mode == "batch" {
            let ctx = Arc::new(BatchCtx {
                root: root.clone(),
                used_usd: shared_used_usd.clone(),
                model: model.clone(),
                source: source_kind,
                scenario: scenario.clone(),
                stats: stats.clone(),
                sink: sink.clone(),
            });
            run_batch(ctx, runnable, skipped_count, cancel_rx).await
        } else {
            let ctx = Arc::new(ParallelCtx {
                root: root.clone(),
                used_usd: shared_used_usd.clone(),
                model: model.clone(),
                source: source_kind,
                scenario: scenario.clone(),
                cap: initial_cap,
                stats: stats.clone(),
                cap_hit: Arc::new(AtomicBool::new(false)),
                sink: sink.clone(),
            });
            let semaphore = Arc::new(Semaphore::new(concurrency_value as usize));
            let mut handles = Vec::new();
            let mut local_rx = cancel_rx;
            for job in runnable {
                let _ = &mut local_rx;
                handles.push(tokio::spawn(execute_one_parallel(
                    ctx.clone(),
                    job,
                    semaphore.clone(),
                    local_rx.clone(),
                )));
            }
            let cap_hit = ctx.cap_hit.clone();
            let mut succeeded = 0u32;
            let mut failed = 0u32;
            let mut cancelled = 0u32;
            let mut blocked = 0u32;
            for handle in handles {
                match handle.await {
                    Ok(JobOutcome::Success) => succeeded += 1,
                    Ok(JobOutcome::Failed) => failed += 1,
                    Ok(JobOutcome::Cancelled) => cancelled += 1,
                    Ok(JobOutcome::Blocked) => blocked += 1,
                    Err(_) => failed += 1,
                }
            }
            let used = get_used_usd(&shared_used_usd);
            let status = if *local_rx.borrow() {
                "cancelled".to_string()
            } else if cap_hit.load(Ordering::SeqCst) {
                "cap_reached".to_string()
            } else {
                "completed".to_string()
            };
            FinishedPayload {
                run_id: sink.run_id.clone(),
                status,
                succeeded,
                failed,
                cancelled,
                skipped: skipped_count,
                blocked,
                used_usd: used,
                max_concurrent: stats.max(),
                message: "병렬 실행 종료".to_string(),
            }
        };
        let _ = sink.app.emit("execution-finished", &finished);
        runs_map.lock().await.remove(&cleanup_run_id);
        active_sessions.lock().await.remove(&session_key);
    });
    Ok(run_id)
}

#[tauri::command]
pub async fn cancel_execution(runs: State<'_, ExecutionRuns>, run_id: String) -> Result<(), String> {
    let sender = runs.map.lock().await.get(&run_id).cloned();
    match sender {
        Some(sender) => {
            let _ = sender.send(true);
            Ok(())
        }
        None => Err("실행 중인 작업이 없습니다".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn load_context_preserves_errors_and_filters_valid_jobs() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let parent = std::env::temp_dir().join(format!(
            "imggen-dev031-ctx-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir_all(&parent).expect("create temp parent");

        let missing_dir = parent.join("does-not-exist");
        let missing_err = load_context(&missing_dir.to_string_lossy()).err().expect("missing dir error");
        assert!(missing_err.contains("세션 폴더가 없습니다"));

        let view = session::create_session(
            &parent.to_string_lossy(),
            "dev031-ctx",
            None,
            None,
            None,
            None,
            None,
        )
        .expect("create session");
        let root = PathBuf::from(&view.path);

        std::fs::write(
            root.join("jobs").join("001.md"),
            "---\nid: 001\nprompt: A minimal brass lamp on stone desk.\nprompt_ko: 돌 책상 위 황동 램프\npreset: 1:1/1K\noutput: 001\nparent_job: null\nversion: 1\n---\n",
        )
        .expect("write valid job");
        std::fs::write(
            root.join("jobs").join("002.md"),
            "---\nid: 002\nprompt: Invalid preset job.\npreset: 99:99/8K\noutput: 002\nparent_job: null\nversion: 1\n---\n",
        )
        .expect("write invalid job");

        let (loaded_root, loaded_manifest, valid) = load_context(&view.path).expect("load context");
        assert_eq!(loaded_root, root);
        assert_eq!(loaded_manifest.session.title, "dev031-ctx");
        assert_eq!(valid.len(), 1);
        assert!(valid.contains_key("001"));
        assert!(!valid.contains_key("002"));

        // manifest 파싱 실패 오류 메시지 계약 유지 확인
        std::fs::write(root.join("manifest.json"), "{ invalid json").expect("corrupt manifest");
        let parse_err = load_context(&view.path).err().expect("corrupt manifest error");
        assert!(parse_err.starts_with("manifest.json 파싱 실패:"));

        // manifest 부재 오류 메시지 계약 유지 확인
        std::fs::remove_file(root.join("manifest.json")).expect("remove manifest");
        let no_manifest_err = load_context(&view.path).err().expect("missing manifest error");
        assert_eq!(no_manifest_err, "manifest.json이 없습니다");

        std::fs::remove_dir_all(&parent).ok();
    }

    #[test]
    fn batch_phase_helpers_write_manifest_once_per_phase_and_preserve_selection() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let parent = std::env::temp_dir().join(format!(
            "imggen-dev032-batch-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir_all(&parent).expect("create temp parent");
        let view = session::create_session(
            &parent.to_string_lossy(),
            "dev032-batch",
            None,
            None,
            None,
            None,
            Some("batch".to_string()),
        )
        .expect("create session");
        let root = PathBuf::from(&view.path);

        // 000번 완료 Job(실행 중 대표 선택 대상) + 001..050 Batch 대상 50건 준비
        let mut selected_jobs = Vec::new();
        session::update_manifest(&root, |manifest| {
            manifest.jobs.push(session::ManifestJob {
                id: "000".to_string(),
                output: "000".to_string(),
                parent_job: None,
                version: 1,
                attempts: vec![AttemptRecord {
                    n: 1,
                    status: "succeeded".to_string(),
                    artifact_path: Some("images/000-a1.png".to_string()),
                    selected: false,
                    ..Default::default()
                }],
            });
            for idx in 1..=50usize {
                let id = format!("{idx:03}");
                manifest.jobs.push(session::ManifestJob {
                    id: id.clone(),
                    output: id.clone(),
                    parent_job: None,
                    version: 1,
                    attempts: Vec::new(),
                });
                selected_jobs.push(SelectedJob {
                    id: id.clone(),
                    prompt: format!("Prompt {id}"),
                    preset: "1:1/1K".to_string(),
                    output: id,
                    position: idx - 1,
                    resume: None,
                });
            }
            Ok(((), true))
        })
        .expect("seed 50 jobs");

        // 1단계: 50건 attempt 생성이 manifest 1회 쓰기로 완료되어야 함
        let before_create = session::manifest_write_count_for(&root);
        let (refs, create_failed, used_after_create) =
            create_batch_attempts(&root, &selected_jobs, "gemini-3.1-flash-image")
                .expect("create batch attempts");
        assert_eq!(create_failed, 0);
        assert_eq!(refs.len(), 50);
        assert_eq!(
            session::manifest_write_count_for(&root) - before_create,
            1,
            "Batch attempt 50건 생성은 manifest를 1회만 써야 함"
        );
        let expected_cost = 50.0 * 0.0168;
        assert!((used_after_create.expect("used") - expected_cost).abs() < 1e-9);

        // 2단계: 50건 batch_name·batch_request_index 기록도 manifest 1회 쓰기로 완료되어야 함
        let before_meta = session::manifest_write_count_for(&root);
        attach_batch_metadata(&root, &refs, "batches/dev032-test").expect("attach metadata");
        assert_eq!(
            session::manifest_write_count_for(&root) - before_meta,
            1,
            "Batch 메타데이터 50건 기록은 manifest를 1회만 써야 함"
        );

        // 중단 재개 근거 확인: select_runnable이 모든 50건을 Resume으로 인식해야 함
        let (manifest_mid, _) = session::read_manifest(&root);
        let manifest_mid = manifest_mid.expect("manifest mid");
        let mut valid_map = HashMap::new();
        for job in &selected_jobs {
            valid_map.insert(
                job.id.clone(),
                JobView {
                    id: Some(job.id.clone()),
                    prompt: job.prompt.clone(),
                    prompt_ko: String::new(),
                    preset: job.preset.clone(),
                    output: job.output.clone(),
                    parent_job: None,
                    version: Some(1),
                    body: String::new(),
                    file_name: format!("{}.md", job.id),
                    errors: Vec::new(),
                    status: "running".to_string(),
                    attempts: Vec::new(),
                },
            );
        }
        let (resumable, _) = select_runnable(&root, &manifest_mid, &valid_map, &[]);
        assert_eq!(resumable.len(), 50);
        assert!(resumable.iter().enumerate().all(|(idx, item)| {
            item.resume
                .as_ref()
                .map(|r| r.batch_name == "batches/dev032-test" && r.index == idx && r.attempt_n == 1)
                .unwrap_or(false)
        }));

        // 실행 중 사용자가 000번 대표 선택을 변경
        session::set_attempt_selected(&view.path, "000", 1, true).expect("concurrent select");

        // 3단계: 50건 결과 반영이 manifest 1회 쓰기로 완료되고 000번 선택이 유지되어야 함
        let outcomes: Vec<BatchOutcome> = refs
            .iter()
            .map(|r| BatchOutcome {
                job_id: r.job.id.clone(),
                attempt_n: r.attempt_n,
                status: "succeeded".to_string(),
                error_kind: None,
                error_message: None,
                artifact_path: Some(format!("images/{}-a1.png", r.job.output)),
                progress_message: Some("완료".to_string()),
            })
            .collect();
        let before_outcomes = session::manifest_write_count_for(&root);
        apply_batch_outcomes(&root, &outcomes).expect("apply batch outcomes");
        assert_eq!(
            session::manifest_write_count_for(&root) - before_outcomes,
            1,
            "Batch 결과 50건 반영은 manifest를 1회만 써야 함"
        );

        let (manifest_done, _) = session::read_manifest(&root);
        let manifest_done = manifest_done.expect("manifest done");
        let job000 = manifest_done.jobs.iter().find(|j| j.id == "000").expect("job 000");
        assert!(job000.attempts[0].selected, "Batch 결과 일괄 쓰기 후에도 000번 선택이 유지되어야 함");
        for idx in 1..=50usize {
            let id = format!("{idx:03}");
            let job = manifest_done.jobs.iter().find(|j| j.id == id).expect("batch job");
            assert_eq!(job.attempts[0].status, "succeeded");
            assert_eq!(job.attempts[0].batch_name.as_deref(), Some("batches/dev032-test"));
            assert_eq!(job.attempts[0].batch_request_index, Some(idx - 1));
        }

        // 4단계: 일괄 취소/실패도 manifest 1회 쓰기로 완료되어야 함
        let before_uniform = session::manifest_write_count_for(&root);
        mark_batch_group_uniform(
            &root,
            &refs,
            "cancelled",
            Some("cancelled".to_string()),
            Some("취소됨".to_string()),
        )
        .expect("mark uniform");
        assert_eq!(
            session::manifest_write_count_for(&root) - before_uniform,
            1,
            "Batch 일괄 취소 50건은 manifest를 1회만 써야 함"
        );

        std::fs::remove_dir_all(&parent).ok();
    }

    #[test]
    fn parallel_update_attempt_preserves_concurrent_selection() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let parent = std::env::temp_dir().join(format!(
            "imggen-dev032-parallel-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir_all(&parent).expect("create temp parent");
        let view = session::create_session(
            &parent.to_string_lossy(),
            "dev032-parallel",
            None,
            None,
            None,
            None,
            Some("parallel".to_string()),
        )
        .expect("create session");
        let root = PathBuf::from(&view.path);

        session::update_manifest(&root, |manifest| {
            manifest.jobs.push(session::ManifestJob {
                id: "001".to_string(),
                output: "001".to_string(),
                parent_job: None,
                version: 1,
                attempts: vec![AttemptRecord {
                    n: 1,
                    status: "succeeded".to_string(),
                    artifact_path: Some("images/001-a1.png".to_string()),
                    selected: false,
                    ..Default::default()
                }],
            });
            manifest.jobs.push(session::ManifestJob {
                id: "002".to_string(),
                output: "002".to_string(),
                parent_job: None,
                version: 1,
                attempts: Vec::new(),
            });
            Ok(((), true))
        })
        .expect("seed parallel jobs");

        let used_usd = Arc::new(std::sync::Mutex::new(0.0));
        let job2 = SelectedJob {
            id: "002".to_string(),
            prompt: "Parallel prompt 002".to_string(),
            preset: "1:1/1K".to_string(),
            output: "002".to_string(),
            position: 0,
            resume: None,
        };
        let attempt_n = create_attempt(&root, &used_usd, &job2, "gemini-3.1-flash-image", Some(0.0336), None)
            .expect("create attempt")
            .expect("attempt_n");
        assert_eq!(attempt_n, 1);

        // 실행 중 사용자가 001번 대표 선택 토글
        session::set_attempt_selected(&view.path, "001", 1, true).expect("select 001");

        // 이어서 002번 실행 완료 기록
        update_attempt(&root, "002", attempt_n, |attempt| {
            attempt.status = "succeeded".to_string();
            attempt.artifact_path = Some("images/002-a1.png".to_string());
        })
        .expect("update 002");

        let (final_manifest, _) = session::read_manifest(&root);
        let final_manifest = final_manifest.expect("final manifest");
        let j1 = final_manifest.jobs.iter().find(|j| j.id == "001").expect("001");
        let j2 = final_manifest.jobs.iter().find(|j| j.id == "002").expect("002");
        assert!(j1.attempts[0].selected, "병렬 실행 update_attempt가 001번 선택을 덮어쓰지 않아야 함");
        assert_eq!(j2.attempts[0].status, "succeeded");
        assert_eq!(j2.attempts[0].artifact_path.as_deref(), Some("images/002-a1.png"));

        std::fs::remove_dir_all(&parent).ok();
    }
}