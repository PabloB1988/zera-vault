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
    apply_tags, collect_markdown, extract_tags, render_template, sanitize_note_name,
    timestamp_slug, write_frontmatter,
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

#[derive(Deserialize)]
struct CapturePayload {
    content: String,
}

#[derive(Deserialize)]
struct ReclassifyPayload {
    path: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    folder: String,
}

#[derive(Deserialize)]
struct Classification {
    #[serde(default)]
    title: String,
    #[serde(default)]
    folder: String,
    #[serde(default)]
    tags: Vec<String>,
}

#[derive(Serialize)]
struct CaptureResponse {
    path: String,
    folder: String,
    tags: Vec<String>,
    classified: bool,
}

#[derive(Serialize)]
struct ReclassifyResponse {
    path: String,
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

/// Normaliza una carpeta propuesta por la IA: una o varias componentes limpias, sin `..`.
fn sanitize_folder(value: &str) -> String {
    value
        .replace('\\', "/")
        .split('/')
        .map(str::trim)
        .filter(|part| !part.is_empty() && *part != "." && *part != "..")
        .take(3)
        .map(|part| sanitize_note_name(part))
        .collect::<Vec<_>>()
        .join("/")
}

/// Nombre único dentro de una carpeta (o en la raíz si la carpeta está vacía).
fn unique_in_folder(root: &StdPath, folder: &str, stem: &str) -> ApiResult<String> {
    let target = |name: &str| {
        if folder.is_empty() {
            name.to_string()
        } else {
            format!("{folder}/{name}")
        }
    };
    let base = format!("{stem}.md");
    if !safe_path(root, &target(&base))?.exists() {
        return Ok(target(&base));
    }
    for index in 1..1000 {
        let name = format!("{stem}-{index}.md");
        if !safe_path(root, &target(&name))?.exists() {
            return Ok(target(&name));
        }
    }
    Err(err(
        StatusCode::CONFLICT,
        "No se encontró un nombre disponible en la carpeta",
    ))
}

/// Llama a OmniRoute de forma bloqueante (el llamador debe usar spawn_blocking).
fn call_ai_blocking(state: &AppState, prompt: &str) -> ApiResult<String> {
    if state.ai_key.is_empty() {
        return Err(err(
            StatusCode::SERVICE_UNAVAILABLE,
            "Falta la clave de OmniRoute en el servidor",
        ));
    }
    notes_core::ai::call_ai(
        state.ai_base.as_ref(),
        state.ai_key.as_ref(),
        state.ai_model.as_ref(),
        prompt,
    )
    .map_err(|e| err(StatusCode::BAD_GATEWAY, e))
}

/// Extrae un objeto JSON de una respuesta de IA que puede venir entre ``` y con texto alrededor.
fn parse_classification(raw: &str) -> Option<Classification> {
    let json = raw
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    let start = json.find('{')?;
    let end = json.rfind('}')? + 1;
    if end <= start {
        return None;
    }
    serde_json::from_str(&json[start..end]).ok()
}

fn classification_prompt(content: &str) -> String {
    let excerpt: String = content.chars().take(2500).collect();
    format!(
        "Clasifica la nota siguiente. Responde SOLO con JSON válido, sin explicación ni markdown, \
         con este formato exacto: {{\"title\":\"título corto\",\"folder\":\"categoría\",\"tags\":[\"etiqueta1\",\"etiqueta2\"]}}.\n\
         Reglas: usa español; crea entre 2 y 4 etiquetas libres según el contenido (sin #); \
         la carpeta es una categoría breve de una sola palabra (por ejemplo Biblia, App, Ideas, Personal, Trabajo); \
         el título resume la nota en pocas palabras.\n\nNota:\n---\n{excerpt}\n---"
    )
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

/// Captura rápida: guarda una nota suelta y la clasifica con IA (carpeta + etiquetas libres).
async fn capture(
    State(state): State<AppState>,
    Json(payload): Json<CapturePayload>,
) -> ApiResult<Json<CaptureResponse>> {
    let raw = payload.content.trim();
    if raw.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "Escribe una nota"));
    }
    let prompt = classification_prompt(raw);
    let classified = tokio::task::spawn_blocking({
        let state = state.clone();
        move || call_ai_blocking(&state, &prompt)
    })
    .await
    .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, format!("IA: {e}")))?
    .ok()
    .and_then(|text| parse_classification(&text));
    let was_classified = classified.is_some();

    let (title, folder, tags) = match classified {
        Some(c) => {
            let title = c
                .title
                .trim()
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .trim_matches('#')
                .trim()
                .to_string();
            let title = if title.is_empty() {
                format!("Nota {}", timestamp_slug())
            } else {
                title
            };
            let folder = sanitize_folder(&c.folder);
            let tags: Vec<String> = c
                .tags
                .iter()
                .flat_map(|tag| tag.split(','))
                .map(|tag| tag.trim().trim_start_matches('#').trim().to_string())
                .filter(|tag| !tag.is_empty())
                .take(6)
                .collect();
            (title, folder, tags)
        }
        None => (
            format!("Nota {}", timestamp_slug()),
            "inbox".to_string(),
            vec!["inbox".to_string()],
        ),
    };

    let lines: Vec<&str> = raw.lines().collect();
    let skip = usize::from(lines.first().is_some_and(|line| line.trim_start().starts_with('#')));
    let body = lines[skip..].join("\n").trim().to_string();
    let mut content = if body.is_empty() {
        format!("# {title}\n")
    } else {
        format!("# {title}\n\n{body}\n")
    };
    content = write_frontmatter(
        &content,
        &[("title", title.clone()), ("carpeta", folder.clone())],
    );
    content = apply_tags(&content, &tags);

    let stem = sanitize_note_name(&title);
    let relative = unique_in_folder(&state.vault, &folder, &stem)?;
    write_note(&state.vault, &relative, &content)?;
    let tags = extract_tags(&content);
    Ok(Json(CaptureResponse {
        path: relative,
        folder,
        tags,
        classified: was_classified,
    }))
}

/// Reclasificación manual: cambia etiquetas y/o carpeta de una nota existente.
async fn reclassify(
    State(state): State<AppState>,
    Json(payload): Json<ReclassifyPayload>,
) -> ApiResult<Json<ReclassifyResponse>> {
    let note = read_note(&state.vault, &payload.path)?;
    let folder = sanitize_folder(&payload.folder);
    let old_name = StdPath::new(&payload.path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("Nota.md");
    let stem = old_name.strip_suffix(".md").unwrap_or(old_name);
    let stem = sanitize_note_name(stem);

    let mut content = apply_tags(&note.content, &payload.tags);
    content = write_frontmatter(&content, &[("carpeta", folder.clone())]);
    let target = unique_in_folder(&state.vault, &folder, &stem)?;
    write_note(&state.vault, &target, &content)?;
    if target != payload.path {
        let old_path = safe_path(&state.vault, &payload.path)?;
        fs::remove_file(&old_path).map_err(|e| {
            err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("No se pudo mover la nota: {e}"),
            )
        })?;
    }
    Ok(Json(ReclassifyResponse { path: target }))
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
        .route("/capture", post(capture))
        .route("/reclassify", post(reclassify))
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
