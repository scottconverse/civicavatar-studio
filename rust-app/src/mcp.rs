//! `civic-avatar.exe mcp`: a Model Context Protocol server over stdio.
//!
//! It does not start the web server, the GPU workers, a window or a browser.
//! It calls the RUNNING app's local API over HTTP at `http://127.0.0.1:<port>`
//! (no `Origin` header, which the browser guard allows). stdout carries only
//! protocol messages; logs go to stderr.
//!
//! Written by hand rather than with the `rmcp` crate so the exe keeps its
//! current dependency set: newline-delimited JSON-RPC 2.0 implementing
//! `initialize`, `notifications/initialized`, `ping`, `tools/list` and
//! `tools/call`.

use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// The app's default local API port (same as `CIVICAVATAR_PORT`).
pub const DEFAULT_PORT: u16 = 8787;

/// Protocol revisions this server knows. The client's choice is echoed when
/// it is one of these; otherwise the newest is offered.
const KNOWN_PROTOCOLS: [&str; 3] = ["2024-11-05", "2025-03-26", "2025-06-18"];

/// `--port N` / `--port=N` on the command line, then `CIVICAVATAR_PORT`,
/// then 8787.
pub fn port_from_args(args: &[String]) -> u16 {
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        if a == "--port" {
            if let Some(v) = it.next() {
                if let Ok(p) = v.trim().parse() {
                    return p;
                }
            }
        } else if let Some(v) = a.strip_prefix("--port=") {
            if let Ok(p) = v.trim().parse() {
                return p;
            }
        }
    }
    std::env::var("CIVICAVATAR_PORT")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(DEFAULT_PORT)
}

// ---------------------------------------------------------------------------
// HTTP client for the running app
// ---------------------------------------------------------------------------

/// A small HTTP client pointed at the running app's local API.
pub struct McpHttp {
    port: u16,
    base: String,
    http: reqwest::Client,
}

impl McpHttp {
    pub fn new(port: u16) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .connect_timeout(Duration::from_secs(3))
            .build()
            .unwrap_or_default();
        Self {
            port,
            base: format!("http://127.0.0.1:{port}"),
            http,
        }
    }

    fn not_running(&self) -> String {
        format!(
            "CivicAvatar is not running on port {}. Start the CivicAvatar app first.",
            self.port
        )
    }

    fn reach_error(&self, e: &reqwest::Error) -> String {
        if e.is_connect() || e.is_timeout() {
            self.not_running()
        } else {
            format!("Could not reach CivicAvatar on port {}: {e}", self.port)
        }
    }

    async fn send(&self, req: reqwest::RequestBuilder) -> Result<Value, String> {
        let resp = req.send().await.map_err(|e| self.reach_error(&e))?;
        let status = resp.status();
        let text = resp
            .text()
            .await
            .map_err(|e| format!("CivicAvatar sent an unreadable answer: {e}"))?;
        if status.is_success() {
            serde_json::from_str(&text).map_err(|_| {
                let short: String = text.chars().take(300).collect();
                format!(
                    "CivicAvatar sent an unexpected answer (HTTP {}): {}",
                    status.as_u16(),
                    short.trim()
                )
            })
        } else {
            // API errors are a JSON {"error": "..."} body or plain text.
            let msg = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_else(|| text.trim().to_string());
            let msg = if msg.is_empty() {
                format!("CivicAvatar answered with HTTP {}.", status.as_u16())
            } else {
                msg
            };
            Err(msg)
        }
    }

    async fn get(&self, path: &str) -> Result<Value, String> {
        self.send(self.http.get(format!("{}{}", self.base, path)))
            .await
    }

    async fn post(&self, path: &str, body: Option<&Value>) -> Result<Value, String> {
        let mut req = self.http.post(format!("{}{}", self.base, path));
        if let Some(b) = body {
            req = req.json(b);
        }
        self.send(req).await
    }

    async fn list_presenters(&self) -> Result<String, String> {
        let v = self.get("/api/profiles").await?;
        let arr = v
            .as_array()
            .ok_or_else(|| "CivicAvatar sent an unexpected presenter list.".to_string())?;
        if arr.is_empty() {
            return Ok("No presenters are set up in CivicAvatar yet.".to_string());
        }
        let mut out = String::from("Presenters in CivicAvatar:\n");
        for p in arr {
            let id = p.get("id").and_then(Value::as_str).unwrap_or("?");
            let name = p.get("name").and_then(Value::as_str).unwrap_or(id);
            let twin = p
                .get("has_twin_footage")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            out.push_str(&format!(
                "- {id}: {name}{}\n",
                if twin {
                    " (twin footage available)"
                } else {
                    ""
                }
            ));
        }
        Ok(out.trim_end().to_string())
    }

    async fn list_backgrounds(&self) -> Result<String, String> {
        let v = self.get("/api/backgrounds").await?;
        let custom = v
            .get("custom")
            .and_then(Value::as_array)
            .ok_or_else(|| "CivicAvatar sent an unexpected background list.".to_string())?;
        if custom.is_empty() {
            return Ok(
                "No custom backgrounds are uploaded. make_video uses the real_room background by default."
                    .to_string(),
            );
        }
        let mut out = String::from("Custom backgrounds for make_video (photo mode):\n");
        for name in custom {
            if let Some(name) = name.as_str() {
                out.push_str(&format!("- {name}\n"));
            }
        }
        out.push_str("Omit background to use the default real_room background.");
        Ok(out)
    }

    async fn make_video(&self, args: &Value) -> Result<String, String> {
        let a = parse_make_video(args)?;
        let mut body = json!({
            "script_text": a.text,
            "profile_id": a.presenter,
            "mode": a.mode,
            "language": a.language,
            "captions": a.captions,
        });
        if let Some(bg) = a.background {
            body["bg_mode"] = json!(format!("custom:{bg}"));
        }
        if let Some(title) = a.title {
            body["title"] = json!(title);
        }
        let job = self.post("/api/jobs", Some(&body)).await?;
        let id = job
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| "CivicAvatar did not return a job id.".to_string())?;
        Ok(format!(
            "Job {id} is queued. A video takes about 3-7 minutes. Call job_status with this job_id."
        ))
    }

    async fn job_status(&self, args: &Value) -> Result<String, String> {
        let id = job_id(args)?;
        let job = self.get(&format!("/api/jobs/{id}")).await?;
        let status = job.get("status").and_then(Value::as_str).unwrap_or("unknown");
        let mut out = format!("Job {id}\nstatus: {status}\n");
        if let Some(stage) = job.get("stage").and_then(Value::as_str) {
            if !stage.is_empty() {
                out.push_str(&format!("stage: {stage}\n"));
            }
        }
        if let Some(pct) = job.get("progress_pct").and_then(Value::as_f64) {
            out.push_str(&format!("progress: {pct:.1}%\n"));
        }
        if let Some(err) = job.get("error_msg").and_then(Value::as_str) {
            if !err.is_empty() {
                out.push_str(&format!("error: {err}\n"));
            }
        }
        if matches!(status, "FAILED" | "CANCELLED" | "INTERRUPTED") {
            out.push_str("The job has ended without a video.\n");
        }
        Ok(out.trim_end().to_string())
    }

    async fn job_result(&self, args: &Value) -> Result<String, String> {
        let id = job_id(args)?;
        let job = self.get(&format!("/api/jobs/{id}")).await?;
        let status = job.get("status").and_then(Value::as_str).unwrap_or("unknown");
        if matches!(status, "FAILED" | "CANCELLED" | "INTERRUPTED") {
            let err = job
                .get("error_msg")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let mut out = format!("Job {id} ended without a video (status: {status}).");
            match err {
                Some(err) => out.push_str(&format!("\nError: {err}")),
                None => out.push_str("\nNo error text was recorded for this job."),
            }
            return Ok(out);
        }
        if status != "SUCCEEDED" {
            return Ok(format!(
                "Job {id} is not finished yet (status: {status}). Call job_status with this job_id until it says SUCCEEDED."
            ));
        }
        let outputs = job.get("outputs").and_then(Value::as_object);
        let mut lines = Vec::new();
        for (key, label) in [
            ("video", "video"),
            ("captions_srt", "captions (SRT)"),
            ("captions_vtt", "captions (VTT)"),
        ] {
            if let Some(p) = outputs
                .and_then(|o| o.get(key))
                .and_then(Value::as_str)
                .filter(|p| Path::new(p).is_file())
            {
                lines.push(format!("{label}: {p}"));
            }
        }
        if lines.is_empty() {
            return Ok(format!(
                "Job {id} succeeded, but its output files were not found on disk."
            ));
        }
        Ok(format!(
            "Job {id} is done. Files on this computer:\n{}",
            lines.join("\n")
        ))
    }

    async fn cancel_job(&self, args: &Value) -> Result<String, String> {
        let id = job_id(args)?;
        self.post(&format!("/api/jobs/{id}/cancel"), None).await?;
        Ok(format!("Cancelled job {id}."))
    }
}

// ---------------------------------------------------------------------------
// Tool definitions and input validation
// ---------------------------------------------------------------------------

/// The six tool descriptions a model reads.
pub fn tools_json() -> Value {
    json!({
        "tools": [
            {
                "name": "list_presenters",
                "description": "List the presenters set up in CivicAvatar on this computer, with the presenter id to use in make_video. Returns text only.",
                "inputSchema": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }
            },
            {
                "name": "list_backgrounds",
                "description": "List the custom background images and videos that can be passed to make_video's background option. Returns text only.",
                "inputSchema": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }
            },
            {
                "name": "make_video",
                "description": "Start making a presenter video from spoken text. It returns at once with a job id; the video is made in the background and takes about 3-7 minutes. Use job_status to follow the job and job_result to get the finished files.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "text": {
                            "type": "string",
                            "minLength": 1,
                            "maxLength": 5000,
                            "description": "The words the presenter will say, 1 to 5000 characters."
                        },
                        "presenter": {
                            "type": "string",
                            "description": "Presenter id from list_presenters."
                        },
                        "mode": {
                            "type": "string",
                            "enum": ["photo", "twin"],
                            "default": "photo",
                            "description": "photo (the presenter's portrait) or twin (the presenter's twin footage). Default photo."
                        },
                        "language": {
                            "type": "string",
                            "default": "English",
                            "description": "Spoken language, e.g. English, Spanish, French, German, Portuguese, Italian, Chinese, Japanese or Korean. Default English."
                        },
                        "captions": {
                            "type": "boolean",
                            "default": true,
                            "description": "Write captions (.srt and .vtt) with the video. Default true."
                        },
                        "background": {
                            "type": "string",
                            "description": "Optional background name from list_backgrounds. Photo mode only; omit for the default real_room."
                        },
                        "title": {
                            "type": "string",
                            "description": "Optional title for the video and its job id."
                        }
                    },
                    "required": ["text", "presenter"],
                    "additionalProperties": false
                }
            },
            {
                "name": "job_status",
                "description": "Show the status, stage and progress of a video job. Call it every 20-30 seconds until the status is SUCCEEDED, FAILED or CANCELLED. Returns text only.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "job_id": {
                            "type": "string",
                            "description": "The job id returned by make_video."
                        }
                    },
                    "required": ["job_id"],
                    "additionalProperties": false
                }
            },
            {
                "name": "job_result",
                "description": "When a video job has SUCCEEDED, return the local file paths of the video and captions on this computer. Returns text only, never media.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "job_id": {
                            "type": "string",
                            "description": "The job id returned by make_video."
                        }
                    },
                    "required": ["job_id"],
                    "additionalProperties": false
                }
            },
            {
                "name": "cancel_job",
                "description": "Ask CivicAvatar to stop a queued or running video job. Returns text only.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "job_id": {
                            "type": "string",
                            "description": "The job id returned by make_video."
                        }
                    },
                    "required": ["job_id"],
                    "additionalProperties": false
                }
            }
        ]
    })
}

#[derive(Debug)]
struct MakeVideo {
    text: String,
    presenter: String,
    mode: String,
    language: String,
    captions: bool,
    background: Option<String>,
    title: Option<String>,
}

/// Validate and map `make_video` arguments. Errors are tool errors (text),
/// never crashes.
fn parse_make_video(args: &Value) -> Result<MakeVideo, String> {
    let text = args
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if text.is_empty() {
        return Err("text is required: the words the presenter will say.".to_string());
    }
    if text.chars().count() > 5000 {
        return Err("text must be 5000 characters or fewer.".to_string());
    }

    let presenter = args
        .get("presenter")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if presenter.is_empty() {
        return Err(
            "presenter is required: a presenter id from list_presenters.".to_string(),
        );
    }

    let mode = args
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("photo")
        .trim()
        .to_string();
    if mode != "photo" && mode != "twin" {
        return Err(format!("mode must be \"photo\" or \"twin\", not \"{mode}\"."));
    }

    let language = match args.get("language").and_then(Value::as_str) {
        Some(s) if !s.trim().is_empty() => s.trim().to_string(),
        Some(_) => return Err("language must not be empty.".to_string()),
        None => "English".to_string(),
    };

    let captions = match args.get("captions") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("captions must be true or false.".to_string()),
    };

    let background = match args.get("background") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.trim().is_empty() => None,
        Some(Value::String(s)) => Some(s.trim().to_string()),
        Some(_) => {
            return Err("background must be a background name from list_backgrounds.".to_string())
        }
    };
    if background.is_some() && mode == "twin" {
        return Err(
            "background can only be used with photo mode; twin mode keeps the footage's own room."
                .to_string(),
        );
    }

    let title = args
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    Ok(MakeVideo {
        text,
        presenter,
        mode,
        language,
        captions,
        background,
        title,
    })
}

/// A job id safe to put in an API path.
fn job_id(args: &Value) -> Result<String, String> {
    let id = args
        .get("job_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if id.is_empty() {
        return Err("job_id is required. Use the id returned by make_video.".to_string());
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!("job_id \"{id}\" is not a valid job id."));
    }
    Ok(id)
}

/// The tool names this server answers to.
pub const TOOL_NAMES: [&str; 6] = [
    "list_presenters",
    "list_backgrounds",
    "make_video",
    "job_status",
    "job_result",
    "cancel_job",
];

async fn call_tool(client: &McpHttp, params: &Value) -> Result<String, String> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("");
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    match name {
        "list_presenters" => client.list_presenters().await,
        "list_backgrounds" => client.list_backgrounds().await,
        "make_video" => client.make_video(&args).await,
        "job_status" => client.job_status(&args).await,
        "job_result" => client.job_result(&args).await,
        "cancel_job" => client.cancel_job(&args).await,
        other => Err(format!("Unknown tool \"{other}\".")),
    }
}

// ---------------------------------------------------------------------------
// JSON-RPC over stdio
// ---------------------------------------------------------------------------

fn initialize_result(params: &Value) -> Value {
    let requested = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or("");
    let version = if KNOWN_PROTOCOLS.contains(&requested) {
        requested
    } else {
        "2025-06-18"
    };
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": {} },
        "serverInfo": {
            "name": "civic-avatar",
            "title": "CivicAvatar Studio",
            "version": env!("CARGO_PKG_VERSION")
        },
        "instructions": "CivicAvatar makes presenter videos on this computer. Pick a presenter with list_presenters, then make_video, then poll job_status and read job_result. Videos take about 3-7 minutes."
    })
}

/// Turn one parsed JSON-RPC message into a reply, or None for notifications
/// and client responses.
pub async fn handle_value(client: &McpHttp, msg: &Value) -> Option<Value> {
    let method = msg.get("method").and_then(Value::as_str)?;
    let id = msg.get("id").cloned();
    if id.is_none() {
        // notifications/initialized, notifications/cancelled, etc.
        return None;
    }
    let params = msg.get("params").cloned().unwrap_or(Value::Null);

    let reply = match method {
        "initialize" => Ok(initialize_result(&params)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(tools_json()),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            if name.is_empty() {
                Err((-32602, "Missing tool name.".to_string()))
            } else if !TOOL_NAMES.contains(&name) {
                Err((-32602, format!("Unknown tool \"{name}\".")))
            } else {
                match call_tool(client, &params).await {
                    Ok(text) => Ok(json!({
                        "content": [{ "type": "text", "text": text }],
                        "isError": false
                    })),
                    Err(text) => Ok(json!({
                        "content": [{ "type": "text", "text": text }],
                        "isError": true
                    })),
                }
            }
        }
        other => Err((-32601, format!("Method not found: {other}"))),
    };

    Some(match reply {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, message)) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message }
        }),
    })
}

/// One stdout line for one stdin line, if a reply is due.
pub async fn handle_line(client: &McpHttp, line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let msg: Value = match serde_json::from_str(trimmed) {
        Ok(v) => v,
        Err(e) => {
            return Some(
                json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": -32700, "message": format!("Parse error: {e}") }
                })
                .to_string(),
            )
        }
    };
    handle_value(client, &msg).await.map(|v| v.to_string())
}

/// Serve MCP on stdin/stdout until stdin closes.
pub async fn run(port: u16) -> std::io::Result<()> {
    let client = McpHttp::new(port);
    eprintln!("civic-avatar mcp: stdio server for the app on port {port}");
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut stdout = tokio::io::stdout();
    while let Some(line) = lines.next_line().await? {
        if let Some(reply) = handle_line(&client, &line).await {
            stdout.write_all(reply.as_bytes()).await?;
            stdout.write_all(b"\n").await?;
            stdout.flush().await?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Tests: no GPU, no real app; a small axum server on a random port.
// ---------------------------------------------------------------------------

#[cfg(test)]
mod mcp_tests {
    use super::*;
    use axum::extract::Path as AxPath;
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use std::sync::{Arc, Mutex};

    async fn mock_server() -> (McpHttp, u16, Arc<Mutex<Option<Value>>>) {
        let received: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
        let sink = received.clone();
        let app = Router::new()
            .route(
                "/api/profiles",
                get(|| async {
                    Json(json!([
                        {
                            "id": "test-presenter",
                            "name": "Test Presenter",
                            "has_twin_footage": false,
                            "portrait_url": "/api/profiles/test-presenter/portrait"
                        }
                    ]))
                }),
            )
            .route(
                "/api/backgrounds",
                get(|| async { Json(json!({ "custom": ["hall.jpg"] })) }),
            )
            .route(
                "/api/jobs",
                post(move |Json(body): Json<Value>| {
                    let sink = sink.clone();
                    async move {
                        *sink.lock().unwrap() = Some(body);
                        Json(json!({ "id": "test-job-abc123", "status": "QUEUED" }))
                    }
                }),
            )
            .route(
                "/api/jobs/:id",
                get(|AxPath(id): AxPath<String>| async move {
                    match id.as_str() {
                        "running-job" => Json(json!({
                            "id": "running-job",
                            "status": "RUNNING",
                            "stage": "Rendering chunk 2 of 6",
                            "progress_pct": 35.0,
                            "error_msg": null
                        }))
                        .into_response(),
                        "failed-job" => Json(json!({
                            "id": "failed-job",
                            "status": "FAILED",
                            "stage": "Failed",
                            "progress_pct": 40.0,
                            "error_msg": "ffmpeg exited with code 1"
                        }))
                        .into_response(),
                        "cancelled-job" => Json(json!({
                            "id": "cancelled-job",
                            "status": "CANCELLED",
                            "stage": "Cancelled",
                            "progress_pct": 20.0,
                            "error_msg": "Cancelled by the person"
                        }))
                        .into_response(),
                        "done-job" => {
                            let dir = std::env::temp_dir()
                                .join(format!("civicavatar_mcp_{}", uuid::Uuid::new_v4().simple()));
                            let _ = std::fs::create_dir_all(&dir);
                            let video = dir.join("done-job.mp4");
                            let srt = dir.join("done-job.srt");
                            let _ = std::fs::write(&video, b"mp4");
                            let _ = std::fs::write(&srt, b"1");
                            Json(json!({
                                "id": "done-job",
                                "status": "SUCCEEDED",
                                "stage": "Video ready",
                                "progress_pct": 100.0,
                                "outputs": {
                                    "video": video.to_string_lossy(),
                                    "captions_srt": srt.to_string_lossy()
                                }
                            }))
                            .into_response()
                        }
                        other => (
                            StatusCode::NOT_FOUND,
                            Json(json!({ "error": format!("There is no job with id \"{other}\".") })),
                        )
                            .into_response(),
                    }
                }),
            )
            .route(
                "/api/jobs/:id/cancel",
                post(|AxPath(id): AxPath<String>| async move {
                    Json(json!({ "cancelled": true, "id": id }))
                }),
            );

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (McpHttp::new(port), port, received)
    }

    fn tool_names() -> Vec<String> {
        tools_json()["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn tools_list_has_the_six_tools_with_input_schemas() {
        let names = tool_names();
        assert_eq!(
            names,
            vec![
                "list_presenters",
                "list_backgrounds",
                "make_video",
                "job_status",
                "job_result",
                "cancel_job"
            ]
        );
        for tool in tools_json()["tools"].as_array().unwrap() {
            let schema = &tool["inputSchema"];
            assert_eq!(schema["type"], json!("object"), "{tool}");
            assert!(schema["properties"].is_object(), "{tool}");
            assert!(tool["description"].as_str().unwrap().len() > 20);
        }
        let make = tools_json()["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "make_video")
            .cloned()
            .unwrap();
        assert_eq!(make["inputSchema"]["required"], json!(["text", "presenter"]));
        assert_eq!(
            make["inputSchema"]["properties"]["mode"]["enum"],
            json!(["photo", "twin"])
        );
    }

    #[test]
    fn make_video_validation_gives_text_errors() {
        let empty = parse_make_video(&json!({ "text": "   ", "presenter": "test-presenter" })).unwrap_err();
        assert!(empty.contains("text is required"), "{empty}");

        let no_presenter =
            parse_make_video(&json!({ "text": "Hello.", "presenter": "" })).unwrap_err();
        assert!(no_presenter.contains("presenter is required"), "{no_presenter}");

        let bad_mode =
            parse_make_video(&json!({ "text": "Hello.", "presenter": "test-presenter", "mode": "video" }))
                .unwrap_err();
        assert!(bad_mode.contains("photo"), "{bad_mode}");

        let bad_captions = parse_make_video(&json!({
            "text": "Hello.", "presenter": "test-presenter", "captions": "yes"
        }))
        .unwrap_err();
        assert!(bad_captions.contains("true or false"), "{bad_captions}");

        let twin_bg = parse_make_video(&json!({
            "text": "Hello.", "presenter": "test-presenter", "mode": "twin", "background": "hall.jpg"
        }))
        .unwrap_err();
        assert!(twin_bg.contains("photo mode"), "{twin_bg}");

        let too_long = parse_make_video(&json!({
            "text": "x".repeat(5001), "presenter": "test-presenter"
        }))
        .unwrap_err();
        assert!(too_long.contains("5000"), "{too_long}");
    }

    #[test]
    fn make_video_defaults_apply() {
        let a = parse_make_video(&json!({ "text": "Hello.", "presenter": "test-presenter" })).unwrap();
        assert_eq!(a.mode, "photo");
        assert_eq!(a.language, "English");
        assert!(a.captions);
        assert!(a.background.is_none());
        assert!(a.title.is_none());
        assert_eq!(a.text, "Hello.");
    }

    #[tokio::test]
    async fn make_video_maps_fields_to_the_api_body() {
        let (client, _, received) = mock_server().await;
        let text = client
            .make_video(&json!({
                "text": "This video was made through MCP.",
                "presenter": "test-presenter",
                "mode": "photo",
                "language": "Spanish",
                "captions": false,
                "background": "hall.jpg",
                "title": "MCP test"
            }))
            .await
            .unwrap();
        assert!(text.contains("test-job-abc123"), "{text}");
        assert!(text.contains("3-7 minutes"), "{text}");

        let body = received.lock().unwrap().clone().unwrap();
        assert_eq!(body["script_text"], json!("This video was made through MCP."));
        assert_eq!(body["profile_id"], json!("test-presenter"));
        assert_eq!(body["mode"], json!("photo"));
        assert_eq!(body["language"], json!("Spanish"));
        assert_eq!(body["captions"], json!(false));
        assert_eq!(body["bg_mode"], json!("custom:hall.jpg"));
        assert_eq!(body["title"], json!("MCP test"));
    }

    #[tokio::test]
    async fn no_app_on_the_port_gives_the_not_running_text() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let client = McpHttp::new(port);
        let err = client.list_presenters().await.unwrap_err();
        assert_eq!(
            err,
            format!("CivicAvatar is not running on port {port}. Start the CivicAvatar app first.")
        );
    }

    #[tokio::test]
    async fn job_result_on_an_unfinished_job_says_so() {
        let (client, _, _) = mock_server().await;
        let text = client.job_result(&json!({ "job_id": "running-job" })).await.unwrap();
        assert!(text.contains("not finished yet"), "{text}");
        assert!(text.contains("RUNNING"), "{text}");
        assert!(text.contains("job_status"), "{text}");
    }

    fn assert_no_polling_hint(text: &str) {
        let lower = text.to_lowercase();
        assert!(!lower.contains("poll"), "must not suggest polling: {text}");
        assert!(!lower.contains("wait"), "must not suggest waiting: {text}");
        assert!(!lower.contains("until it"), "must not ask to retry until: {text}");
    }

    #[tokio::test]
    async fn job_result_on_a_failed_job_reports_the_error_and_no_polling() {
        let (client, _, _) = mock_server().await;
        let text = client.job_result(&json!({ "job_id": "failed-job" })).await.unwrap();
        assert!(text.contains("FAILED"), "{text}");
        assert!(text.contains("ffmpeg exited with code 1"), "{text}");
        assert!(text.contains("ended without a video"), "{text}");
        assert_no_polling_hint(&text);
    }

    #[tokio::test]
    async fn job_result_on_a_cancelled_job_reports_the_error_and_no_polling() {
        let (client, _, _) = mock_server().await;
        let text = client.job_result(&json!({ "job_id": "cancelled-job" })).await.unwrap();
        assert!(text.contains("CANCELLED"), "{text}");
        assert!(text.contains("Cancelled by the person"), "{text}");
        assert!(text.contains("ended without a video"), "{text}");
        assert_no_polling_hint(&text);
    }

    #[tokio::test]
    async fn job_status_on_failed_and_cancelled_jobs_does_not_suggest_waiting() {
        let (client, _, _) = mock_server().await;
        for (id, status, err) in [
            ("failed-job", "FAILED", "ffmpeg exited with code 1"),
            ("cancelled-job", "CANCELLED", "Cancelled by the person"),
        ] {
            let text = client.job_status(&json!({ "job_id": id })).await.unwrap();
            assert!(text.contains(status), "{text}");
            assert!(text.contains(err), "{text}");
            assert!(text.contains("ended without a video"), "{text}");
            assert_no_polling_hint(&text);
        }
    }

    #[tokio::test]
    async fn job_result_lists_existing_video_and_captions_paths() {
        let (client, _, _) = mock_server().await;
        let text = client.job_result(&json!({ "job_id": "done-job" })).await.unwrap();
        assert!(text.contains("done-job.mp4"), "{text}");
        assert!(text.contains("done-job.srt"), "{text}");
        assert!(!text.contains("done-job.vtt"), "{text}");
        assert!(text.contains("Files on this computer"), "{text}");
    }

    #[tokio::test]
    async fn job_status_reports_stage_and_progress() {
        let (client, _, _) = mock_server().await;
        let text = client.job_status(&json!({ "job_id": "running-job" })).await.unwrap();
        assert!(text.contains("status: RUNNING"), "{text}");
        assert!(text.contains("Rendering chunk 2 of 6"), "{text}");
        assert!(text.contains("35.0%"), "{text}");
    }

    #[tokio::test]
    async fn json_rpc_initialize_and_notifications() {
        let (client, _, _) = mock_server().await;
        let init = handle_line(
            &client,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}"#,
        )
        .await
        .unwrap();
        let v: Value = serde_json::from_str(&init).unwrap();
        assert_eq!(v["result"]["protocolVersion"], json!("2024-11-05"));
        assert!(v["result"]["capabilities"]["tools"].is_object());
        assert_eq!(v["result"]["serverInfo"]["name"], json!("civic-avatar"));

        assert!(handle_line(
            &client,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
        )
        .await
        .is_none());

        let ping = handle_line(&client, r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#)
            .await
            .unwrap();
        let v: Value = serde_json::from_str(&ping).unwrap();
        assert_eq!(v["id"], json!(2));
        assert_eq!(v["result"], json!({}));
    }

    #[tokio::test]
    async fn tool_call_errors_are_content_not_crashes() {
        let (client, _, _) = mock_server().await;
        let reply = handle_line(
            &client,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"make_video","arguments":{"text":"","presenter":"test-presenter"}}}"#,
        )
        .await
        .unwrap();
        let v: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(v["result"]["isError"], json!(true));
        assert!(v["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("text is required"));

        let bad = handle_line(&client, "not json").await.unwrap();
        let v: Value = serde_json::from_str(&bad).unwrap();
        assert_eq!(v["error"]["code"], json!(-32700));

        let unknown = handle_line(
            &client,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"nope","arguments":{}}}"#,
        )
        .await
        .unwrap();
        let v: Value = serde_json::from_str(&unknown).unwrap();
        assert_eq!(v["error"]["code"], json!(-32602));
    }

    #[test]
    fn port_comes_from_the_port_argument() {
        let args = vec![
            "civic-avatar.exe".to_string(),
            "mcp".to_string(),
            "--port".to_string(),
            "8808".to_string(),
        ];
        assert_eq!(port_from_args(&args), 8808);
        let args = vec![
            "civic-avatar.exe".to_string(),
            "mcp".to_string(),
            "--port=8810".to_string(),
        ];
        assert_eq!(port_from_args(&args), 8810);
    }
}
