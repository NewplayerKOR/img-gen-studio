mod execution;
mod google;
mod session;

// Learn more about Tauri commands at https://tauri.app/develop/calling-rust/
#[tauri::command]
fn set_api_key(key: String) -> Result<(), String> {
    google::set_api_key(&key)
}

#[tauri::command]
fn has_api_key() -> bool {
    google::has_api_key()
}

#[tauri::command]
fn delete_api_key() -> Result<bool, String> {
    google::delete_api_key()
}

#[tauri::command]
fn create_session(
    parent: String,
    title: String,
    cost_cap_usd: Option<f64>,
    chat_model: Option<String>,
    image_model: Option<String>,
    preset: Option<String>,
    mode: Option<String>,
) -> Result<session::SessionView, String> {
    session::create_session(&parent, &title, cost_cap_usd, chat_model, image_model, preset, mode)
}

#[tauri::command]
fn load_session(path: String) -> Result<session::SessionView, String> {
    session::load_session(&path)
}

#[tauri::command]
async fn generate_bundle(
    path: String,
    request: String,
    common_style: String,
    count: u32,
    preset: String,
    chat_model: Option<String>,
) -> Result<Vec<String>, String> {
    session::generate_bundle(&path, &request, &common_style, count, &preset, chat_model).await
}
#[tauri::command]
async fn chat_advise(
    model: String,
    history: Vec<session::AdviceTurn>,
    draft: Option<String>,
) -> Result<session::AdviceView, String> {
    session::chat_advise(model, history, draft).await
}

#[tauri::command]
fn set_cost_cap(path: String, cap_usd: Option<f64>) -> Result<(), String> {
    session::set_cost_cap(&path, cap_usd)
}

#[tauri::command]
fn delete_project(path: String) -> Result<(), String> {
    session::delete_project(&path)
}

#[tauri::command]
async fn translate_missing_prompts(path: String) -> Result<u32, String> {
    session::translate_missing_prompts(&path).await
}

#[tauri::command]
fn open_in_explorer(path: String, rel: Option<String>) -> Result<(), String> {
    session::open_in_explorer(&path, rel)
}

#[tauri::command]
async fn save_job_edit(
    path: String,
    id: String,
    prompt_ko: String,
    preset: String,
    chat_model: Option<String>,
) -> Result<session::SaveEditResult, String> {
    session::save_job_edit(&path, &id, &prompt_ko, &preset, chat_model).await
}

#[tauri::command]
async fn test_api_key() -> Result<(), String> {
    google::test_connection().await
}

#[tauri::command]
fn list_session_summaries(paths: Vec<String>) -> Vec<session::SessionSummary> {
    session::list_session_summaries(paths)
}

#[tauri::command]
fn list_thumbnails(path: String) -> Result<Vec<session::ThumbView>, String> {
    session::list_thumbnails(&path)
}

#[tauri::command]
fn load_artifact(path: String, rel: String) -> Result<String, String> {
    session::load_artifact(&path, &rel)
}

#[tauri::command]
fn set_attempt_selected(path: String, job_id: String, attempt_n: u32, selected: bool) -> Result<(), String> {
    session::set_attempt_selected(&path, &job_id, attempt_n, selected)
}

#[tauri::command]
fn trash_attempt(path: String, job_id: String, attempt_n: u32) -> Result<(), String> {
    session::trash_attempt(&path, &job_id, attempt_n)
}

#[tauri::command]
fn restore_attempt(path: String, job_id: String, attempt_n: u32) -> Result<(), String> {
    session::restore_attempt(&path, &job_id, attempt_n)
}

#[tauri::command]
fn delete_attempt_permanent(path: String, job_id: String, attempt_n: u32) -> Result<(), String> {
    session::delete_attempt_permanent(&path, &job_id, attempt_n)
}

#[tauri::command]
fn regenerate_job(path: String, job_id: String, prompt: String, preset: String, prompt_ko: Option<String>) -> Result<session::JobView, String> {
    session::regenerate_job(&path, &job_id, &prompt, &preset, prompt_ko)
}

#[tauri::command]
fn export_selected(path: String, dest_dir: String) -> Result<session::ExportResult, String> {
    session::export_selected(&path, &dest_dir)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(execution::ExecutionRuns::default())
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            set_api_key,
            has_api_key,
            delete_api_key,
            create_session,
            load_session,
            generate_bundle,
            chat_advise,
            set_cost_cap,
            save_job_edit,
            translate_missing_prompts,
            delete_project,
            open_in_explorer,
            test_api_key,
            list_session_summaries,
            list_thumbnails,
            load_artifact,
            set_attempt_selected,
            trash_attempt,
            restore_attempt,
            delete_attempt_permanent,
            regenerate_job,
            export_selected,
            execution::estimate_execution,
            execution::execute_jobs,
            execution::cancel_execution
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
