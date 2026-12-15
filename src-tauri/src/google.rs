use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};
use std::borrow::Cow;
use std::sync::OnceLock;
use std::time::Duration;

const BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta";
const KEYRING_SERVICE: &str = "com.imggenstudio.app";
const KEYRING_ACCOUNT: &str = "google-api-key";
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    Transient,
    Permanent,
}

#[derive(Clone, Debug)]
pub struct ApiError {
    pub kind: ErrorKind,
    pub label: String,
    pub message: String,
}

impl ApiError {
    pub fn transient(label: &str, message: String) -> Self {
        Self { kind: ErrorKind::Transient, label: label.to_string(), message }
    }
    pub fn permanent(label: &str, message: String) -> Self {
        Self { kind: ErrorKind::Permanent, label: label.to_string(), message }
    }
    pub fn cancelled() -> Self {
        Self::permanent("cancelled", "사용자가 취소했습니다".to_string())
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

fn classify_status(status: u16) -> (ErrorKind, &'static str) {
    match status {
        429 => (ErrorKind::Transient, "rate_limit"),
        408 => (ErrorKind::Transient, "timeout"),
        500..=599 => (ErrorKind::Transient, "server"),
        401 | 403 => (ErrorKind::Permanent, "auth"),
        400 | 404 | 422 => (ErrorKind::Permanent, "invalid"),
        _ => (ErrorKind::Permanent, "permanent"),
    }
}

fn keyring_entry() -> Result<keyring::Entry, String> {
    keyring::Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT)
        .map_err(|e| format!("자격증명 저장소 접근 실패: {e}"))
}

pub fn set_api_key(key: &str) -> Result<(), String> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Err("빈 API 키는 저장하지 않습니다".to_string());
    }
    keyring_entry()?
        .set_password(trimmed)
        .map_err(|e| format!("API 키 저장 실패: {e}"))
}

pub fn has_api_key() -> bool {
    match keyring_entry() {
        Ok(entry) => entry.get_password().is_ok(),
        Err(_) => false,
    }
}

pub fn delete_api_key() -> Result<bool, String> {
    let entry = keyring_entry()?;
    if entry.get_password().is_err() {
        return Ok(false);
    }
    entry
        .delete_credential()
        .map(|()| true)
        .map_err(|e| format!("API 키 삭제 실패: {e}"))
}

pub async fn test_connection() -> Result<(), String> {
    request_json_classified(reqwest::Method::GET, format!("{BASE_URL}/models?pageSize=1"), None)
        .await
        .map(|_| ())
        .map_err(|error| error.message)
}

fn stored_key() -> Result<String, String> {
    let key = keyring_entry()?
        .get_password()
        .map_err(|_| "API 키가 자격증명 저장소에 없습니다. 먼저 키를 저장하십시오".to_string())?;
    Ok(key.trim().to_string())
}

fn http_client() -> Result<reqwest::Client, String> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client.clone());
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(180))
        .build()
        .map_err(|e| format!("HTTP 클라이언트 생성 실패: {e}"))?;
    Ok(CLIENT.get_or_init(|| client).clone())
}

fn redact<'a>(text: &'a str, key: &str) -> Cow<'a, str> {
    if key.is_empty() || !text.contains(key) {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(text.replace(key, "***"))
    }
}

async fn request_json_classified(
    method: reqwest::Method,
    url: String,
    body: Option<Value>,
) -> Result<Value, ApiError> {
    let key = stored_key().map_err(|e| ApiError::permanent("auth", e))?;
    let client = http_client().map_err(|e| ApiError::permanent("invalid", e))?;
    let mut builder = client.request(method, &url).header("x-goog-api-key", &key);
    if let Some(payload) = body {
        builder = builder.json(&payload);
    }
    let response = match builder.send().await {
        Ok(response) => response,
        Err(error) => {
            let label = if error.is_timeout() { "timeout" } else { "network" };
            return Err(ApiError::transient(label, format!("요청 전송 실패: {}", redact(&error.to_string(), &key))));
        }
    };
    let status = response.status();
    let text = match response.text().await {
        Ok(text) => text,
        Err(error) => {
            return Err(ApiError::transient("network", format!("응답 읽기 실패: {}", redact(&error.to_string(), &key))));
        }
    };
    let clean = redact(&text, &key);
    if !status.is_success() {
        let (kind, label) = classify_status(status.as_u16());
        let snippet: String = clean.chars().take(800).collect();
        let message = format!("HTTP {}: {}", status.as_u16(), snippet);
        return Err(match kind {
            ErrorKind::Transient => ApiError::transient(label, message),
            ErrorKind::Permanent => ApiError::permanent(label, message),
        });
    }
    serde_json::from_str(&clean).map_err(|e| {
        ApiError::permanent("invalid", format!("응답 JSON 파싱 실패: {e} / 본문 일부: {}", &clean.chars().take(300).collect::<String>()))
    })
}

async fn request_json(
    method: reqwest::Method,
    url: String,
    body: Option<Value>,
) -> Result<Value, String> {
    request_json_classified(method, url, body).await.map_err(|e| e.message)
}

fn extract_text(value: &Value) -> String {
    let mut out = String::new();
    if let Some(parts) = value
        .get("candidates")
        .and_then(|c| c.as_array())
        .and_then(|a| a.first())
        .and_then(|c| c.get("content"))
        .and_then(|c| c.get("parts"))
        .and_then(|p| p.as_array())
    {
        for part in parts {
            if let Some(text) = part.get("text").and_then(|t| t.as_str()) {
                out.push_str(text);
            }
        }
    }
    out
}

fn image_generation_config(aspect_ratio: &str, image_size: &str) -> Value {
    json!({
        "responseModalities": ["TEXT", "IMAGE"],
        "imageConfig": {
            "aspectRatio": aspect_ratio,
            "imageSize": image_size
        }
    })
}

#[derive(Clone)]
pub struct GeneratedImage {
    pub bytes: Vec<u8>,
    pub mime_type: String,
    pub ext: String,
}

fn ext_for_mime(mime: &str) -> String {
    if mime.contains("jpeg") || mime.contains("jpg") {
        "jpg".to_string()
    } else if mime.contains("webp") {
        "webp".to_string()
    } else if mime.contains("gif") {
        "gif".to_string()
    } else {
        "png".to_string()
    }
}

fn first_inline_image(value: &Value) -> Result<GeneratedImage, ApiError> {
    let parts = value
        .get("candidates")
        .and_then(|c| c.as_array())
        .and_then(|c| c.first())
        .and_then(|c| c.get("content"))
        .and_then(|c| c.get("parts"))
        .and_then(|p| p.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    for part in parts {
        if let Some(inline) = part.get("inlineData") {
            let data = inline
                .get("data")
                .and_then(|d| d.as_str())
                .ok_or_else(|| ApiError::permanent("invalid", "inlineData.data가 없습니다".to_string()))?;
            let mime = inline.get("mimeType").and_then(|m| m.as_str()).unwrap_or("image/png").to_string();
            let bytes = STANDARD.decode(data.as_bytes()).map_err(|e| ApiError::permanent("invalid", format!("base64 디코드 실패: {e}")))?;
            let ext = ext_for_mime(&mime);
            return Ok(GeneratedImage { bytes, mime_type: mime, ext });
        }
    }
    if let Some(reason) = value.get("promptFeedback").and_then(|p| p.get("blockReason")).and_then(|r| r.as_str()) {
        return Err(ApiError::permanent("policy", format!("프롬프트가 차단되었습니다: {reason}")));
    }
    Err(ApiError::transient("no_image", format!("응답에 이미지가 없습니다: {}", value.to_string().chars().take(600).collect::<String>())))
}

pub fn image_from_response(value: &Value) -> Result<GeneratedImage, ApiError> {
    first_inline_image(value)
}

async fn generate_image_bytes_inner(
    prompt: &str,
    model: &str,
    aspect_ratio: &str,
    image_size: &str,
) -> Result<GeneratedImage, ApiError> {
    let body = json!({
        "contents": [{ "parts": [{ "text": prompt }] }],
        "generationConfig": image_generation_config(aspect_ratio, image_size)
    });
    let url = format!("{BASE_URL}/models/{model}:generateContent");
    let value = request_json_classified(reqwest::Method::POST, url, Some(body)).await?;
    first_inline_image(&value)
}

pub async fn generate_image_bytes(
    prompt: &str,
    model: &str,
    aspect_ratio: &str,
    image_size: &str,
) -> Result<GeneratedImage, ApiError> {
    match generate_image_bytes_inner(prompt, model, aspect_ratio, image_size).await {
        Ok(image) => Ok(image),
        Err(error) => {
            Err(error)
        }
    }
}

pub async fn chat_string_array(model: &str, instruction: &str) -> Result<Vec<String>, String> {
    let body = json!({
        "contents": [{ "parts": [{ "text": instruction }] }],
        "generationConfig": {
            "responseMimeType": "application/json",
            "responseSchema": { "type": "ARRAY", "items": { "type": "STRING" } }
        }
    });
    let url = format!("{BASE_URL}/models/{model}:generateContent");
    let value = match request_json(reqwest::Method::POST, url, Some(body)).await {
        Ok(value) => value,
        Err(error) => {
            return Err(error);
        }
    };
    let text = extract_text(&value);
    let parsed: Value = serde_json::from_str(&text)
        .map_err(|e| format!("JSON 배열 파싱 실패: {e} / 본문: {}", text.chars().take(400).collect::<String>()))?;
    let items = parsed
        .as_array()
        .ok_or_else(|| "응답이 JSON 배열이 아닙니다".to_string())?;
    Ok(items
        .iter()
        .filter_map(|item| item.as_str().map(|s| s.to_string()))
        .collect())
}

pub async fn chat_json_object(model: &str, instruction: &str) -> Result<Value, String> {
    let body = json!({
        "contents": [{ "parts": [{ "text": instruction }] }],
        "generationConfig": {
            "responseMimeType": "application/json",
            "responseSchema": {
                "type": "OBJECT",
                "properties": {
                    "reply": { "type": "STRING" },
                    "style": { "type": "STRING" },
                    "count": { "type": "INTEGER" },
                    "preset": { "type": "STRING" },
                    "ready": { "type": "BOOLEAN" }
                },
                "required": ["reply", "style", "count", "preset", "ready"]
            }
        }
    });
    let url = format!("{BASE_URL}/models/{model}:generateContent");
    let value = request_json(reqwest::Method::POST, url, Some(body)).await?;
    let text = extract_text(&value);
    serde_json::from_str(&text)
        .map_err(|e| format!("JSON 객체 파싱 실패: {e} / 본문: {}", text.chars().take(400).collect::<String>()))
}

pub async fn chat_json_array(model: &str, instruction: &str) -> Result<Vec<Value>, String> {
    let body = json!({
        "contents": [{ "parts": [{ "text": instruction }] }],
        "generationConfig": {
            "responseMimeType": "application/json",
            "responseSchema": {
                "type": "ARRAY",
                "items": {
                    "type": "OBJECT",
                    "properties": {
                        "en": { "type": "STRING" },
                        "ko": { "type": "STRING" },
                        "id": { "type": "STRING" }
                    },
                    "required": ["en", "ko"]
                }
            }
        }
    });
    let url = format!("{BASE_URL}/models/{model}:generateContent");
    let value = request_json(reqwest::Method::POST, url, Some(body)).await?;
    let text = extract_text(&value);
    let parsed: Value = serde_json::from_str(&text)
        .map_err(|e| format!("JSON 배열 파싱 실패: {e} / 본문: {}", text.chars().take(400).collect::<String>()))?;
    let items = parsed
        .as_array()
        .ok_or_else(|| "응답이 JSON 배열이 아닙니다".to_string())?;
    Ok(items.clone())
}

pub async fn batch_cancel(name: &str) -> Result<Value, String> {
    request_json(
        reqwest::Method::POST,
        format!("{BASE_URL}/{name}:cancel"),
        Some(json!({})),
    )
    .await
}

#[derive(Clone)]
pub struct BatchRequestSpec {
    pub prompt: String,
    pub aspect_ratio: String,
    pub image_size: String,
}

pub async fn batch_create_specified(model: &str, requests: &[BatchRequestSpec]) -> Result<String, ApiError> {
    if requests.is_empty() {
        return Err(ApiError::permanent("invalid", "Batch 요청이 비어 있습니다".to_string()));
    }
    let items: Vec<Value> = requests
        .iter()
        .map(|spec| {
            json!({
                "request": {
                    "contents": [{ "parts": [{ "text": spec.prompt }] }],
                    "generationConfig": image_generation_config(&spec.aspect_ratio, &spec.image_size)
                }
            })
        })
        .collect();
    let body = json!({
        "batch": {
            "displayName": "img-gen-studio",
            "inputConfig": { "requests": { "requests": items } }
        }
    });
    let value = match request_json_classified(
        reqwest::Method::POST,
        format!("{BASE_URL}/models/{model}:batchGenerateContent"),
        Some(body),
    )
    .await
    {
        Ok(value) => value,
        Err(error) => {
            return Err(error);
        }
    };
    value
        .get("name")
        .and_then(|n| n.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| ApiError::permanent("invalid", format!("Batch 이름이 응답에 없습니다: {value}")))
}

pub async fn batch_get_classified(name: &str) -> Result<Value, ApiError> {
    request_json_classified(reqwest::Method::GET, format!("{BASE_URL}/{name}"), None).await
}

pub fn batch_state(value: &Value) -> String {
    value
        .get("metadata")
        .and_then(|m| m.get("state"))
        .and_then(|s| s.as_str())
        .or_else(|| value.get("state").and_then(|s| s.as_str()))
        .unwrap_or("UNKNOWN")
        .to_string()
}

pub fn batch_responses(value: &Value) -> &[Value] {
    let found = value
        .get("metadata")
        .and_then(|m| m.get("output"))
        .and_then(|o| o.get("inlinedResponses"))
        .and_then(|r| r.get("inlinedResponses"))
        .and_then(|r| r.as_array())
        .or_else(|| {
            value
                .get("dest")
                .and_then(|d| d.get("inlinedResponses"))
                .and_then(|r| r.as_array())
        });
    found.map(Vec::as_slice).unwrap_or(&[])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::thread;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn http_client_reuses_keep_alive_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
        let address = listener.local_addr().expect("listener address");
        let accepted = Arc::new(AtomicUsize::new(0));
        let accepted_by_server = accepted.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                accepted_by_server.fetch_add(1, Ordering::SeqCst);
                let mut received = Vec::new();
                let mut buffer = [0u8; 4096];
                loop {
                    let read = match stream.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(read) => read,
                    };
                    received.extend_from_slice(&buffer[..read]);
                    while let Some(end) = received.windows(4).position(|window| window == b"\r\n\r\n") {
                        received.drain(..end + 4);
                        if stream
                            .write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\nok",
                            )
                            .and_then(|_| stream.flush())
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            }
        });

        let client = http_client().expect("HTTP client");
        let url = format!("http://{address}/probe");
        for _ in 0..5 {
            let text = client
                .get(&url)
                .send()
                .await
                .expect("loopback request")
                .text()
                .await
                .expect("loopback body");
            assert_eq!(text, "ok");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        let count = accepted.load(Ordering::SeqCst);
        assert!(count >= 1, "expected at least one loopback connection");
        assert!(count < 5, "expected connection reuse; accepted {count} for 5 requests");
    }

    #[test]
    fn redact_borrows_without_key_and_replaces_when_present() {
        let payload = "{\"ok\":true,\"data\":\"large-base64-body\"}";
        assert!(matches!(redact(payload, ""), Cow::Borrowed(s) if s == payload));
        assert!(matches!(redact(payload, "AIza-secret-key"), Cow::Borrowed(s) if s == payload));

        let leaked = "error with AIza-secret-key and again AIza-secret-key";
        let cleaned = redact(leaked, "AIza-secret-key");
        assert!(matches!(cleaned, Cow::Owned(_)));
        assert_eq!(cleaned.as_ref(), "error with *** and again ***");
    }

    #[test]
    fn first_inline_image_decodes_and_handles_missing_or_blocked() {
        let raw_bytes = b"\x89PNG\r\n\x1a\ntest";
        let encoded = STANDARD.encode(raw_bytes);
        let ok_response = json!({
            "candidates": [{
                "content": {
                    "parts": [
                        { "text": "generated" },
                        { "inlineData": { "mimeType": "image/jpeg", "data": encoded } }
                    ]
                }
            }]
        });
        let img = first_inline_image(&ok_response).expect("decode inline image");
        assert_eq!(img.bytes, raw_bytes);
        assert_eq!(img.mime_type, "image/jpeg");
        assert_eq!(img.ext, "jpg");

        let blocked = json!({ "promptFeedback": { "blockReason": "SAFETY" } });
        let blocked_err = first_inline_image(&blocked).err().expect("blocked error");
        assert_eq!(blocked_err.kind, ErrorKind::Permanent);
        assert_eq!(blocked_err.label, "policy");

        let empty = json!({ "candidates": [{ "content": { "parts": [{ "text": "only text" }] } }] });
        let empty_err = first_inline_image(&empty).err().expect("no image error");
        assert_eq!(empty_err.kind, ErrorKind::Transient);
        assert_eq!(empty_err.label, "no_image");
    }

    #[test]
    fn batch_responses_reads_metadata_and_dest_paths() {
        let from_meta = json!({
            "metadata": {
                "output": {
                    "inlinedResponses": {
                        "inlinedResponses": [
                            { "response": { "id": 1 } },
                            { "response": { "id": 2 } }
                        ]
                    }
                }
            }
        });
        let meta_slice = batch_responses(&from_meta);
        assert_eq!(meta_slice.len(), 2);
        assert_eq!(meta_slice[0]["response"]["id"], 1);
        assert_eq!(meta_slice[1]["response"]["id"], 2);

        let from_dest = json!({
            "dest": {
                "inlinedResponses": [{ "error": { "code": 400 } }]
            }
        });
        let dest_slice = batch_responses(&from_dest);
        assert_eq!(dest_slice.len(), 1);
        assert_eq!(dest_slice[0]["error"]["code"], 400);

        let empty = json!({});
        assert!(batch_responses(&empty).is_empty());
    }
}
