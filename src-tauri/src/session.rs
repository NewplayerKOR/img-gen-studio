use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

pub const DEFAULT_CHAT_MODEL: &str = "gemini-3.5-flash-lite";
pub const DEFAULT_IMAGE_MODEL: &str = "gemini-3.1-flash-image";
pub const DEFAULT_PRESET: &str = "1:1/1K";
pub const DEFAULT_MODE: &str = "parallel";
pub const DEFAULT_CONCURRENCY: u32 = 3;

const ALLOWED_RATIOS: [&str; 10] = [
    "1:1", "2:3", "3:2", "3:4", "4:3", "4:5", "5:4", "9:16", "16:9", "21:9",
];
const ALLOWED_RESOLUTIONS: [&str; 3] = ["1K", "2K", "4K"];
const REQUIRED_FIELDS: [&str; 6] = ["id", "prompt", "preset", "output", "parent_job", "version"];

pub fn valid_preset(preset: &str) -> bool {
    let mut parts = preset.split('/');
    let ratio = parts.next().unwrap_or("");
    let resolution = parts.next().unwrap_or("");
    parts.next().is_none()
        && ALLOWED_RATIOS.contains(&ratio)
        && ALLOWED_RESOLUTIONS.contains(&resolution)
}

pub fn normalize_prompt(prompt: &str) -> String {
    let collapsed = prompt.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.trim_end_matches('.').trim().to_string()
}

fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn slugify(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .filter(|c| !matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') && !c.is_control())
        .collect();
    let mut slug = String::new();
    let mut last_dash = true;
    for ch in cleaned.chars() {
        if ch.is_whitespace() {
            if !last_dash {
                slug.push('-');
                last_dash = true;
            }
        } else {
            slug.push(ch);
            last_dash = false;
        }
    }
    let mut trimmed = slug.trim_matches('-').to_string();
    while trimmed.contains("--") {
        trimmed = trimmed.replace("--", "-");
    }
    let truncated: String = trimmed.chars().take(40).collect();
    let result = truncated.trim_matches('-').to_string();
    if result.is_empty() {
        "untitled".to_string()
    } else {
        result
    }
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct AttemptRecord {
    pub n: u32,
    pub status: String,
    pub model: Option<String>,
    pub preset: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub error_kind: Option<String>,
    pub error_message: Option<String>,
    pub artifact_path: Option<String>,
    pub selected: bool,
    pub in_trash: bool,
    pub estimated_cost_usd: Option<f64>,
    #[serde(default)]
    pub retry_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_request_index: Option<usize>,
}

#[derive(Serialize, Clone)]
pub struct AttemptView {
    pub n: u32,
    pub status: String,
    pub model: Option<String>,
    pub preset: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub error_kind: Option<String>,
    pub error_message: Option<String>,
    pub artifact_path: Option<String>,
    pub selected: bool,
    pub in_trash: bool,
    pub estimated_cost_usd: Option<f64>,
    pub retry_count: u32,
    pub batch_name: Option<String>,
    pub batch_request_index: Option<usize>,
    pub artifact_exists: bool,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct ManifestJob {
    pub id: String,
    pub output: String,
    pub parent_job: Option<String>,
    pub version: u32,
    pub attempts: Vec<AttemptRecord>,
}

fn default_concurrency() -> u32 {
    3
}

#[derive(Serialize, Deserialize, Clone)]
pub struct SessionInfo {
    pub title: String,
    pub created_at: String,
    pub cost_cap_usd: Option<f64>,
    pub chat_model: String,
    pub image_model: String,
    pub preset: String,
    pub mode: String,
    #[serde(default = "default_concurrency")]
    pub concurrency: u32,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Manifest {
    pub version: u32,
    pub session: SessionInfo,
    pub jobs: Vec<ManifestJob>,
    pub total_estimated_cost_usd: f64,
}

#[derive(Serialize, Clone)]
pub struct JobView {
    pub id: Option<String>,
    pub prompt: String,
    pub prompt_ko: String,
    pub preset: String,
    pub output: String,
    pub parent_job: Option<String>,
    pub version: Option<i64>,
    pub body: String,
    pub file_name: String,
    pub errors: Vec<String>,
    pub status: String,
    pub attempts: Vec<AttemptView>,
}

#[derive(Serialize, Clone)]
pub struct SessionView {
    pub path: String,
    pub manifest: Option<Manifest>,
    pub jobs: Vec<JobView>,
    pub errors: Vec<String>,
    pub missing: Vec<String>,
}

fn strip_quotes(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        trimmed[1..trimmed.len() - 1].to_string()
    } else {
        trimmed.to_string()
    }
}

fn parse_job_text(text: &str, file_name: &str) -> JobView {
    let mut errors = Vec::new();
    let mut fields: HashMap<String, String> = HashMap::new();
    let mut body = String::new();
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() || lines[0].trim() != "---" {
        errors.push("frontmatter 시작(---)이 없습니다".to_string());
        return JobView {
            id: None,
            prompt: String::new(),
            prompt_ko: String::new(),
            preset: String::new(),
            output: String::new(),
            parent_job: None,
            version: None,
            body,
            file_name: file_name.to_string(),
            errors,
            status: "pending".to_string(),
            attempts: Vec::new(),
        };
    }
    let mut closing = None;
    for (index, line) in lines.iter().enumerate().skip(1) {
        if line.trim() == "---" {
            closing = Some(index);
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        match trimmed.split_once(':') {
            Some((key, value)) => {
                fields.insert(key.trim().to_string(), strip_quotes(value));
            }
            None => errors.push(format!("frontmatter 줄을 해석하지 못했습니다: {line}")),
        }
    }
    match closing {
        Some(index) => {
            body = lines.iter().skip(index + 1).cloned().collect::<Vec<_>>().join("\n");
        }
        None => errors.push("frontmatter 종료(---)가 없습니다".to_string()),
    }
    for required in REQUIRED_FIELDS {
        if !fields.contains_key(required) {
            errors.push(format!("필수 필드 누락: {required}"));
        }
    }
    let prompt = fields.get("prompt").cloned().unwrap_or_default();
    let prompt_ko = fields
        .get("prompt_ko")
        .map(|value| single_line(value))
        .unwrap_or_default();
    if fields.contains_key("prompt") && prompt.trim().is_empty() {
        errors.push("prompt가 비어 있습니다".to_string());
    }
    let preset = fields.get("preset").cloned().unwrap_or_default();
    if fields.contains_key("preset") && !valid_preset(&preset) {
        errors.push(format!("지원하지 않는 preset입니다: {preset}"));
    }
    let version = match fields.get("version") {
        Some(raw) => match raw.trim().parse::<i64>() {
            Ok(value) if value >= 1 => Some(value),
            _ => {
                errors.push(format!("version은 1 이상의 정수여야 합니다: {raw}"));
                None
            }
        },
        None => None,
    };
    let parent_raw = fields.get("parent_job").cloned().unwrap_or_default();
    let parent_job = if parent_raw.trim().is_empty() || parent_raw.trim() == "null" {
        None
    } else {
        Some(parent_raw.trim().to_string())
    };
    JobView {
        id: fields.get("id").cloned().filter(|v| !v.trim().is_empty()),
        prompt,
        prompt_ko,
        preset,
        output: fields.get("output").cloned().unwrap_or_default(),
        parent_job,
        version,
        body,
        file_name: file_name.to_string(),
        errors,
        status: "pending".to_string(),
        attempts: Vec::new(),
    }
}

pub(crate) fn load_job_files(session_path: &Path) -> Vec<JobView> {
    let jobs_dir = session_path.join("jobs");
    let mut views = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&jobs_dir) {
        let mut files: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|path| {
                path.extension()
                    .map(|ext| ext.to_string_lossy().to_lowercase() == "md")
                    .unwrap_or(false)
            })
            .collect();
        files.sort();
        for path in files {
            let file_name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            match std::fs::read_to_string(&path) {
                Ok(text) => views.push(parse_job_text(&text, &file_name)),
                Err(error) => views.push(JobView {
                    id: None,
                    prompt: String::new(),
                    prompt_ko: String::new(),
                    preset: String::new(),
                    output: String::new(),
                    parent_job: None,
                    version: None,
                    body: String::new(),
                    file_name,
                    errors: vec![format!("파일 읽기 실패: {error}")],
                    status: "pending".to_string(),
                    attempts: Vec::new(),
                }),
            }
        }
    }
    views
}

fn cross_validate(jobs: &mut [JobView]) {
    let mut seen_ids: HashMap<String, String> = HashMap::new();
    let mut seen_outputs: HashMap<String, String> = HashMap::new();
    let mut seen_prompts: HashMap<String, String> = HashMap::new();
    for job in jobs.iter_mut() {
        let label = job.id.clone().unwrap_or_else(|| job.file_name.clone());
        if let Some(id) = &job.id {
            if let Some(first) = seen_ids.get(id) {
                job.errors.push(format!("중복 id입니다: {id} (먼저 선언: {first})"));
            } else {
                seen_ids.insert(id.clone(), label.clone());
            }
        }
        if !job.output.trim().is_empty() {
            if let Some(first) = seen_outputs.get(&job.output) {
                job.errors.push(format!("중복 output입니다: {} (먼저 선언: {first})", job.output));
            } else {
                seen_outputs.insert(job.output.clone(), label.clone());
            }
        }
        let normalized = normalize_prompt(&job.prompt);
        if !normalized.is_empty() {
            if let Some(first) = seen_prompts.get(&normalized) {
                job.errors.push(format!("정규화 prompt가 중복입니다 (먼저 선언: {first})"));
            } else {
                seen_prompts.insert(normalized, label.clone());
            }
        }
    }
}

pub(crate) fn load_validated_job_files(session_path: &Path) -> Vec<JobView> {
    let mut jobs = load_job_files(session_path);
    cross_validate(&mut jobs);
    jobs
}

static SESSION_MANIFEST_LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<RwLock<()>>>>> =
    OnceLock::new();
static MANIFEST_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
static MANIFEST_WRITE_COUNTS: OnceLock<Mutex<HashMap<PathBuf, u64>>> = OnceLock::new();

#[cfg(test)]
pub(crate) fn manifest_write_count_for(session_path: &Path) -> u64 {
    let key = session_lock_key(session_path);
    let map = MANIFEST_WRITE_COUNTS.get_or_init(|| Mutex::new(HashMap::new()));
    *map.lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .unwrap_or(&0)
}

fn session_lock_key(session_path: &Path) -> PathBuf {
    std::fs::canonicalize(session_path).unwrap_or_else(|_| session_path.to_path_buf())
}

fn session_manifest_lock(session_path: &Path) -> Arc<RwLock<()>> {
    let key = session_lock_key(session_path);
    let registry = SESSION_MANIFEST_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = registry.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .entry(key)
        .or_insert_with(|| Arc::new(RwLock::new(())))
        .clone()
}

fn remove_session_manifest_lock(key: &Path) {
    if let Some(registry) = SESSION_MANIFEST_LOCKS.get() {
        let mut guard = registry.lock().unwrap_or_else(|e| e.into_inner());
        let removable = guard
            .get(key)
            .map(|lock| Arc::strong_count(lock) == 1)
            .unwrap_or(false);
        if removable {
            guard.remove(key);
        }
    }
}

fn read_manifest_unlocked(session_path: &Path) -> (Option<Manifest>, Vec<String>) {
    let path = session_path.join("manifest.json");
    match std::fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<Manifest>(&text) {
            Ok(manifest) => (Some(manifest), Vec::new()),
            Err(error) => (None, vec![format!("manifest.json 파싱 실패: {error}")]),
        },
        Err(_) => (None, vec!["manifest.json이 없습니다".to_string()]),
    }
}

fn open_manifest_unlocked(root: &Path) -> Result<Manifest, String> {
    let (manifest, errors) = read_manifest_unlocked(root);
    manifest.ok_or_else(|| errors.join("; "))
}

fn write_manifest_unlocked(session_path: &Path, manifest: &Manifest) -> Result<(), String> {
    let text = serde_json::to_string_pretty(manifest)
        .map_err(|e| format!("manifest 직렬화 실패: {e}"))?;
    let seq = MANIFEST_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = session_path.join(format!("manifest.json.{}.{seq}.tmp", std::process::id()));
    if let Err(error) = std::fs::write(&tmp_path, format!("{text}\n")) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("manifest 저장 실패: {error}"));
    }
    if let Err(error) = std::fs::rename(&tmp_path, session_path.join("manifest.json")) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("manifest 교체 실패: {error}"));
    }
    #[cfg(test)]
    {
        let key = session_lock_key(session_path);
        let map = MANIFEST_WRITE_COUNTS.get_or_init(|| Mutex::new(HashMap::new()));
        *map.lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(key)
            .or_insert(0) += 1;
    }
    Ok(())
}

pub(crate) fn read_manifest(session_path: &Path) -> (Option<Manifest>, Vec<String>) {
    let lock = session_manifest_lock(session_path);
    let _guard = lock.read().unwrap_or_else(|e| e.into_inner());
    read_manifest_unlocked(session_path)
}

pub(crate) fn write_manifest(session_path: &Path, manifest: &Manifest) -> Result<(), String> {
    let lock = session_manifest_lock(session_path);
    let _guard = lock.write().unwrap_or_else(|e| e.into_inner());
    write_manifest_unlocked(session_path, manifest)
}

// 세션별 단일 writer 락 아래 최신 디스크 manifest를 읽어 변경분만 반영·저장함
pub(crate) fn update_manifest<R>(
    session_path: &Path,
    mutate: impl FnOnce(&mut Manifest) -> Result<(R, bool), String>,
) -> Result<R, String> {
    let lock = session_manifest_lock(session_path);
    let _guard = lock.write().unwrap_or_else(|e| e.into_inner());
    let mut manifest = open_manifest_unlocked(session_path)?;
    let (result, dirty) = mutate(&mut manifest)?;
    if dirty {
        write_manifest_unlocked(session_path, &manifest)?;
    }
    Ok(result)
}

pub fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339()
}

pub fn preset_parts(preset: &str) -> Option<(String, String)> {
    let mut parts = preset.split('/');
    let ratio = parts.next()?.to_string();
    let resolution = parts.next()?.to_string();
    if parts.next().is_some() || ratio.is_empty() || resolution.is_empty() {
        return None;
    }
    Some((ratio, resolution))
}

pub fn save_artifact(
    session_path: &Path,
    output: &str,
    attempt_n: u32,
    bytes: &[u8],
    ext: &str,
) -> Result<String, String> {
    let images_dir = session_path.join("images");
    std::fs::create_dir_all(&images_dir).map_err(|e| format!("images 폴더 생성 실패: {e}"))?;
    let relative = format!("images/{output}-a{attempt_n}.{ext}");
    std::fs::write(session_path.join(&relative), bytes)
        .map_err(|e| format!("Artifact 저장 실패({relative}): {e}"))?;
    Ok(relative)
}

pub fn load_session(session_path: &str) -> Result<SessionView, String> {
    let root = PathBuf::from(session_path);
    if !root.is_dir() {
        return Err(format!("세션 폴더가 없습니다: {session_path}"));
    }
    let (manifest, mut errors) = read_manifest(&root);
    let mut jobs = load_validated_job_files(&root);
    let mut missing = Vec::new();
    // 동일 artifact_path의 exists() 조회를 호출 내 1회로 통합함
    let mut artifact_exists_cache: HashMap<&str, bool> = HashMap::new();
    if let Some(manifest_ref) = &manifest {
        for job in &manifest_ref.jobs {
            for attempt in &job.attempts {
                if let Some(artifact) = &attempt.artifact_path {
                    let exists = *artifact_exists_cache
                        .entry(artifact.as_str())
                        .or_insert_with(|| root.join(artifact).exists());
                    if !exists {
                        missing.push(artifact.clone());
                    }
                }
            }
        }
    }
    for job in &jobs {
        for error in &job.errors {
            errors.push(format!("{}: {}", job.file_name, error));
        }
    }
    if let Some(manifest_ref) = &manifest {
        let by_id: HashMap<String, &ManifestJob> = manifest_ref
            .jobs
            .iter()
            .map(|entry| (entry.id.clone(), entry))
            .collect();
        for job in &mut jobs {
            if let Some(id) = &job.id {
                if let Some(manifest_job) = by_id.get(id) {
                    job.attempts = manifest_job
                        .attempts
                        .iter()
                        .map(|attempt| AttemptView {
                            n: attempt.n,
                            status: attempt.status.clone(),
                            model: attempt.model.clone(),
                            preset: attempt.preset.clone(),
                            started_at: attempt.started_at.clone(),
                            finished_at: attempt.finished_at.clone(),
                            error_kind: attempt.error_kind.clone(),
                            error_message: attempt.error_message.clone(),
                            artifact_path: attempt.artifact_path.clone(),
                            selected: attempt.selected,
                            in_trash: attempt.in_trash,
                            estimated_cost_usd: attempt.estimated_cost_usd,
                            retry_count: attempt.retry_count,
                            batch_name: attempt.batch_name.clone(),
                            batch_request_index: attempt.batch_request_index,
                            artifact_exists: attempt
                                .artifact_path
                                .as_deref()
                                .and_then(|artifact| artifact_exists_cache.get(artifact).copied())
                                .unwrap_or(false),
                        })
                        .collect();
                    job.status = match manifest_job.attempts.last() {
                        Some(attempt) => match attempt.status.as_str() {
                            "succeeded" => {
                                let exists = attempt
                                    .artifact_path
                                    .as_deref()
                                    .and_then(|artifact| artifact_exists_cache.get(artifact).copied())
                                    .unwrap_or(false);
                                if exists {
                                    "succeeded".to_string()
                                } else {
                                    "missing".to_string()
                                }
                            }
                            "queued" | "running" | "retrying" => "interrupted".to_string(),
                            other => other.to_string(),
                        },
                        None => "pending".to_string(),
                    };
                }
            }
        }
    }
    Ok(SessionView {
        path: session_path.to_string(),
        manifest,
        jobs,
        errors,
        missing,
    })
}

pub fn create_session(
    parent: &str,
    title: &str,
    cost_cap_usd: Option<f64>,
    chat_model: Option<String>,
    image_model: Option<String>,
    preset: Option<String>,
    mode: Option<String>,
) -> Result<SessionView, String> {
    let parent_path = PathBuf::from(parent);
    if !parent_path.is_dir() {
        return Err(format!("상위 폴더가 없습니다: {parent}"));
    }
    let preset_value = preset.filter(|value| !value.trim().is_empty()).unwrap_or_else(|| DEFAULT_PRESET.to_string());
    if !valid_preset(&preset_value) {
        return Err(format!("지원하지 않는 preset입니다: {preset_value}"));
    }
    let mode_value = mode.filter(|value| !value.trim().is_empty()).unwrap_or_else(|| DEFAULT_MODE.to_string());
    if mode_value != "parallel" && mode_value != "batch" {
        return Err(format!("지원하지 않는 실행 방식입니다: {mode_value}"));
    }
    let chat_model_value = chat_model.filter(|value| !value.trim().is_empty()).unwrap_or_else(|| DEFAULT_CHAT_MODEL.to_string());
    let image_model_value = image_model.filter(|value| !value.trim().is_empty()).unwrap_or_else(|| DEFAULT_IMAGE_MODEL.to_string());
    let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S");
    let base = format!("{stamp}_{}", slugify(title));
    let mut folder_name = base.clone();
    let mut suffix = 2u32;
    while parent_path.join(&folder_name).exists() {
        folder_name = format!("{base}-{suffix}");
        suffix += 1;
    }
    let root = parent_path.join(&folder_name);
    for sub in ["jobs", "images", "trash", "thumbs"] {
        std::fs::create_dir_all(root.join(sub))
            .map_err(|e| format!("세션 폴더 생성 실패({sub}): {e}"))?;
    }
    let manifest = Manifest {
        version: 1,
        session: SessionInfo {
            title: title.to_string(),
            created_at: chrono::Utc::now().to_rfc3339(),
            cost_cap_usd,
            chat_model: chat_model_value,
            image_model: image_model_value,
            preset: preset_value,
            mode: mode_value,
            concurrency: DEFAULT_CONCURRENCY,
        },
        jobs: Vec::new(),
        total_estimated_cost_usd: 0.0,
    };
    write_manifest(&root, &manifest)?;
    load_session(&root.to_string_lossy())
}

fn format_id(number: u64) -> String {
    if number < 1000 {
        format!("{number:03}")
    } else {
        number.to_string()
    }
}

fn next_number(manifest: &Manifest, jobs: &[JobView]) -> u64 {
    let mut max = 0u64;
    for job in &manifest.jobs {
        if let Ok(number) = job.id.parse::<u64>() {
            max = max.max(number);
        }
    }
    for job in jobs {
        if let Some(id) = &job.id {
            if let Ok(number) = id.parse::<u64>() {
                max = max.max(number);
            }
        }
    }
    max + 1
}

fn strip_numbering(text: &str) -> String {
    let mut value = text.trim().to_string();
    for prefix in ["- ", "* "] {
        if let Some(rest) = value.strip_prefix(prefix) {
            value = rest.trim().to_string();
        }
    }
    let digits: usize = value.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 {
        let rest = &value[digits..];
        if let Some(stripped) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            value = stripped.trim().to_string();
        }
    }
    value.trim_matches('"').trim().to_string()
}

fn render_job_file(job: &JobView) -> String {
    let parent = job.parent_job.clone().unwrap_or_else(|| "null".to_string());
    let version = job.version.unwrap_or(1);
    let prompt = single_line(&job.prompt);
    let prompt_ko = single_line(&job.prompt_ko);
    let mut out = format!(
        "---\nid: {}\nprompt: {}\n",
        job.id.clone().unwrap_or_default(),
        prompt
    );
    if !prompt_ko.is_empty() {
        out.push_str(&format!("prompt_ko: {}\n", prompt_ko));
    }
    out.push_str(&format!(
        "preset: {}\noutput: {}\nparent_job: {}\nversion: {}\n---\n",
        job.preset, job.output, parent, version
    ));
    if !job.body.trim().is_empty() {
        out.push_str(&job.body);
        out.push('\n');
    }
    out
}
pub async fn generate_bundle(
    session_path: &str,
    request: &str,
    common_style: &str,
    count: u32,
    preset: &str,
    chat_model: Option<String>,
) -> Result<Vec<String>, String> {
    if !valid_preset(preset) {
        return Err(format!("지원하지 않는 preset입니다: {preset}"));
    }
    if count == 0 || count > 50 {
        return Err(format!("생성 개수는 1~50이어야 합니다: {count}"));
    }
    let root = PathBuf::from(session_path);
    let (manifest_initial, manifest_errors) = read_manifest(&root);
    let default_chat_model = match manifest_initial {
        Some(manifest) => manifest.session.chat_model,
        None => return Err(manifest_errors.join("; ")),
    };
    let model = chat_model
        .filter(|m| !m.trim().is_empty())
        .unwrap_or(default_chat_model);
    let mut existing_prompts: HashSet<String> = HashSet::new();
    for job in load_job_files(&root) {
        let normalized = normalize_prompt(&job.prompt);
        if !normalized.is_empty() {
            existing_prompts.insert(normalized);
        }
    }
    let style = common_style.trim();
    let instruction = format!(
        "Create exactly {count} distinct English image prompts for this request: {request}. Include this common style in every prompt: {style}. Vary the prompts along different axes: subject detail, composition, viewpoint, background, mood and lighting, color palette. Each en prompt must be one single English sentence, self-contained, with no numbering and no explanation. For every en prompt, provide ko with a Korean description of exactly the same image, element-aligned in the same order. Return only a JSON array of objects with fields en and ko."
    );
    let mut last_reasons = String::new();
    let mut accepted: Vec<(String, String)> = Vec::new();
    for _attempt in 1..=3 {
        let raw = crate::google::chat_json_array(&model, &instruction).await?;
        let cleaned: Vec<(String, String)> = raw
            .iter()
            .map(|item| {
                let en = single_line(&strip_numbering(item.get("en").and_then(|v| v.as_str()).unwrap_or("")));
                let ko = single_line(item.get("ko").and_then(|v| v.as_str()).unwrap_or(""));
                (en, ko)
            })
            .collect();
        let mut reasons = Vec::new();
        if cleaned.len() != count as usize {
            reasons.push(format!("응답 개수가 부족합니다: {}개", cleaned.len()));
        }
        let mut seen: HashSet<String> = HashSet::new();
        for (en_prompt, _ko_prompt) in &cleaned {
            if en_prompt.trim().is_empty() {
                reasons.push("빈 프롬프트가 포함됐습니다".to_string());
                continue;
            }
            let normalized = normalize_prompt(en_prompt);
            if !seen.insert(normalized.clone()) {
                reasons.push(format!("번들 안에 중복 프롬프트: {en_prompt}"));
            }
            if existing_prompts.contains(&normalized) {
                reasons.push(format!("기존 Job과 중복 프롬프트: {en_prompt}"));
            }
        }
        if reasons.is_empty() {
            accepted = cleaned;
            break;
        }
        last_reasons = reasons.join("; ");
    }
    if accepted.is_empty() {
        return Err(format!(
            "중복 또는 개수 오류로 번들 생성을 차단했습니다: {last_reasons}"
        ));
    }
    update_manifest(&root, |manifest| {
        let jobs_now = load_job_files(&root);
        let mut next = next_number(manifest, &jobs_now);
        let mut created = Vec::new();
        for (prompt, prompt_ko) in accepted {
            let id = format_id(next);
            next += 1;
            let job = JobView {
                id: Some(id.clone()),
                prompt: prompt.clone(),
                prompt_ko: if prompt_ko.is_empty() {
                    single_line(request)
                } else {
                    prompt_ko
                },
                preset: preset.to_string(),
                output: id.clone(),
                parent_job: None,
                version: Some(1),
                body: String::new(),
                file_name: format!("{id}.md"),
                errors: Vec::new(),
                status: "pending".to_string(),
                attempts: Vec::new(),
            };
            let file_path = root.join("jobs").join(format!("{id}.md"));
            std::fs::write(&file_path, render_job_file(&job))
                .map_err(|e| format!("Job 파일 저장 실패({id}): {e}"))?;
            manifest.jobs.push(ManifestJob {
                id: id.clone(),
                output: id.clone(),
                parent_job: None,
                version: 1,
                attempts: Vec::new(),
            });
            created.push(format!("{id}: {prompt}"));
        }
        Ok((created, true))
    })
}

#[derive(Serialize)]
pub struct ThumbView {
    pub job_id: String,
    pub attempt_n: u32,
    pub data_url: String,
}

#[derive(Serialize)]
pub struct ExportResult {
    pub copied: Vec<String>,
    pub skipped: Vec<String>,
}

fn open_manifest(root: &Path) -> Result<Manifest, String> {
    let (manifest, errors) = read_manifest(root);
    manifest.ok_or_else(|| errors.join("; "))
}

fn find_attempt_mut<'a>(
    manifest: &'a mut Manifest,
    job_id: &str,
    attempt_n: u32,
) -> Result<&'a mut AttemptRecord, String> {
    let job = manifest
        .jobs
        .iter_mut()
        .find(|entry| entry.id == job_id)
        .ok_or_else(|| format!("manifest에 Job이 없습니다: {job_id}"))?;
    job.attempts
        .iter_mut()
        .find(|entry| entry.n == attempt_n)
        .ok_or_else(|| format!("Attempt를 찾을 수 없습니다: {job_id} a{attempt_n}"))
}

#[derive(Deserialize, Clone)]
pub struct AdviceTurn {
    pub role: String,
    pub text: String,
}

#[derive(Serialize, Clone)]
pub struct AdviceView {
    pub reply: String,
    pub style: String,
    pub count: u32,
    pub preset: String,
    pub ready: bool,
}

pub async fn chat_advise(
    model: String,
    history: Vec<AdviceTurn>,
    draft: Option<String>,
) -> Result<AdviceView, String> {
    let model_value = model.trim().to_string();
    if model_value.is_empty() {
        return Err("채팅 모델을 선택하세요".to_string());
    }
    if history.iter().all(|turn| turn.text.trim().is_empty()) {
        return Err("대화 내용이 비어 있습니다".to_string());
    }
    let mut transcript = String::new();
    for turn in &history {
        let speaker = match turn.role.as_str() {
            "user" => "사용자",
            "assistant" => "어시스턴트",
            other => other,
        };
        transcript.push_str(&format!("{speaker}: {}\n", turn.text.trim()));
    }
    let draft_text = draft
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "없음".to_string());
    let instruction = format!(
        "You are an assistant helping a user plan a set of images. Conversation:\n{transcript}\nCurrent draft (may be edited by the user): {draft_text}\n\nRules:\n- reply: answer in Korean. Summarize the plan in your own words without repeating the user's request verbatim. If critical information is missing (subject, mood, setting, or purpose), ask only about that missing information and set ready to false. If enough information is available, explain the proposed plan and set ready to true.\n- style: one English common-style phrase to embed in every image prompt. Always give your best-guess draft, even when ready is false.\n- count: integer between 1 and 50, default 3.\n- preset: ratio/resolution such as 16:9/1K. Ratios: 1:1, 2:3, 3:2, 3:4, 4:3, 4:5, 5:4, 9:16, 16:9, 21:9. Resolutions: 1K, 2K, 4K.\n- Follow-up messages modify the existing plan; do not restart with a new topic.\n- Return only a JSON object with fields reply, style, count, preset, ready."
    );
    let value = crate::google::chat_json_object(&model_value, &instruction).await?;
    let reply = value
        .get("reply")
        .and_then(|item| item.as_str())
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
        .unwrap_or_else(|| "계획 초안을 만들었습니다. 아래 내용을 확인하고 수정하세요.".to_string());
    let style = value
        .get("style")
        .and_then(|item| item.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let count = value
        .get("count")
        .and_then(|item| item.as_u64())
        .unwrap_or(3)
        .clamp(1, 50) as u32;
    let preset_raw = value
        .get("preset")
        .and_then(|item| item.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let preset = if valid_preset(&preset_raw) {
        preset_raw
    } else {
        DEFAULT_PRESET.to_string()
    };
    let ready = value.get("ready").and_then(|item| item.as_bool()).unwrap_or(false);
    Ok(AdviceView {
        reply,
        style,
        count,
        preset,
        ready,
    })
}

pub fn set_cost_cap(session_path: &str, cap_usd: Option<f64>) -> Result<(), String> {
    if let Some(value) = cap_usd {
        if !value.is_finite() || value <= 0.0 {
            return Err("비용 상한은 양의 숫자(USD)여야 합니다".to_string());
        }
    }
    let root = PathBuf::from(session_path);
    update_manifest(&root, |manifest| {
        if manifest.session.cost_cap_usd == cap_usd {
            return Ok(((), false));
        }
        manifest.session.cost_cap_usd = cap_usd;
        Ok(((), true))
    })
}

pub async fn translate_missing_prompts(session_path: &str) -> Result<u32, String> {
    let root = PathBuf::from(session_path);
    let (manifest, errors) = read_manifest(&root);
    let manifest = manifest.ok_or_else(|| errors.join("; "))?;
    let model = manifest.session.chat_model.clone();
    let jobs = load_job_files(&root);
    let missing: Vec<JobView> = jobs
        .into_iter()
        .filter(|job| job.prompt_ko.trim().is_empty() && !job.prompt.trim().is_empty() && job.errors.is_empty())
        .collect();
    let mut translated = 0u32;
    for chunk in missing.chunks(10) {
        let mut lines = String::new();
        for job in chunk {
            lines.push_str(&format!("{}: {}\n", job.id.clone().unwrap_or_default(), job.prompt));
        }
        let instruction = format!(
            "Translate each English image prompt below into a Korean description of the same image. Return only a JSON array of objects with fields id and ko, one object per input line, in the same order and with the same ids.\nInput:\n{lines}"
        );
        let items = crate::google::chat_json_array(&model, &instruction).await?;
        let mut by_id: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        for item in &items {
            let id = item.get("id").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let ko = single_line(item.get("ko").and_then(|v| v.as_str()).unwrap_or(""));
            if !id.is_empty() && !ko.is_empty() {
                by_id.insert(id, ko);
            }
        }
        for job in chunk {
            let Some(id) = job.id.clone() else { continue };
            let Some(ko) = by_id.get(&id) else { continue };
            let mut updated = job.clone();
            updated.prompt_ko = ko.clone();
            let file_path = root.join("jobs").join(&updated.file_name);
            std::fs::write(&file_path, render_job_file(&updated))
                .map_err(|e| format!("한글 설명 저장 실패({id}): {e}"))?;
            translated += 1;
        }
    }
    Ok(translated)
}

pub fn open_in_explorer(session_path: &str, rel: Option<String>) -> Result<(), String> {
    let root = PathBuf::from(session_path);
    let root_canon = std::fs::canonicalize(&root)
        .map_err(|e| format!("프로젝트 폴더를 찾을 수 없습니다: {e}"))?;
    let target = match rel {
        Some(value) if !value.trim().is_empty() => {
            let candidate = root.join(&value);
            let canon = std::fs::canonicalize(&candidate)
                .map_err(|e| format!("파일을 찾을 수 없습니다: {e}"))?;
            if !canon.starts_with(&root_canon) {
                return Err("현재 프로젝트 폴더 밖의 파일은 열 수 없습니다".to_string());
            }
            canon
        }
        _ => root_canon.clone(),
    };
    let mut command = std::process::Command::new("explorer.exe");
    if target.is_file() {
        command.arg(format!("/select,{}", target.display()));
    } else {
        command.arg(target.as_os_str());
    }
    command.spawn().map_err(|e| format!("탐색기 열기 실패: {e}"))?;
    Ok(())
}

pub fn delete_project(session_path: &str) -> Result<(), String> {
    let root = PathBuf::from(session_path);
    let root_canon = std::fs::canonicalize(&root)
        .map_err(|e| format!("프로젝트 폴더를 찾을 수 없습니다: {e}"))?;
    {
        let lock = session_manifest_lock(&root_canon);
        let _guard = lock.write().unwrap_or_else(|e| e.into_inner());
        if !root_canon.is_dir() {
            return Err("프로젝트 폴더가 아닙니다".to_string());
        }
        if !root_canon.join("manifest.json").is_file() {
            return Err("프로젝트 폴더가 아닙니다 (manifest.json 없음)".to_string());
        }
        let (manifest, errors) = read_manifest_unlocked(&root_canon);
        if manifest.is_none() {
            return Err(format!("프로젝트 설정을 읽을 수 없습니다: {}", errors.join("; ")));
        }
        if !root_canon.join("jobs").is_dir() {
            return Err("프로젝트 폴더가 아닙니다 (jobs 폴더 없음)".to_string());
        }
        std::fs::remove_dir_all(&root_canon)
            .map_err(|e| format!("프로젝트 폴더 삭제 실패: {e}"))?;
    }
    remove_session_manifest_lock(&root_canon);
    Ok(())
}

pub fn list_thumbnails(session_path: &str) -> Result<Vec<ThumbView>, String> {
    let root = PathBuf::from(session_path);
    if !root.is_dir() {
        return Err(format!("세션 폴더가 없습니다: {session_path}"));
    }
    let manifest = open_manifest(&root)?;
    let thumbs_dir = root.join("thumbs");
    std::fs::create_dir_all(&thumbs_dir).map_err(|e| format!("thumbs 폴더 생성 실패: {e}"))?;
    let mut out: Vec<ThumbView> = Vec::new();
    for job in &manifest.jobs {
        for attempt in &job.attempts {
            if attempt.status != "succeeded" {
                continue;
            }
            let relative = match &attempt.artifact_path {
                Some(relative) => relative.clone(),
                None => continue,
            };
            let source = root.join(&relative);
            if !source.exists() {
                continue;
            }
            let thumb_path = thumbs_dir.join(format!("{}-a{}.jpg", job.output, attempt.n));
            if !thumb_path.exists() {
                match image::open(&source) {
                    Ok(decoded) => {
                        let resized = decoded.thumbnail(320, 320);
                        if resized.save_with_format(&thumb_path, image::ImageFormat::Jpeg).is_err() {
                            continue;
                        }
                    }
                    Err(_) => continue,
                }
            }
            if let Ok(bytes) = std::fs::read(&thumb_path) {
                out.push(ThumbView {
                    job_id: job.id.clone(),
                    attempt_n: attempt.n,
                    data_url: format!("data:image/jpeg;base64,{}", STANDARD.encode(bytes)),
                });
            }
        }
    }
    Ok(out)
}

pub fn load_artifact(session_path: &str, rel: &str) -> Result<String, String> {
    let root = PathBuf::from(session_path);
    if rel.contains("..") || !(rel.starts_with("images/") || rel.starts_with("trash/")) {
        return Err(format!("허용하지 않는 경로입니다: {rel}"));
    }
    let root_canonical = std::fs::canonicalize(&root).map_err(|e| format!("세션 폴더를 찾을 수 없습니다: {e}"))?;
    let target = std::fs::canonicalize(root.join(rel)).map_err(|e| format!("파일을 찾을 수 없습니다({rel}): {e}"))?;
    if !target.starts_with(&root_canonical) {
        return Err(format!("허용하지 않는 경로입니다: {rel}"));
    }
    let bytes = std::fs::read(&target).map_err(|e| format!("파일 읽기 실패({rel}): {e}"))?;
    let mime = match rel.rsplit('.').next().unwrap_or("").to_lowercase().as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => "application/octet-stream",
    };
    Ok(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
}

pub fn set_attempt_selected(session_path: &str, job_id: &str, attempt_n: u32, selected: bool) -> Result<(), String> {
    let root = PathBuf::from(session_path);
    update_manifest(&root, |manifest| {
        let attempt = find_attempt_mut(manifest, job_id, attempt_n)?;
        attempt.selected = selected;
        Ok(((), true))
    })
}

fn move_attempt_file(root: &Path, attempt: &AttemptRecord, dest_dir: &str) -> Result<String, String> {
    let relative = attempt
        .artifact_path
        .clone()
        .ok_or_else(|| "Artifact 경로가 없습니다".to_string())?;
    let source = root.join(&relative);
    if !source.exists() {
        return Err(format!("파일이 없습니다: {relative}"));
    }
    let file_name = Path::new(&relative)
        .file_name()
        .ok_or_else(|| format!("잘못된 Artifact 경로입니다: {relative}"))?
        .to_string_lossy()
        .to_string();
    let dest_dir_path = root.join(dest_dir);
    std::fs::create_dir_all(&dest_dir_path).map_err(|e| format!("폴더 생성 실패({dest_dir}): {e}"))?;
    let dest_relative = format!("{dest_dir}/{file_name}");
    let dest = root.join(&dest_relative);
    if dest.exists() {
        return Err(format!("이미 존재하는 파일입니다: {dest_relative}"));
    }
    std::fs::rename(&source, &dest).map_err(|e| format!("파일 이동 실패({relative} -> {dest_relative}): {e}"))?;
    Ok(dest_relative)
}

pub fn trash_attempt(session_path: &str, job_id: &str, attempt_n: u32) -> Result<(), String> {
    let root = PathBuf::from(session_path);
    update_manifest(&root, |manifest| {
        let dest_relative = {
            let attempt = find_attempt_mut(manifest, job_id, attempt_n)?;
            if attempt.in_trash {
                return Err("이미 휴지통에 있습니다".to_string());
            }
            move_attempt_file(&root, attempt, "trash")?
        };
        let attempt = find_attempt_mut(manifest, job_id, attempt_n)?;
        attempt.artifact_path = Some(dest_relative);
        attempt.in_trash = true;
        attempt.selected = false;
        Ok(((), true))
    })
}

pub fn restore_attempt(session_path: &str, job_id: &str, attempt_n: u32) -> Result<(), String> {
    let root = PathBuf::from(session_path);
    update_manifest(&root, |manifest| {
        let dest_relative = {
            let attempt = find_attempt_mut(manifest, job_id, attempt_n)?;
            if !attempt.in_trash {
                return Err("휴지통에 있는 항목만 복구할 수 있습니다".to_string());
            }
            move_attempt_file(&root, attempt, "images")?
        };
        let attempt = find_attempt_mut(manifest, job_id, attempt_n)?;
        attempt.artifact_path = Some(dest_relative);
        attempt.in_trash = false;
        Ok(((), true))
    })
}

pub fn delete_attempt_permanent(session_path: &str, job_id: &str, attempt_n: u32) -> Result<(), String> {
    let root = PathBuf::from(session_path);
    update_manifest(&root, |manifest| {
        let relative = find_attempt_mut(manifest, job_id, attempt_n)?.artifact_path.clone();
        if let Some(relative) = relative {
            let target = root.join(&relative);
            if target.exists() {
                std::fs::remove_file(&target).map_err(|e| format!("파일 삭제 실패({relative}): {e}"))?;
            }
        }
        let job = manifest
            .jobs
            .iter_mut()
            .find(|entry| entry.id == job_id)
            .ok_or_else(|| format!("manifest에 Job이 없습니다: {job_id}"))?;
        job.attempts.retain(|entry| entry.n != attempt_n);
        Ok(((), true))
    })
}

pub fn regenerate_job(
    session_path: &str,
    job_id: &str,
    prompt: &str,
    preset: &str,
    prompt_ko: Option<String>,
) -> Result<JobView, String> {
    if !valid_preset(preset) {
        return Err(format!("지원하지 않는 preset입니다: {preset}"));
    }
    let new_prompt = single_line(prompt);
    if new_prompt.is_empty() {
        return Err("prompt가 비어 있습니다".to_string());
    }
    let root = PathBuf::from(session_path);
    let (id, file_path) = {
        let lock = session_manifest_lock(&root);
        let _guard = lock.write().unwrap_or_else(|e| e.into_inner());
        let jobs_now = load_job_files(&root);
        let source = jobs_now
            .iter()
            .find(|job| job.id.as_deref() == Some(job_id))
            .ok_or_else(|| format!("원본 Job을 찾을 수 없습니다: {job_id}"))?
            .clone();
        if !source.errors.is_empty() {
            return Err(format!("원본 Job 명세가 잘못되었습니다: {}", source.errors.join("; ")));
        }
        let normalized_new = normalize_prompt(&new_prompt);
        for job in &jobs_now {
            if normalize_prompt(&job.prompt) == normalized_new && !normalized_new.is_empty() {
                return Err(format!(
                    "정규화 prompt가 중복입니다 (먼저 선언: {})",
                    job.id.clone().unwrap_or_else(|| job.file_name.clone())
                ));
            }
        }
        let mut manifest = open_manifest_unlocked(&root)?;
        let next = next_number(&manifest, &jobs_now);
        let id = format_id(next);
        let version = (source.version.unwrap_or(1) + 1) as u32;
        let job = JobView {
            id: Some(id.clone()),
            prompt: new_prompt,
            prompt_ko: prompt_ko
                .map(|value| single_line(&value))
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| source.prompt_ko.clone()),
            preset: preset.to_string(),
            output: id.clone(),
            parent_job: Some(job_id.to_string()),
            version: Some(i64::from(version)),
            body: String::new(),
            file_name: format!("{id}.md"),
            errors: Vec::new(),
            status: "pending".to_string(),
            attempts: Vec::new(),
        };
        let file_path = root.join("jobs").join(format!("{id}.md"));
        std::fs::write(&file_path, render_job_file(&job)).map_err(|e| format!("Job 파일 저장 실패({id}): {e}"))?;
        manifest.jobs.push(ManifestJob {
            id: id.clone(),
            output: id.clone(),
            parent_job: Some(job_id.to_string()),
            version,
            attempts: Vec::new(),
        });
        write_manifest_unlocked(&root, &manifest)?;
        (id, file_path)
    };
    // 전체 세션 재스캔 대신 방금 저장한 단일 Job 파일만 읽어 검증·반환함
    let file_name = format!("{id}.md");
    let saved_text = std::fs::read_to_string(&file_path)
        .map_err(|e| format!("생성한 Job을 다시 읽지 못했습니다({id}): {e}"))?;
    let created = parse_job_text(&saved_text, &file_name);
    if created.id.as_deref() != Some(id.as_str()) {
        return Err(format!("생성한 Job을 다시 읽지 못했습니다: {id}"));
    }
    Ok(created)
}

pub fn export_selected(session_path: &str, dest_dir: &str) -> Result<ExportResult, String> {
    let root = PathBuf::from(session_path);
    let dest = PathBuf::from(dest_dir);
    if !dest.is_dir() {
        return Err(format!("내보내기 폴더가 없습니다: {dest_dir}"));
    }
    let manifest = open_manifest(&root)?;
    let mut copied: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    for job in &manifest.jobs {
        for attempt in &job.attempts {
            if !attempt.selected || attempt.in_trash || attempt.status != "succeeded" {
                continue;
            }
            let label = format!("{}-a{}", job.id, attempt.n);
            let relative = match &attempt.artifact_path {
                Some(relative) => relative.clone(),
                None => {
                    skipped.push(label);
                    continue;
                }
            };
            let file_name = Path::new(&relative)
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| label.clone());
            let source = root.join(&relative);
            let target = dest.join(&file_name);
            if !source.exists() || target.exists() {
                skipped.push(file_name);
                continue;
            }
            match std::fs::copy(&source, &target) {
                Ok(_) => copied.push(file_name),
                Err(_) => skipped.push(file_name),
            }
        }
    }
    Ok(ExportResult { copied, skipped })
}

#[derive(Serialize)]
pub struct SessionSummary {
    pub path: String,
    pub title: String,
    pub updated_at: String,
    pub job_count: usize,
    pub status: String,
}

pub fn list_session_summaries(paths: Vec<String>) -> Vec<SessionSummary> {
    paths
        .iter()
        .map(|path| {
            let root = PathBuf::from(path);
            let folder_name = root
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| path.clone());
            if !root.is_dir() {
                return SessionSummary {
                    path: path.clone(),
                    title: folder_name,
                    updated_at: String::new(),
                    job_count: 0,
                    status: "없음".to_string(),
                };
            }
            let (manifest, _errors) = read_manifest(&root);
            match manifest {
                Some(manifest) => {
                    let updated_at = std::fs::metadata(root.join("manifest.json"))
                        .and_then(|metadata| metadata.modified())
                        .map(|modified| {
                            let datetime: chrono::DateTime<chrono::Utc> = modified.into();
                            datetime.format("%Y-%m-%d %H:%M").to_string()
                        })
                        .unwrap_or_default();
                    SessionSummary {
                        path: path.clone(),
                        title: if manifest.session.title.is_empty() {
                            folder_name
                        } else {
                            manifest.session.title.clone()
                        },
                        updated_at,
                        job_count: manifest.jobs.len(),
                        status: "정상".to_string(),
                    }
                }
                None => SessionSummary {
                    path: path.clone(),
                    title: folder_name,
                    updated_at: String::new(),
                    job_count: 0,
                    status: "오류".to_string(),
                },
            }
        })
        .collect()
}

#[derive(Serialize, Clone)]
pub struct SaveEditResult {
    pub job: JobView,
    pub warning: Option<String>,
}

pub async fn save_job_edit(
    session_path: &str,
    id: &str,
    prompt_ko: &str,
    preset: &str,
    chat_model: Option<String>,
) -> Result<SaveEditResult, String> {
    if !valid_preset(preset) {
        return Err(format!("지원하지 않는 preset입니다: {preset}"));
    }
    let new_ko = single_line(prompt_ko);
    if new_ko.is_empty() {
        return Err("한글 설명이 비어 있습니다".to_string());
    }
    let root = PathBuf::from(session_path);
    let mut jobs = load_job_files(&root);
    let target_index = jobs
        .iter()
        .position(|job| job.id.as_deref() == Some(id))
        .ok_or_else(|| format!("Job을 찾을 수 없습니다: {id}"))?;
    let old_en = jobs[target_index].prompt.clone();
    let old_ko = jobs[target_index].prompt_ko.clone();
    let ko_changed = new_ko != old_ko && !(old_ko.is_empty() && new_ko == single_line(&old_en));
    let mut final_en = old_en.clone();
    let mut warning: Option<String> = None;
    if ko_changed {
        let model = chat_model
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| {
                read_manifest(&root)
                    .0
                    .map(|manifest| manifest.session.chat_model)
                    .unwrap_or_else(|| DEFAULT_CHAT_MODEL.to_string())
            });
        let instruction = format!(
            "Translate this Korean image description into one self-contained English image prompt sentence. Keep every detail. Return only a JSON array of strings with exactly one string.\nKorean: {new_ko}"
        );
        match crate::google::chat_string_array(model.trim(), &instruction).await {
            Ok(items) => {
                if let Some(first) = items.first().map(|item| single_line(&strip_numbering(item))) {
                    if !first.is_empty() {
                        final_en = first;
                    } else {
                        warning = Some("한글 설명은 저장됐지만 영문 번역 결과가 비어 있어 기존 영문을 유지합니다".to_string());
                    }
                } else {
                    warning = Some("한글 설명은 저장됐지만 영문 번역 결과가 없어 기존 영문을 유지합니다".to_string());
                }
            }
            Err(error) => {
                warning = Some(format!("한글 설명은 저장됐지만 영문 번역에 실패해 기존 영문을 유지합니다: {error}"));
            }
        }
    }
    let normalized_new = normalize_prompt(&final_en);
    for (index, job) in jobs.iter().enumerate() {
        if index != target_index && normalize_prompt(&job.prompt) == normalized_new {
            return Err(format!(
                "정규화 prompt가 중복입니다 (먼저 선언: {})",
                job.id.clone().unwrap_or_else(|| job.file_name.clone())
            ));
        }
    }
    let target = &mut jobs[target_index];
    target.prompt = final_en;
    if ko_changed {
        target.prompt_ko = new_ko;
    }
    target.preset = preset.to_string();
    let rendered = render_job_file(target);
    let file_path = root.join("jobs").join(&target.file_name);
    std::fs::write(&file_path, rendered).map_err(|e| format!("Job 파일 저장 실패: {e}"))?;
    let updated = parse_job_text(
        &std::fs::read_to_string(&file_path).map_err(|e| format!("저장 후 읽기 실패: {e}"))?,
        &target.file_name.clone(),
    );
    Ok(SaveEditResult {
        job: updated,
        warning,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    #[test]
    fn same_cost_cap_does_not_rewrite_manifest() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let parent = std::env::temp_dir().join(format!(
            "imggen-dev030-cap-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir_all(&parent).expect("create temp parent");
        let view = create_session(
            &parent.to_string_lossy(),
            "dev030-cap-noop",
            Some(0.5),
            None,
            None,
            None,
            None,
        )
        .expect("create session");
        let manifest_path = PathBuf::from(&view.path).join("manifest.json");
        let before_bytes = std::fs::read(&manifest_path).expect("read manifest before");
        let before_modified = std::fs::metadata(&manifest_path)
            .expect("metadata before")
            .modified()
            .expect("modified before");

        std::thread::sleep(Duration::from_millis(100));
        set_cost_cap(&view.path, Some(0.5)).expect("set unchanged cap");
        let same_modified = std::fs::metadata(&manifest_path)
            .expect("metadata after")
            .modified()
            .expect("modified after");
        assert_eq!(
            before_modified, same_modified,
            "같은 상한을 설정할 때 manifest를 다시 쓰지 않아야 함"
        );
        assert_eq!(
            before_bytes,
            std::fs::read(&manifest_path).expect("read manifest after")
        );

        set_cost_cap(&view.path, Some(0.75)).expect("set changed cap");
        let updated: Manifest = serde_json::from_slice(
            &std::fs::read(&manifest_path).expect("read updated manifest"),
        )
        .expect("parse updated manifest");
        assert_eq!(updated.session.cost_cap_usd, Some(0.75));
        assert!(set_cost_cap(&view.path, Some(0.0)).is_err());
        assert!(set_cost_cap(&view.path, Some(f64::NAN)).is_err());

        std::fs::remove_dir_all(&parent).ok();
    }

    fn temp_parent(prefix: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let parent = std::env::temp_dir().join(format!(
            "imggen-{prefix}-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir_all(&parent).expect("create temp parent");
        parent
    }

    fn write_sample_job(root: &Path, id: &str, prompt: &str, prompt_ko: &str) {
        let content = format!(
            "---\nid: {id}\nprompt: {prompt}\nprompt_ko: {prompt_ko}\npreset: 1:1/1K\noutput: {id}\nparent_job: null\nversion: 1\n---\n"
        );
        std::fs::write(root.join("jobs").join(format!("{id}.md")), content).expect("write job md");
    }

    #[test]
    fn load_session_artifact_exists_and_missing_equivalence() {
        let parent = temp_parent("dev031-load");
        let view = create_session(&parent.to_string_lossy(), "dev031-load", None, None, None, None, None)
            .expect("create session");
        let root = PathBuf::from(&view.path);

        write_sample_job(&root, "001", "A sunlit glass vase on oak table.", "오크 탁자 위 유리 꽃병");
        write_sample_job(&root, "002", "A paper crane beside rain window.", "비 오는 창가 종이학");
        write_sample_job(&root, "003", "A lantern over quiet wooden pier.", "고요한 나무 부두 위 등불");
        write_sample_job(&root, "004", "A ceramic mug in soft morning light.", "아침 빛 속 도자기 컵");

        std::fs::write(root.join("images").join("001-a1.png"), b"png-bytes").expect("write existing artifact");

        let mut manifest = open_manifest(&root).expect("open manifest");
        manifest.jobs = vec![
            ManifestJob {
                id: "001".to_string(),
                output: "001".to_string(),
                parent_job: None,
                version: 1,
                attempts: vec![
                    AttemptRecord {
                        n: 1,
                        status: "succeeded".to_string(),
                        artifact_path: Some("images/001-a1.png".to_string()),
                        ..Default::default()
                    },
                    AttemptRecord {
                        n: 2,
                        status: "succeeded".to_string(),
                        artifact_path: Some("images/001-a1.png".to_string()),
                        ..Default::default()
                    },
                ],
            },
            ManifestJob {
                id: "002".to_string(),
                output: "002".to_string(),
                parent_job: None,
                version: 1,
                attempts: vec![
                    AttemptRecord {
                        n: 1,
                        status: "succeeded".to_string(),
                        artifact_path: Some("images/002-missing.png".to_string()),
                        ..Default::default()
                    },
                    AttemptRecord {
                        n: 2,
                        status: "succeeded".to_string(),
                        artifact_path: Some("images/002-missing.png".to_string()),
                        ..Default::default()
                    },
                ],
            },
            ManifestJob {
                id: "003".to_string(),
                output: "003".to_string(),
                parent_job: None,
                version: 1,
                attempts: vec![AttemptRecord {
                    n: 1,
                    status: "succeeded".to_string(),
                    artifact_path: None,
                    ..Default::default()
                }],
            },
            ManifestJob {
                id: "004".to_string(),
                output: "004".to_string(),
                parent_job: None,
                version: 1,
                attempts: vec![AttemptRecord {
                    n: 1,
                    status: "running".to_string(),
                    artifact_path: None,
                    ..Default::default()
                }],
            },
        ];
        write_manifest(&root, &manifest).expect("write manifest");

        let loaded = load_session(&view.path).expect("load session");
        // 동일 누락 경로를 가리키는 시도 2건이 기존과 동일하게 2회 기록되어야 함
        assert_eq!(
            loaded.missing,
            vec!["images/002-missing.png".to_string(), "images/002-missing.png".to_string()]
        );

        let by_id: HashMap<&str, &JobView> = loaded
            .jobs
            .iter()
            .filter_map(|j| j.id.as_deref().map(|id| (id, j)))
            .collect();

        assert_eq!(by_id["001"].status, "succeeded");
        assert!(by_id["001"].attempts.iter().all(|a| a.artifact_exists));

        assert_eq!(by_id["002"].status, "missing");
        assert!(by_id["002"].attempts.iter().all(|a| !a.artifact_exists));

        assert_eq!(by_id["003"].status, "missing");
        assert!(!by_id["003"].attempts[0].artifact_exists);

        assert_eq!(by_id["004"].status, "interrupted");
        assert!(!by_id["004"].attempts[0].artifact_exists);

        std::fs::remove_dir_all(&parent).ok();
    }

    #[test]
    fn regenerate_job_matches_load_session_view() {
        let parent = temp_parent("dev031-regen");
        let view = create_session(&parent.to_string_lossy(), "dev031-regen", None, None, None, None, None)
            .expect("create session");
        let root = PathBuf::from(&view.path);

        write_sample_job(&root, "001", "A quiet cedar cabin in snow.", "눈 속 고요한 삼나무 오두막");
        let mut manifest = open_manifest(&root).expect("open manifest");
        manifest.jobs.push(ManifestJob {
            id: "001".to_string(),
            output: "001".to_string(),
            parent_job: None,
            version: 1,
            attempts: Vec::new(),
        });
        write_manifest(&root, &manifest).expect("write manifest");

        let created = regenerate_job(
            &view.path,
            "001",
            "\"A warm cedar cabin glowing at dusk.\"",
            "16:9/2K",
            Some("해 질 녘 불빛이 새는 삼나무 오두막".to_string()),
        )
        .expect("regenerate job");

        let reloaded = load_session(&view.path).expect("reload session");
        let from_session = reloaded
            .jobs
            .iter()
            .find(|entry| entry.id == created.id)
            .expect("regenerated job in load_session");

        assert_eq!(created.id, from_session.id);
        assert_eq!(created.id.as_deref(), Some("002"));
        assert_eq!(created.prompt, from_session.prompt);
        assert_eq!(created.prompt_ko, from_session.prompt_ko);
        assert_eq!(created.preset, from_session.preset);
        assert_eq!(created.output, from_session.output);
        assert_eq!(created.parent_job, from_session.parent_job);
        assert_eq!(created.parent_job.as_deref(), Some("001"));
        assert_eq!(created.version, from_session.version);
        assert_eq!(created.version, Some(2));
        assert_eq!(created.body, from_session.body);
        assert_eq!(created.file_name, from_session.file_name);
        assert_eq!(created.errors, from_session.errors);
        assert_eq!(created.status, from_session.status);
        assert_eq!(created.attempts.len(), from_session.attempts.len());

        // 중복 프롬프트 및 없는 원본 Job 거부 계약 확인
        assert!(regenerate_job(&view.path, "001", "A quiet cedar cabin in snow.", "1:1/1K", None).is_err());
        assert!(regenerate_job(&view.path, "999", "Another brand new prompt.", "1:1/1K", None).is_err());

        std::fs::remove_dir_all(&parent).ok();
    }

    #[test]
    fn concurrent_manifest_writers_preserve_all_updates_and_leave_no_tmp() {
        let parent = temp_parent("dev032-lock");
        let view = create_session(&parent.to_string_lossy(), "dev032-lock", None, None, None, None, None)
            .expect("create session");
        let root = PathBuf::from(&view.path);

        let mut manifest = open_manifest(&root).expect("open manifest");
        for idx in 1..=24u32 {
            let id = format!("{idx:03}");
            manifest.jobs.push(ManifestJob {
                id: id.clone(),
                output: id,
                parent_job: None,
                version: 1,
                attempts: vec![AttemptRecord {
                    n: 1,
                    status: if idx <= 12 { "succeeded".to_string() } else { "running".to_string() },
                    selected: false,
                    ..Default::default()
                }],
            });
        }
        write_manifest(&root, &manifest).expect("seed manifest");

        let barrier = Arc::new(std::sync::Barrier::new(6));
        let mut handles = Vec::new();
        // 스레드 0~2: 001..012에 set_attempt_selected 동시 호출
        for worker in 0..3u32 {
            let path = view.path.clone();
            let b = barrier.clone();
            handles.push(std::thread::spawn(move || {
                b.wait();
                for offset in 0..4u32 {
                    let id = format!("{:03}", worker * 4 + offset + 1);
                    set_attempt_selected(&path, &id, 1, true).expect("set selected");
                }
            }));
        }
        // 스레드 3~5: 013..024에 update_manifest 동시 호출 (실행 완료 기록 시뮬레이션)
        for worker in 0..3u32 {
            let root_clone = root.clone();
            let b = barrier.clone();
            handles.push(std::thread::spawn(move || {
                b.wait();
                for offset in 0..4u32 {
                    let id = format!("{:03}", 12 + worker * 4 + offset + 1);
                    update_manifest(&root_clone, |m| {
                        let job = m.jobs.iter_mut().find(|entry| entry.id == id).expect("job");
                        job.attempts[0].status = "succeeded".to_string();
                        job.attempts[0].artifact_path = Some(format!("images/{id}-a1.png"));
                        Ok(((), true))
                    })
                    .expect("update attempt");
                }
            }));
        }
        for handle in handles {
            handle.join().expect("thread join");
        }

        let final_manifest = open_manifest(&root).expect("final manifest valid json");
        for idx in 1..=12u32 {
            let id = format!("{idx:03}");
            let job = final_manifest.jobs.iter().find(|entry| entry.id == id).expect("job 1..12");
            assert!(job.attempts[0].selected, "동시 쓰기 후에도 {id} 선택 상태가 유지되어야 함");
        }
        for idx in 13..=24u32 {
            let id = format!("{idx:03}");
            let job = final_manifest.jobs.iter().find(|entry| entry.id == id).expect("job 13..24");
            assert_eq!(job.attempts[0].status, "succeeded");
            assert_eq!(
                job.attempts[0].artifact_path.as_deref(),
                Some(format!("images/{id}-a1.png").as_str())
            );
        }

        // 고유 임시 파일(.tmp)이 남지 않았는지 확인
        let leftover_tmps: Vec<String> = std::fs::read_dir(&root)
            .expect("read root dir")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .filter(|name| name.starts_with("manifest.json.") && name.ends_with(".tmp"))
            .collect();
        assert!(leftover_tmps.is_empty(), "잔여 임시 파일이 없어야 함: {leftover_tmps:?}");

        std::fs::remove_dir_all(&parent).ok();
    }
}
