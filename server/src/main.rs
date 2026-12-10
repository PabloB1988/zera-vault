//! Zera server: API HTTP para la bóveda Markdown.
//! La autenticación es Bearer y el token se lee desde ZERA_AUTH_TOKEN.

use axum::{
    Json, Router,
    extract::{Path, Request, State},
    http::{
        StatusCode,
        header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE},
    },
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use notes_core::git::{self, GitCommit};
use notes_core::vault::{
    collect_markdown, extract_tags, render_template, sanitize_note_name, timestamp_slug,
};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    net::SocketAddr,
    path::{Component, Path as StdPath, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone)]
struct AppState {
    vault: Arc<PathBuf>,
    token: Arc<String>,
    ai_key: Arc<String>,
    ai_base: Arc<String>,
    ai_model: Arc<String>,
}

#[derive(Debug)]
struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(serde_json::json!({ "error": self.1 }))).into_response()
    }
}

type ApiResult<T> = Result<T, ApiError>;

fn err(status: StatusCode, message: impl Into<String>) -> ApiError {
    ApiError(status, message.into())
}

#[derive(Serialize)]
struct NoteMeta {
    path: String,
    title: String,
    tags: Vec<String>,
    size: u64,
}

#[derive(Serialize)]
struct NoteContent {
    path: String,
    content: String,
}

#[derive(Deserialize)]
struct NotePayload {
    content: String,
}

#[derive(Deserialize)]
struct CreatePayload {
    name: String,
    #[serde(default)]
    template: Option<String>,
}

#[derive(Deserialize)]
struct SearchPayload {
    query: String,
}

#[derive(Deserialize)]
struct CommitPayload {
    message: String,
}

#[derive(Deserialize)]
struct AiPayload {
    prompt: String,
    #[serde(default)]
    model: Option<String>,
}

#[derive(Serialize)]
struct AiResponse {
    text: String,
}

fn safe_path(root: &StdPath, relative: &str) -> ApiResult<PathBuf> {
    if relative.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "Ruta vacía"));
    }
    let input = StdPath::new(relative);
    if input.is_absolute() {
        return Err(err(StatusCode::BAD_REQUEST, "La ruta debe ser relativa"));
    }
    for component in input.components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            _ => return Err(err(StatusCode::BAD_REQUEST, "Ruta no permitida")),
        }
    }
    let root_canon = fs::canonicalize(root)
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, format!("Bóveda: {e}")))?;
    let mut resolved = root_canon.clone();
    for component in input.components() {
        if matches!(component, Component::CurDir) {
            continue;
        }
        resolved.push(component.as_os_str());
        if resolved.exists() {
            resolved = fs::canonicalize(&resolved)
                .map_err(|e| err(StatusCode::BAD_REQUEST, format!("Ruta: {e}")))?;
            if !resolved.starts_with(&root_canon) {
                return Err(err(StatusCode::BAD_REQUEST, "Ruta fuera de la bóveda"));
            }
        }
    }
    Ok(resolved)
}

fn title_of(content: &str, path: &StdPath) -> String {
    let body = notes_core::vault::parse_frontmatter(content).1;
    for line in body.lines() {
        let trimmed = line.trim();
        if let Some(title) = trimmed.strip_prefix("# ") {
            let title = title.trim().trim_matches('#').trim();
            if !title.is_empty() {
                return title.to_string();
            }
        }
    }
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Nota".to_string())
}

fn list_metas(root: &StdPath) -> ApiResult<Vec<NoteMeta>> {
    let mut files = Vec::new();
    collect_markdown(root, &mut files);
    let mut metas = Vec::with_capacity(files.len());
    for file in files {
        let relative = file
            .strip_prefix(root)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        let content = fs::read_to_string(&file).map_err(|e| {
            err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("{relative}: {e}"),
            )
        })?;
        metas.push(NoteMeta {
            path: relative,
            title: title_of(&content, &file),
            tags: extract_tags(&content),
            size: content.len() as u64,
        });
    }
    metas.sort_by(|a, b| b.path.cmp(&a.path));
    Ok(metas)
}

fn read_note(root: &StdPath, relative: &str) -> ApiResult<NoteContent> {
    let path = safe_path(root, relative)?;
    let content = fs::read_to_string(&path).map_err(|e| {
        err(
            StatusCode::NOT_FOUND,
            format!("No se pudo leer la nota: {e}"),
        )
    })?;
    Ok(NoteContent {
        path: relative.to_string(),
        content,
    })
}

fn write_note(root: &StdPath, relative: &str, content: &str) -> ApiResult<()> {
    let path = safe_path(root, relative)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, format!("Carpeta: {e}")))?;
    }
    fs::write(&path, content).map_err(|e| {
        err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("No se pudo guardar: {e}"),
        )
    })
}

fn unique_relative(root: &StdPath, stem: &str) -> ApiResult<String> {
    let base = format!("{stem}.md");
    let candidate = safe_path(root, &base)?;
    if !candidate.exists() {
        return Ok(base);
    }
    for index in 1..1000 {
        let name = format!("{stem}-{index}.md");
        if !safe_path(root, &name)?.exists() {
            return Ok(name);
        }
    }
    Err(err(
        StatusCode::CONFLICT,
        "No se encontró un nombre disponible",
    ))
}

const INDEX_HTML: &str = include_str!("web/index.html");
const APP_JS: &str = include_str!("web/app.js");
const STYLE_CSS: &str = include_str!("web/style.css");
const MANIFEST: &str = include_str!("web/manifest.webmanifest");
const SW_JS: &str = include_str!("web/sw.js");

async fn index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

fn asset(body: &'static str, content_type: &'static str) -> Response {
    (
        [(CONTENT_TYPE, content_type), (CACHE_CONTROL, "no-cache")],
        body,
    )
        .into_response()
}

async fn app_js() -> Response {
    asset(APP_JS, "text/javascript; charset=utf-8")
}

async fn style_css() -> Response {
    asset(STYLE_CSS, "text/css; charset=utf-8")
}

async fn manifest() -> Response {
    asset(MANIFEST, "application/manifest+json")
}

async fn sw_js() -> Response {
    asset(SW_JS, "text/javascript; charset=utf-8")
}

async fn health(State(state): State<AppState>) -> Json<serde_json::Value> {
    let notes = list_metas(&state.vault).map(|v| v.len()).unwrap_or(0);
    Json(serde_json::json!({
        "ok": true,
        "service": "zera-server",
        "notes": notes,
    }))
}

async fn list_notes(State(state): State<AppState>) -> ApiResult<Json<Vec<NoteMeta>>> {
    Ok(Json(list_metas(&state.vault)?))
}

async fn get_note(
    State(state): State<AppState>,
    Path(relative): Path<String>,
) -> ApiResult<Json<NoteContent>> {
    Ok(Json(read_note(&state.vault, &relative)?))
}

async fn save_note(
    State(state): State<AppState>,
    Path(relative): Path<String>,
    Json(payload): Json<NotePayload>,
) -> ApiResult<Json<serde_json::Value>> {
    write_note(&state.vault, &relative, &payload.content)?;
    Ok(Json(serde_json::json!({ "saved": relative })))
}

async fn create_note(
    State(state): State<AppState>,
    Json(payload): Json<CreatePayload>,
) -> ApiResult<Json<NoteContent>> {
    let stem = sanitize_note_name(&payload.name);
    if stem.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "Nombre inválido"));
    }
    let relative = unique_relative(&state.vault, &stem)?;
    let content = if let Some(template) = payload.template.filter(|t| !t.is_empty()) {
        let template = sanitize_note_name(&template);
        let path = safe_path(&state.vault, &format!(".zera/templates/{template}.md"))?;
        let source = fs::read_to_string(&path).map_err(|e| {
            err(
                StatusCode::NOT_FOUND,
                format!("Plantilla no encontrada: {e}"),
            )
        })?;
        let (year, month, day) = today_ymd();
        render_template(
            &source,
            &[
                ("titulo", stem.clone()),
                ("fecha", format!("{year:04}-{month:02}-{day:02}")),
                ("dia", day.to_string()),
                ("mes", month.to_string()),
                ("anio", year.to_string()),
            ],
        )
    } else {
        format!("# {stem}\n\n")
    };
    write_note(&state.vault, &relative, &content)?;
    Ok(Json(NoteContent {
        path: relative,
        content,
    }))
}

async fn delete_note(
    State(state): State<AppState>,
    Path(relative): Path<String>,
) -> ApiResult<StatusCode> {
    let path = safe_path(&state.vault, &relative)?;
    fs::remove_file(&path).map_err(|e| {
        err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("No se pudo borrar: {e}"),
        )
    })?;
    Ok(StatusCode::NO_CONTENT)
}

async fn search(
    State(state): State<AppState>,
    Json(payload): Json<SearchPayload>,
) -> ApiResult<Json<Vec<NoteMeta>>> {
    let needle = payload.query.trim().to_lowercase();
    let notes = list_metas(&state.vault)?;
    if needle.is_empty() {
        return Ok(Json(notes));
    }
    let mut hits: Vec<NoteMeta> = Vec::new();
    for meta in notes {
        let haystack =
            format!("{} {} {}", meta.title, meta.path, meta.tags.join(" ")).to_lowercase();
        let content_match = read_note(&state.vault, &meta.path)
            .map(|note| note.content.to_lowercase().contains(&needle))
            .unwrap_or(false);
        if haystack.contains(&needle) || content_match {
            hits.push(meta);
        }
    }
    Ok(Json(hits))
}

async fn git_log(State(state): State<AppState>) -> Json<Vec<GitCommit>> {
    Json(git::log(&state.vault, 20))
}

async fn git_commit(
    State(state): State<AppState>,
    Json(payload): Json<CommitPayload>,
) -> ApiResult<Json<serde_json::Value>> {
    let message = if payload.message.trim().is_empty() {
        format!("Zera: guardado {}", timestamp_slug())
    } else {
        payload.message
    };
    let hash = git::commit(&state.vault, &message)
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(serde_json::json!({ "hash": hash })))
}

async fn ai_proxy(
    State(state): State<AppState>,
    Json(payload): Json<AiPayload>,
) -> ApiResult<Json<AiResponse>> {
    let prompt = payload.prompt.trim().to_string();
    if prompt.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "Falta la pregunta"));
    }
    if state.ai_key.is_empty() {
        return Err(err(
            StatusCode::SERVICE_UNAVAILABLE,
            "Falta la clave de OmniRoute en el servidor",
        ));
    }
    let base = state.ai_base.as_ref().clone();
    let key = state.ai_key.as_ref().clone();
    let model = payload
        .model
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| state.ai_model.as_ref().clone());
    let text =
        tokio::task::spawn_blocking(move || notes_core::ai::call_ai(&base, &key, &model, &prompt))
            .await
            .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, format!("IA: {e}")))?
            .map_err(|e| err(StatusCode::BAD_GATEWAY, e))?;
    Ok(Json(AiResponse { text }))
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

async fn auth(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let authorized = request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(|token| constant_time_eq(token.as_bytes(), state.token.as_bytes()))
        .unwrap_or(false);
    if !authorized {
        return err(StatusCode::UNAUTHORIZED, "Token inválido").into_response();
    }
    next.run(request).await
}

fn router(state: AppState) -> Router {
    let api = Router::new()
        .route("/notes", get(list_notes).post(create_note))
        .route(
            "/notes/{*path}",
            get(get_note).put(save_note).delete(delete_note),
        )
        .route("/search", post(search))
        .route("/git/log", get(git_log))
        .route("/git/commit", post(git_commit))
        .route("/ai", post(ai_proxy))
        .route_layer(middleware::from_fn_with_state(state.clone(), auth));
    Router::new()
        .route("/api/health", get(health))
        .nest("/api", api)
        .route("/", get(index))
        .route("/index.html", get(index))
        .route("/app.js", get(app_js))
        .route("/style.css", get(style_css))
        .route("/manifest.webmanifest", get(manifest))
        .route("/sw.js", get(sw_js))
        .with_state(state)
}

fn today_ymd() -> (i32, u32, u32) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    notes_core::vault::civil_from_days(secs.div_euclid(86_400))
}

#[tokio::main]
async fn main() {
    let vault = env::var("ZERA_VAULT").unwrap_or_else(|_| "./vault".to_string());
    let vault = fs::canonicalize(&vault).unwrap_or_else(|e| {
        eprintln!("No se pudo abrir la bóveda '{vault}': {e}");
        std::process::exit(1);
    });
    let token = env::var("ZERA_AUTH_TOKEN").unwrap_or_else(|_| {
        eprintln!("ZERA_AUTH_TOKEN no definido; se usa token de desarrollo");
        "zera-local-dev".to_string()
    });
    let bind: SocketAddr = env::var("ZERA_BIND")
        .unwrap_or_else(|_| "127.0.0.1:3000".to_string())
        .parse()
        .unwrap_or_else(|_| {
            eprintln!("ZERA_BIND inválido");
            std::process::exit(1);
        });
    let ai_base = env::var("OMNIROUTE_BASE_URL")
        .unwrap_or_else(|_| "https://omni.palito-77-216-139-36.sslip.io/api/v1".to_string());
    let ai_model = env::var("OMNIROUTE_MODEL").unwrap_or_else(|_| "auto/coding:free".to_string());
    let ai_key = env::var("OMNIROUTE_API_KEY").unwrap_or_default();
    if ai_key.is_empty() {
        eprintln!("OMNIROUTE_API_KEY no definido; /api/ai responderá 503");
    }
    let state = AppState {
        vault: Arc::new(vault),
        token: Arc::new(token),
        ai_key: Arc::new(ai_key),
        ai_base: Arc::new(ai_base),
        ai_model: Arc::new(ai_model),
    };
    let app = router(state);
    let listener = tokio::net::TcpListener::bind(bind).await.unwrap();
    println!("Zera API escuchando en http://{bind}");
    axum::serve(listener, app).await.unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_vault() -> PathBuf {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let count = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("zera-api-{nanos}-{count}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn safe_path_rejects_traversal() {
        let root = temp_vault();
        assert!(safe_path(&root, "../fuera.md").is_err());
        assert!(safe_path(&root, "/etc/passwd").is_err());
        assert!(safe_path(&root, "nota.md").is_ok());
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn notes_roundtrip_and_search() {
        let root = temp_vault();
        write_note(&root, "Prueba.md", "# Prueba\n\n#fe #gracia\n").unwrap();
        write_note(&root, "carpeta/Otra.md", "# Otra\n\nTexto de prueba\n").unwrap();
        let metas = list_metas(&root).unwrap();
        assert_eq!(metas.len(), 2);
        assert!(metas.iter().any(|m| m.title == "Prueba"));
        assert!(metas.iter().any(|m| m.tags.contains(&"gracia".to_string())));
        let note = read_note(&root, "carpeta/Otra.md").unwrap();
        assert!(note.content.contains("Texto de prueba"));
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn web_assets_are_embedded() {
        assert!(INDEX_HTML.contains("id=\"editor\""));
        assert!(APP_JS.contains("/api/ai"));
        assert!(STYLE_CSS.contains("color-scheme"));
        let manifest: serde_json::Value = serde_json::from_str(MANIFEST).unwrap();
        assert_eq!(manifest["name"], "Zera");
    }

    #[test]
    fn auth_uses_constant_time_compare() {
        assert!(constant_time_eq(b"token", b"token"));
        assert!(!constant_time_eq(b"token", b"tokeN"));
        assert!(!constant_time_eq(b"token", b"tokens"));
    }
}
