//! Multimodal and generative MLX lane for the LU Local API (`mlx/<id>`).
//!
//! Exposes the local Apple Silicon MLX and native media pipelines (MFLUX /
//! Diffusers image generation & editing, SeedVR2 upscaling, Apple Vision
//! subject cutout, Metal LaMa object erase, Qwen prompt enhancement, MLX Video /
//! LTX-2 / Wan 2.1 text-to-video, image-to-video & talking character audio-to-video,
//! ACE-Step 1.5 music generation, and TripoSR / Stable Fast 3D mesh generation)
//! through:
//!   1. OpenAI-compatible generative endpoints:
//!      - `POST /v1/images/generations`
//!      - `POST /v1/images/edits`
//!      - `POST /v1/videos/generations`
//!      - `POST /v1/audio/speech`
//!      - `POST /v1/audio/generations`
//!      - `POST /v1/3d/generations`
//!   2. Unified `POST /v1/responses` (JSON + SSE), `GET /v1/responses` (WebSocket),
//!      and `POST /v1/chat/completions` (JSON + SSE) when targeting `mlx/<model>`.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::State as AxumState;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tokio::sync::mpsc;

use super::local_api::{
    fehler, fehler_mit, jetzt_ms, koerper_abgelehnt, qualified_id, Koerper, Lane, Laufend,
    LocalApiState,
};

pub type MlxZukunft<'a> = Pin<Box<dyn Future<Output = Result<Value, String>> + Send + 'a>>;

/// What kind of generative or multimodal pipeline a model in the `mlx` lane runs.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MlxArt {
    #[default]
    Image,
    ImageEdit,
    ImageUpscale,
    ImageCutout,
    ImageErase,
    PromptEnhancer,
    Video,
    Music,
    Mesh3d,
}

impl MlxArt {
    pub fn primary_modality(self) -> &'static str {
        match self {
            MlxArt::Image
            | MlxArt::ImageEdit
            | MlxArt::ImageUpscale
            | MlxArt::ImageCutout
            | MlxArt::ImageErase => "image",
            MlxArt::PromptEnhancer => "text",
            MlxArt::Video => "video",
            MlxArt::Music => "audio",
            MlxArt::Mesh3d => "3d",
        }
    }

    pub fn call_item_type(self) -> &'static str {
        match self {
            MlxArt::Image
            | MlxArt::ImageEdit
            | MlxArt::ImageUpscale
            | MlxArt::ImageCutout
            | MlxArt::ImageErase => "image_generation_call",
            MlxArt::PromptEnhancer => "message",
            MlxArt::Video => "video_generation_call",
            MlxArt::Music => "audio_generation_call",
            MlxArt::Mesh3d => "mesh3d_generation_call",
        }
    }

    pub fn default_mime(self) -> &'static str {
        match self {
            MlxArt::Image
            | MlxArt::ImageEdit
            | MlxArt::ImageUpscale
            | MlxArt::ImageCutout
            | MlxArt::ImageErase => "image/png",
            MlxArt::PromptEnhancer => "text/plain",
            MlxArt::Video => "video/mp4",
            MlxArt::Music => "audio/wav",
            MlxArt::Mesh3d => "model/gltf-binary",
        }
    }

    pub fn input_modalities(self, modalities: &[String]) -> Vec<String> {
        match self {
            MlxArt::Image | MlxArt::PromptEnhancer | MlxArt::Music => vec!["text".to_string()],
            MlxArt::ImageEdit => vec!["text".to_string(), "image".to_string()],
            MlxArt::ImageUpscale | MlxArt::ImageCutout | MlxArt::ImageErase | MlxArt::Mesh3d => {
                vec!["image".to_string()]
            }
            MlxArt::Video => {
                let mut inputs = vec!["text".to_string()];
                inputs.extend(
                    ["image", "audio"]
                        .into_iter()
                        .filter(|input| modalities.iter().any(|m| m == input))
                        .map(str::to_string),
                );
                inputs
            }
        }
    }

    pub fn output_modalities(self) -> Vec<String> {
        match self {
            MlxArt::Image
            | MlxArt::ImageEdit
            | MlxArt::ImageUpscale
            | MlxArt::ImageCutout
            | MlxArt::ImageErase => vec!["image".to_string()],
            MlxArt::PromptEnhancer => vec!["text".to_string()],
            MlxArt::Video => vec!["video".to_string()],
            MlxArt::Music => vec!["audio".to_string()],
            MlxArt::Mesh3d => vec!["3d".to_string(), "image".to_string()],
        }
    }
}

/// Map common external/Studio/HuggingFace model aliases to the canonical LU MLX model id.
pub fn kanonische_mlx_id(raw: &str) -> &str {
    let trimmed = raw.trim();
    let nackt = trimmed.strip_prefix("mlx/").unwrap_or(trimmed);
    match nackt.to_ascii_lowercase().as_str() {
        "flux2-klein-4b" | "black-forest-labs/flux.2-klein-4b" => "flux-klein-4b",
        "qwen/qwen-image-edit-2511" | "qwen-image-edit-2511" | "qwen-edit-2511" | "qwen-image-edit" => {
            "qwen-image-edit"
        }
        "qwen/qwen-image-2512" => "qwen-image",
        "tongyi-mai/z-image-turbo" => "z-image-turbo",
        "black-forest-labs/flux.1-schnell" => "flux-schnell",
        "black-forest-labs/flux.1-dev" => "flux-dev",
        "prince-canuma/ltx-2.3-distilled" | "lightricks/ltx-2.3" | "ltx-2.3" => {
            "ltx-2-3-22b-distilled"
        }
        "prince-canuma/ltx-2-distilled" | "lightricks/ltx-2" | "ltx-2" => "ltx-2-19b-distilled",
        _ => nackt,
    }
}

/// Ordered candidate catalog IDs for external/Studio/HuggingFace model aliases.
///
/// Checks exact catalog IDs first (`flux2-klein-4b`, `flux-klein-4b`,
/// `qwen-image-2.1-8bit`, `ltx-2-3-22b-distilled`, `ltx-2.3-distilled`, `10eros-v1.5-dmd-hybrid-q8`,
/// etc.), then falls back to installed models of the same family when the exact quantization pack
/// is not cached locally.
pub fn mlx_alias_kandidaten(raw: &str) -> Vec<&'static str> {
    let trimmed = raw.trim();
    let nackt = trimmed.strip_prefix("mlx/").unwrap_or(trimmed);
    match nackt.to_ascii_lowercase().as_str() {
        "flux2-klein-4b" | "flux-klein-4b" | "black-forest-labs/flux.2-klein-4b" => vec![
            "flux-klein-4b",
            "flux2-klein-4b",
            "flux2-klein-4b-4bit",
            "qwen-image-2.1-turbo",
            "qwen-image-2.1-4bit",
            "qwen-image-2.1-8bit",
            "z-image-turbo-4bit",
            "z-image-turbo",
            "chroma1-hd",
            "juggernaut-xl-v9",
            "realvisxl-v5",
            "lustify-v7",
            "cyberrealistic-pony-v13",
            "realistic-vision-v51",
        ],
        "qwen/qwen-image-2512" | "qwen-image" => vec![
            "qwen-image",
            "qwen-image-2512-8bit",
            "qwen-image-2.1-8bit",
            "qwen-image-2.1-4bit",
            "chroma1-hd",
            "z-image-turbo",
        ],
        "tongyi-mai/z-image-turbo" | "z-image-turbo" => vec![
            "z-image-turbo",
            "z-image-turbo-8bit",
            "z-image-turbo-4bit",
            "flux2-klein-4b",
            "chroma1-hd",
        ],
        "prince-canuma/ltx-2.3-distilled"
        | "lightricks/ltx-2.3"
        | "ltx-2.3"
        | "ltx-2-3-22b-distilled"
        | "ltx-2.3-distilled" => vec![
            "ltx-2-3-22b-distilled",
            "ltx-2.3-distilled",
            "10eros-v1.5-dmd-hybrid-q8",
            "ltx23-10eros",
            "ltx-2.3-q8",
            "ltx-2.3-q4",
            "wan22-t2v-a14b",
            "wan21-t2v-14b",
        ],
        "prince-canuma/ltx-2-distilled"
        | "lightricks/ltx-2"
        | "ltx-2"
        | "ltx-2-19b-distilled"
        | "ltx-2-distilled" => vec![
            "ltx-2-19b-distilled",
            "ltx-2-distilled",
            "10eros-v1.5-dmd-hybrid-q8",
            "ltx23-10eros",
            "ltx-2.3-q4",
            "wan21-t2v-14b",
        ],
        _ => Vec::new(),
    }
}

/// Find an installed MLX model by exact ID, canonical alias, or family fallback.
pub fn mlx_modell_finden<'a>(installiert: &'a [MlxModell], raw: &str) -> Option<&'a MlxModell> {
    let trimmed = raw.trim();
    let nackt = trimmed.strip_prefix("mlx/").unwrap_or(trimmed);
    let kanon = kanonische_mlx_id(trimmed);
    if let Some(m) = installiert
        .iter()
        .find(|m| m.id == nackt || m.id == kanon || qualified_id(Lane::Mlx, &m.id) == trimmed)
    {
        return Some(m);
    }
    for cand in mlx_alias_kandidaten(trimmed) {
        if let Some(m) = installiert.iter().find(|m| m.id == cand) {
            return Some(m);
        }
    }
    None
}

/// Within an endpoint's preferred kinds, exact IDs win and aliases follow kind order.
fn mlx_modell_finden_fuer_arten<'a>(
    installiert: &'a [MlxModell],
    raw: &str,
    bevorzugt: &[MlxArt],
) -> Option<&'a MlxModell> {
    let raw = raw.trim();
    let id = raw.strip_prefix("mlx/").unwrap_or(raw);
    if let Some(m) = installiert
        .iter()
        .find(|m| m.id == id && bevorzugt.contains(&m.kind))
    {
        return Some(m);
    }

    let canonical_id = kanonische_mlx_id(raw);
    let alias_ids = mlx_alias_kandidaten(raw);
    bevorzugt.iter().find_map(|kind| {
        std::iter::once(canonical_id)
            .chain(alias_ids.iter().copied())
            .find_map(|candidate| installiert.iter().find(|m| m.kind == *kind && m.id == candidate))
    })
}

const MAX_VIDEO_ARTIFACTS: usize = 8;

type VideoArtifactStore = std::sync::Mutex<std::collections::VecDeque<(String, Vec<u8>)>>;

fn video_artifact_store() -> &'static VideoArtifactStore {
    static STORE: std::sync::OnceLock<VideoArtifactStore> = std::sync::OnceLock::new();
    STORE.get_or_init(|| std::sync::Mutex::new(std::collections::VecDeque::new()))
}

fn speichere_video_artefakt(b64: &str) -> Option<String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(strip_data_url_prefix(b64))
        .ok()?;
    if bytes.is_empty() {
        return None;
    }
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let id = format!(
        "vid_{}_{}.mp4",
        jetzt_ms(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    );
    if let Ok(mut q) = video_artifact_store().lock() {
        while q.len() >= MAX_VIDEO_ARTIFACTS {
            q.pop_front();
        }
        q.push_back((id.clone(), bytes));
    }
    Some(id)
}

/// One installed or ready MLX generative/multimodal model exposed in `/v1/models`.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct MlxModell {
    pub id: String,
    pub kind: MlxArt,
    pub modality: String,
    pub modalities: Vec<String>,
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit_images: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_sampling: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_loras: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_strength: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_mask: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_steps: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_guidance: Option<f64>,
}

/// Trait abstracting the MLX and media backends so router unit tests can plug
/// in deterministic fakes while the desktop app uses `AppMlx`.
pub trait MlxHost: Send + Sync {
    /// Every installed MLX / local generative model on this machine.
    fn installiert(&self) -> Vec<MlxModell>;
    /// LoRA catalog entries, named relative to the engine's LoRA folder.
    fn installierte_loras(&self) -> Vec<Value> {
        Vec::new()
    }
    /// Run an image generation, edit, upscale, cutout, erase, or prompt enhancer.
    fn bild(&self, art: MlxArt, args: Value) -> MlxZukunft<'_>;
    /// Extract only from a clip staged by the server, never a caller's path.
    fn swap_first_frame(&self, video: &std::path::Path) -> Result<std::path::PathBuf, String> {
        crate::commands::video::first_frame(video)
    }
    /// Run a video generation (`video_generate`) to completion and return `{ video_base64, ... }`.
    fn video(&self, args: Value) -> MlxZukunft<'_>;
    /// Run a music/audio generation (`music_generate`) to completion and return `{ audio_base64, ... }`.
    fn audio(&self, args: Value) -> MlxZukunft<'_>;
    /// Run a 3D mesh generation (`mesh3d_generate`) to completion and return `{ mesh_base64, ... }`.
    fn mesh3d(&self, args: Value) -> MlxZukunft<'_>;
}

/// Strip an optional `data:<mime>;base64,` prefix from a base64 payload.
pub fn strip_data_url_prefix(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.starts_with("data:") {
        if let Some((_, b64)) = trimmed.split_once(";base64,") {
            return b64.trim();
        }
        if let Some((_, after_comma)) = trimmed.split_once(',') {
            return after_comma.trim();
        }
    }
    trimmed
}

/// Stage a base64 or `data:` URL image into `start-images/` so the local media
/// engines (`mlx_generate`, `mlx_cutout`, `mlx_erase`, `mlx_upscale`, `video_generate`,
/// `mesh3d_generate`) can read it within their canonical directory jail.
pub fn stage_bild_wert(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Image payload is empty.".to_string());
    }
    let clean_b64 = strip_data_url_prefix(trimmed);
    if let Ok(v) = crate::commands::media_cmds::video_stage_start_image(json!({ "data": clean_b64 }))
    {
        if let Some(p) = v.get("path").and_then(Value::as_str) {
            return Ok(p.to_string());
        }
    }
    // Fallback for valid base64 payloads without a full PNG/JPG/WebP header in synthetic tests:
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(clean_b64)
        .map_err(|_| "The image payload is not valid base64.".to_string())?;
    if bytes.is_empty() {
        return Err("The decoded image is empty.".to_string());
    }
    let dir = crate::commands::mlx_cutout::staged_images_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Could not create staged images folder: {}", crate::os_error::english(&e)))?;
    use sha2::{Digest, Sha256};
    let hash: String = Sha256::digest(&bytes)
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect();
    let path = dir.join(format!("{hash}.png"));
    if !path.is_file() {
        std::fs::write(&path, &bytes)
            .map_err(|e| format!("Could not stage image on disk: {}", crate::os_error::english(&e)))?;
    }
    Ok(path.to_string_lossy().to_string())
}

/// Stage a base64 or `data:` URL audio clip into `voices/` for Talking Character runs.
pub fn stage_audio_wert(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Audio payload is empty.".to_string());
    }
    let clean_b64 = strip_data_url_prefix(trimmed);
    if let Ok(v) = crate::commands::media_cmds::video_stage_voice(json!({ "data": clean_b64 })) {
        if let Some(p) = v.get("path").and_then(Value::as_str) {
            return Ok(p.to_string());
        }
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(clean_b64)
        .map_err(|_| "The audio payload is not valid base64.".to_string())?;
    if bytes.is_empty() {
        return Err("The decoded audio is empty.".to_string());
    }
    let dir = crate::commands::video::outputs_root().join("voices");
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Could not create staged voices folder: {}", crate::os_error::english(&e)))?;
    use sha2::{Digest, Sha256};
    let hash: String = Sha256::digest(&bytes)
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect();
    let path = dir.join(format!("{hash}.wav"));
    if !path.is_file() {
        std::fs::write(&path, &bytes)
            .map_err(|e| format!("Could not stage audio on disk: {}", crate::os_error::english(&e)))?;
    }
    Ok(path.to_string_lossy().to_string())
}

/// Parse OpenAI `"WIDTHxHEIGHT"` size strings (e.g. `"1024x1024"`, `"1280x720"`)
/// alongside explicit `width` and `height` integers and optional `aspect_ratio`.
pub fn groesse_lesen_mit_ratio(
    size: Option<&str>,
    width: Option<u32>,
    height: Option<u32>,
    aspect_ratio: Option<&str>,
) -> (Option<u32>, Option<u32>) {
    if matches!(aspect_ratio.map(str::trim), Some("source" | "auto" | "original")) {
        return (None, None);
    }
    if width.is_some() || height.is_some() {
        return (width, height);
    }
    if let Some(r) = aspect_ratio.map(str::trim).filter(|s| !s.is_empty()) {
        let dims = match r {
            "16:9" => Some((1280, 720)),
            "9:16" => Some((720, 1280)),
            "4:3" => Some((1152, 864)),
            "3:4" => Some((864, 1152)),
            "3:2" => Some((1248, 832)),
            "2:3" => Some((832, 1248)),
            "21:9" => Some((1344, 576)),
            "1:1" => Some((1024, 1024)),
            _ => None,
        };
        if let Some((w, h)) = dims {
            return (Some(w), Some(h));
        }
    }
    let Some(s) = size.map(str::trim).filter(|s| !s.is_empty()) else {
        return (None, None);
    };
    let Some((w, h)) = s.split_once('x').or_else(|| s.split_once('X')) else {
        return (None, None);
    };
    let w = w.trim().parse::<u32>().ok().filter(|v| *v > 0);
    let h = h.trim().parse::<u32>().ok().filter(|v| *v > 0);
    (w, h)
}

/// Extract an image string (base64 or data URL) from a JSON value that may be a
/// string or an object (`{"url": ...}`, `{"b64_json": ...}`, `{"data": ...}`, `{"image_url": ...}`).
fn bild_text_aus_json(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Object(o) => o
            .get("b64_json")
            .or_else(|| o.get("data"))
            .or_else(|| o.get("url"))
            .or_else(|| o.get("image_url"))
            .and_then(bild_text_aus_json),
        _ => None,
    }
}

/// Query the installed MLX models from `LocalApiState`.
pub async fn mlx_modelle(state: &LocalApiState) -> Vec<MlxModell> {
    let Some(host) = &state.mlx else {
        return Vec::new();
    };
    let h = Arc::clone(host);
    tokio::task::spawn_blocking(move || h.installiert())
        .await
        .unwrap_or_default()
}

/// Qwen-Image-Edit-2511 is a distinct model, including when requested by an alias.
pub(super) fn missing_qwen_edit_2511(installiert: &[MlxModell], requested: &str) -> Option<Box<Response>> {
    if kanonische_mlx_id(requested) != "qwen-image-edit" || mlx_modell_finden(installiert, requested).is_some() {
        return None;
    }
    Some(Box::new(fehler_mit(
        StatusCode::NOT_FOUND,
        "invalid_request_error",
        &format!(
            "Requested model '{requested}' requires the Qwen-Image-Edit-2511 MLX catalog entry ('qwen-image-edit'), which is not available. Call GET /v1/models for installed models."
        ),
        Some("model"),
        Some("model_not_found"),
    )))
}

/// Resolve an MLX model for a specific endpoint family (`erwartet`).
///
/// If `gewuenscht` is `None` or empty, selects the first installed model whose
/// `kind` is in `erwartet`. If `gewuenscht` names a model of another kind,
/// returns an `invalid_value` 400 error explaining the mismatch.
pub async fn mlx_modell_aufloesen(
    state: &LocalApiState,
    gewuenscht: Option<&str>,
    erwartet: &[MlxArt],
    endpoint_label: &str,
) -> Result<(Arc<dyn MlxHost>, MlxModell), Box<Response>> {
    let req = gewuenscht.unwrap_or("").trim();
    let installiert = mlx_modelle(state).await;
    if let Some(error) = missing_qwen_edit_2511(&installiert, req) {
        return Err(error);
    }
    let Some(host) = state.mlx.as_ref().filter(|_| !installiert.is_empty()).cloned() else {
        return Err(Box::new(fehler_mit(
            StatusCode::NOT_FOUND,
            "invalid_request_error",
            "The LU MLX lane currently reports no installed models on this machine. Install an MLX model in LU → Models or Create, then call GET /v1/models.",
            Some("model"),
            Some("lane_unavailable"),
        )));
    };

    if req.is_empty() {
        if let Some(m) = installiert.into_iter().find(|m| erwartet.contains(&m.kind)) {
            return Ok((host, m));
        }
        return Err(Box::new(fehler_mit(
            StatusCode::NOT_FOUND,
            "invalid_request_error",
            &format!(
                "No MLX model for {endpoint_label} is currently installed. Call GET /v1/models to see what is installed locally."
            ),
            Some("model"),
            Some("model_not_found"),
        )));
    }

    // Image stays available as a legacy fallback for edit requests.
    let bevorzugt = erwartet.strip_suffix(&[MlxArt::Image]).unwrap_or(erwartet);
    let Some(m) = (endpoint_label == "/v1/images/edits")
        .then(|| mlx_modell_finden_fuer_arten(&installiert, req, bevorzugt))
        .flatten()
        .or_else(|| mlx_modell_finden(&installiert, req))
        .cloned()
    else {
        return Err(Box::new(fehler_mit(
            StatusCode::NOT_FOUND,
            "invalid_request_error",
            &format!(
                "Unknown model '{req}'. Call GET /v1/models to see what is loaded locally."
            ),
            Some("model"),
            Some("model_not_found"),
        )));
    };

    if !erwartet.is_empty() && !erwartet.contains(&m.kind) {
        return Err(Box::new(fehler_mit(
            StatusCode::BAD_REQUEST,
            "invalid_request_error",
            &format!(
                "Model 'mlx/{}' is a '{}' model and cannot be used on {}.",
                m.id, m.modality, endpoint_label
            ),
            Some("model"),
            Some("invalid_value"),
        )));
    }

    Ok((host, m))
}

fn json_koerper_lesen(body: Koerper) -> Result<Map<String, Value>, Box<Response>> {
    let bytes = body.map_err(|err| Box::new(koerper_abgelehnt(err)))?;
    let val: Value = serde_json::from_slice(&bytes).map_err(|e| {
        Box::new(fehler_mit(
            StatusCode::BAD_REQUEST,
            "invalid_request_error",
            &format!("Body is not JSON: {e}"),
            None,
            Some("invalid_body"),
        ))
    })?;
    val.as_object().cloned().ok_or_else(|| {
        Box::new(fehler_mit(
            StatusCode::BAD_REQUEST,
            "invalid_request_error",
            "Body must be a JSON object.",
            None,
            Some("invalid_body"),
        ))
    })
}

fn pflicht_text<'a>(body: &'a Map<String, Value>, feld: &'static str) -> Result<&'a str, Box<Response>> {
    match body.get(feld).and_then(Value::as_str).map(str::trim) {
        Some(s) if !s.is_empty() => Ok(s),
        _ => Err(Box::new(fehler_mit(
            StatusCode::BAD_REQUEST,
            "invalid_request_error",
            &format!("Missing required parameter: '{feld}'."),
            Some(feld),
            Some("missing_required_parameter"),
        ))),
    }
}

#[cfg(test)]
#[test]
fn image_queue_pressure_is_retryable() {
    for msg in [super::mlx::queue::FULL, super::mlx::queue::TIMEOUT] {
        assert_eq!(laufzeit_fehler(msg).status(), StatusCode::TOO_MANY_REQUESTS);
    }
}

fn laufzeit_fehler(msg: &str) -> Response {
    if matches!(msg, super::mlx::queue::FULL | super::mlx::queue::TIMEOUT) {
        return fehler_mit(StatusCode::TOO_MANY_REQUESTS, "rate_limit_error", msg, None, Some("image_queue_busy"));
    }
    let lower = msg.to_ascii_lowercase();
    let status = if lower.contains("not installed") || lower.contains("unknown") {
        StatusCode::NOT_FOUND
    } else if lower.contains("already being") || lower.contains("wait for it to finish") || lower.contains("still finishing") {
        StatusCode::CONFLICT
    } else {
        StatusCode::BAD_REQUEST
    };
    fehler_mit(status, "api_error", msg, None, Some("upstream_error"))
}

// ---------------------------------------------------------------------------
// POST /v1/images/generations
// ---------------------------------------------------------------------------

pub async fn handle_images_generations(
    AxumState(state): AxumState<LocalApiState>,
    body: Koerper,
) -> Response {
    let map = match json_koerper_lesen(body) {
        Ok(m) => m,
        Err(r) => return *r,
    };
    let angefragt = map.get("model").and_then(Value::as_str).unwrap_or("").to_string();
    let nutzung = Arc::clone(&state.nutzung);
    let _waechter = nutzung.beginn(if angefragt.is_empty() { "mlx" } else { &angefragt });

    let prompt = match pflicht_text(&map, "prompt") {
        Ok(p) => p.to_string(),
        Err(r) => {
            nutzung.fehler();
            return *r;
        }
    };
    let (host, modell) = match mlx_modell_aufloesen(
        &state,
        map.get("model").and_then(Value::as_str),
        &[MlxArt::Image, MlxArt::ImageEdit],
        "/v1/images/generations",
    )
    .await
    {
        Ok(x) => x,
        Err(r) => {
            nutzung.fehler();
            return *r;
        }
    };

    let qualifiziert = qualified_id(Lane::Mlx, &modell.id);
    let (width, height) = groesse_lesen_mit_ratio(
        map.get("size").and_then(Value::as_str),
        map.get("width").and_then(Value::as_u64).map(|v| v as u32),
        map.get("height").and_then(Value::as_u64).map(|v| v as u32),
        map.get("aspect_ratio").or_else(|| map.get("aspectRatio")).and_then(Value::as_str),
    );
    let n = map
        .get("n")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .clamp(1, 4) as usize;
    let base_seed = map.get("seed").and_then(Value::as_u64);

    let mut data = Vec::with_capacity(n);
    for idx in 0..n {
        let mut args = json!({
            "model": modell.id,
            "prompt": prompt,
        });
        if let Some(neg) = map.get("negative_prompt").and_then(Value::as_str) {
            args["negative_prompt"] = json!(neg);
        }
        if let Some(steps) = map.get("steps").and_then(Value::as_u64) {
            args["steps"] = json!(steps);
        }
        if let Some(guidance) = map.get("guidance").and_then(Value::as_f64) {
            args["guidance"] = json!(guidance);
        }
        if let Some(s) = base_seed {
            args["seed"] = json!(s.wrapping_add(idx as u64));
        }
        if let Some(w) = width {
            args["width"] = json!(w);
        }
        if let Some(h) = height {
            args["height"] = json!(h);
        }
        if let Some(loras) = map.get("loras").filter(|v| v.is_array()) {
            args["loras"] = loras.clone();
        }
        match host.bild(modell.kind, args).await {
            Ok(res) => {
                let b64 = res
                    .get("image_base64")
                    .or_else(|| res.get("b64_json"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let mut item = json!({
                    "b64_json": b64,
                    "url": format!("data:image/png;base64,{b64}"),
                    "revised_prompt": prompt,
                });
                if let Some(w) = res.get("width").and_then(Value::as_u64).or(width.map(u64::from)) {
                    item["width"] = json!(w);
                }
                if let Some(h) = res.get("height").and_then(Value::as_u64).or(height.map(u64::from)) {
                    item["height"] = json!(h);
                }
                data.push(item);
            }
            Err(e) => {
                nutzung.fehler();
                return laufzeit_fehler(&e);
            }
        }
    }

    nutzung.zahlen(None);
    Json(json!({
        "created": jetzt_ms() / 1000,
        "model": qualifiziert,
        "data": data,
    }))
    .into_response()
}

// ---------------------------------------------------------------------------
// POST /v1/images/edits
// ---------------------------------------------------------------------------

pub async fn handle_images_edits(
    AxumState(state): AxumState<LocalApiState>,
    body: Koerper,
) -> Response {
    let map = match json_koerper_lesen(body) {
        Ok(m) => m,
        Err(r) => return *r,
    };
    let angefragt = map.get("model").and_then(Value::as_str).unwrap_or("").to_string();
    let nutzung = Arc::clone(&state.nutzung);
    let _waechter = nutzung.beginn(if angefragt.is_empty() { "mlx" } else { &angefragt });

    // Extract one or more input images (`image` or `images`).
    let mut rohe_bilder: Vec<String> = Vec::new();
    if let Some(img) = map.get("image").or_else(|| map.get("image_base64")).and_then(bild_text_aus_json) {
        rohe_bilder.push(img);
    }
    if let Some(arr) = map.get("images").and_then(Value::as_array) {
        for v in arr {
            if let Some(img) = bild_text_aus_json(v) {
                rohe_bilder.push(img);
            }
        }
    }
    if rohe_bilder.is_empty() {
        nutzung.fehler();
        return fehler_mit(
            StatusCode::BAD_REQUEST,
            "invalid_request_error",
            "Missing required parameter: 'image'. Send a base64 string or data:image/... URL in 'image' or 'images'.",
            Some("image"),
            Some("missing_required_parameter"),
        );
    }

    let mode_hint = map.get("mode").and_then(Value::as_str).unwrap_or("");
    if let Some(intent) = map.get("intent") {
        if intent != "edit" || !matches!(mode_hint, "" | "edit") {
            nutzung.fehler();
            return invalid_media_input("intent", "Use intent 'edit' for a prompt-guided image edit.");
        }
    }
    let model_hint = map.get("model").and_then(Value::as_str);
    let erlaubte_arten: &[MlxArt] = match mode_hint {
        "edit" => &[MlxArt::ImageEdit],
        "" if map.contains_key("intent") => &[MlxArt::ImageEdit],
        "cutout" | "remove_background" | "removebg" => &[MlxArt::ImageCutout],
        "erase" | "inpaint" => &[MlxArt::ImageErase, MlxArt::ImageEdit],
        "upscale" | "enhance" => &[MlxArt::ImageUpscale],
        _ => &[
            MlxArt::ImageEdit,
            MlxArt::ImageCutout,
            MlxArt::ImageErase,
            MlxArt::ImageUpscale,
            MlxArt::Image,
        ],
    };

    let (host, modell) = match mlx_modell_aufloesen(
        &state,
        model_hint,
        erlaubte_arten,
        "/v1/images/edits",
    )
    .await
    {
        Ok(x) => x,
        Err(r) => {
            nutzung.fehler();
            return *r;
        }
    };

    let qualifiziert = qualified_id(Lane::Mlx, &modell.id);
    let diffusion = modell.kind == MlxArt::ImageEdit && crate::commands::mlx::diffusers_editable(&modell.id);
    if diffusion && (rohe_bilder.len() != 1 || map.get("mask").and_then(bild_text_aus_json).is_some()) {
        nutzung.fehler();
        return fehler_mit(StatusCode::BAD_REQUEST, "invalid_request_error",
            "This model takes one unmasked source image.", Some("image"), Some("invalid_value"));
    }
    let mut staged_paths = Vec::with_capacity(rohe_bilder.len());
    for raw in rohe_bilder.iter().filter(|_| !diffusion) {
        match stage_bild_wert(raw) {
            Ok(p) => staged_paths.push(p),
            Err(e) => {
                nutzung.fehler();
                return fehler_mit(
                    StatusCode::BAD_REQUEST,
                    "invalid_request_error",
                    &e,
                    Some("image"),
                    Some("invalid_value"),
                );
            }
        }
    }

    let staged_mask = match map.get("mask").and_then(bild_text_aus_json) {
        Some(m) => match stage_bild_wert(&m) {
            Ok(p) => Some(p),
            Err(e) => {
                nutzung.fehler();
                return fehler_mit(
                    StatusCode::BAD_REQUEST,
                    "invalid_request_error",
                    &e,
                    Some("mask"),
                    Some("invalid_value"),
                );
            }
        },
        None => None,
    };

    let args = match modell.kind {
        MlxArt::ImageCutout => json!({
            "image": staged_paths[0],
        }),
        MlxArt::ImageErase => {
            let Some(mask_path) = staged_mask else {
                nutzung.fehler();
                return fehler_mit(
                    StatusCode::BAD_REQUEST,
                    "invalid_request_error",
                    "Missing required parameter: 'mask'. Object erase requires both 'image' and 'mask'.",
                    Some("mask"),
                    Some("missing_required_parameter"),
                );
            };
            let mut a = json!({
                "image": staged_paths[0],
                "mask": mask_path,
            });
            if let Some(f) = map.get("feather_px").or_else(|| map.get("featherPx")).and_then(Value::as_u64) {
                a["featherPx"] = json!(f);
            }
            a
        }
        MlxArt::ImageUpscale => {
            let scale = map
                .get("scale")
                .or_else(|| map.get("factor"))
                .and_then(Value::as_u64)
                .unwrap_or(2);
            let mut a = json!({
                "model": modell.id,
                "image": staged_paths[0],
                "scale": scale,
            });
            if let Some(s) = map.get("seed").and_then(Value::as_u64) {
                a["seed"] = json!(s);
            }
            a
        }
        _ => {
            let prompt = match pflicht_text(&map, "prompt") {
                Ok(p) => p,
                Err(r) => {
                    nutzung.fehler();
                    return *r;
                }
            };
            let (width, height) = groesse_lesen_mit_ratio(
                map.get("size").and_then(Value::as_str),
                map.get("width").and_then(Value::as_u64).map(|v| v as u32),
                map.get("height").and_then(Value::as_u64).map(|v| v as u32),
                map.get("aspect_ratio").or_else(|| map.get("aspectRatio")).and_then(Value::as_str),
            );
            let mut a = json!({
                "model": modell.id,
                "prompt": prompt,
                "image_base64": strip_data_url_prefix(&rohe_bilder[0]),
            });
            if let Some(neg) = map.get("negative_prompt").and_then(Value::as_str) {
                a["negative_prompt"] = json!(neg);
            }
            if let Some(loras) = map.get("loras").filter(|v| v.is_array()) {
                a["loras"] = loras.clone();
            }
            if modell.kind == MlxArt::ImageEdit && !diffusion {
                a["images"] = json!(staged_paths);
            }
            if let Some(m) = staged_mask {
                a["mask"] = json!(m);
            }
            if let Some(s) = map.get("strength").and_then(Value::as_f64) {
                a["strength"] = json!(s);
            }
            if let Some(steps) = map.get("steps").and_then(Value::as_u64) {
                a["steps"] = json!(steps);
            } else if map.get("lora_preset").and_then(Value::as_str) == Some("lightning") {
                a["steps"] = json!(8);
            }
            if let Some(guidance) = map.get("guidance").and_then(Value::as_f64) {
                a["guidance"] = json!(guidance);
            }
            if let Some(seed) = map.get("seed").and_then(Value::as_u64) {
                a["seed"] = json!(seed);
            }
            if let Some(res) = map.get("resolution").and_then(Value::as_u64) {
                a["resolution"] = json!(res);
            }
            if let Some(w) = width {
                a["width"] = json!(w);
            }
            if let Some(h) = height {
                a["height"] = json!(h);
            }
            a
        }
    };

    match host.bild(modell.kind, args).await {
        Ok(res) => {
            nutzung.zahlen(None);
            let b64 = res
                .get("image_base64")
                .or_else(|| res.get("b64_json"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let mut item = json!({
                "b64_json": b64,
                "url": format!("data:image/png;base64,{b64}"),
            });
            if let Some(w) = res.get("width").and_then(Value::as_u64) {
                item["width"] = json!(w);
            }
            if let Some(h) = res.get("height").and_then(Value::as_u64) {
                item["height"] = json!(h);
            }
            Json(json!({
                "created": jetzt_ms() / 1000,
                "model": qualifiziert,
                "data": [item],
            }))
            .into_response()
        }
        Err(e) => {
            nutzung.fehler();
            laufzeit_fehler(&e)
        }
    }
}

// ---------------------------------------------------------------------------
// POST /v1/videos/generations & GET/DELETE /v1/videos/artifacts/{id}
// ---------------------------------------------------------------------------

fn invalid_media_input(param: &str, message: &str) -> Response {
    fehler_mit(StatusCode::BAD_REQUEST, "invalid_request_error", message, Some(param), Some("invalid_value"))
}

fn can_animate(model: &MlxModell) -> bool {
    model.kind == MlxArt::Video && model.modalities.iter().any(|m| m == "image")
}

fn can_follow_clip(model: &MlxModell) -> bool {
    model.kind == MlxArt::Video && model.capabilities.iter().any(|c| c == "motion_video")
}

fn can_edit_pair(model: &MlxModell) -> bool {
    model.kind == MlxArt::ImageEdit && model.edit_images.unwrap_or(0) >= 2
}

// An omitted model picks a compatible installed model. An explicit selection
// must fit the operation too, before any expensive first-frame work begins.
fn media_model<'a>(
    installed: &'a [MlxModell],
    requested: Option<&str>,
    supports: fn(&MlxModell) -> bool,
) -> Option<&'a MlxModell> {
    match requested.map(str::trim).filter(|id| !id.is_empty()) {
        Some(id) => mlx_modell_finden(installed, id).filter(|m| supports(m)),
        None => installed.iter().find(|m| supports(m)),
    }
}

async fn stage_control_clip(raw: String) -> Result<std::path::PathBuf, String> {
    tokio::task::spawn_blocking(move || {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(strip_data_url_prefix(&raw))
            .map_err(|_| "motion_video must contain base64 video data.".to_string())?;
        let dir = crate::commands::video::outputs_root().join("motion-videos");
        crate::commands::media_cmds::stage_motion_video_in(&dir, &bytes)
    })
    .await
    .map_err(|e| format!("Could not stage the source video: {e}"))?
}

async fn swap_start_image(
    host: Arc<dyn MlxHost>,
    editor: &MlxModell,
    video: std::path::PathBuf,
    portrait: &str,
    seed: Option<i64>,
) -> Result<String, String> {
    let extract = Arc::clone(&host);
    let frame = tokio::task::spawn_blocking(move || extract.swap_first_frame(&video))
        .await
        .map_err(|e| format!("Could not extract the first frame: {e}"))??;
    let mut args = json!({
        "model": editor.id,
        "images": [frame, portrait],
        "prompt": "Replace the main person in image 1 with the character in image 2. Keep the pose, framing, lighting, background and all other people from image 1 unchanged.",
    });
    if let Some(seed) = seed {
        args["seed"] = json!(seed);
    }
    // This frame is a private temporary file produced for this request.
    // Caller-supplied, content-addressed images are shared and stay staged.
    let result = host.bild(MlxArt::ImageEdit, args).await;
    let _ = std::fs::remove_file(frame);
    let edited = result?;
    let image = edited.get("image_base64").or_else(|| edited.get("b64_json"))
        .and_then(Value::as_str).ok_or("The local editor returned no swap frame.")?;
    stage_bild_wert(image)
}

pub async fn handle_videos_generations(
    AxumState(state): AxumState<LocalApiState>,
    body: Koerper,
) -> Response {
    let map = match json_koerper_lesen(body) {
        Ok(m) => m,
        Err(r) => return *r,
    };
    let angefragt = map.get("model").and_then(Value::as_str).unwrap_or("").to_string();
    let nutzung = Arc::clone(&state.nutzung);
    let _waechter = nutzung.beginn(if angefragt.is_empty() { "mlx" } else { &angefragt });

    let invalid = |field: &str, message: &str| {
        nutzung.fehler();
        invalid_media_input(field, message)
    };
    let intent = match map.get("intent") {
        None => "video",
        Some(Value::String(value)) if matches!(value.as_str(), "video" | "animate" | "scene" | "swap_character" | "swap") => value.as_str(),
        _ => return invalid("intent", "Use video, animate, scene or swap_character."),
    };
    let swap = matches!(intent, "swap_character" | "swap");
    let controlled = intent == "scene" || swap;
    if swap && map.get("consent").and_then(Value::as_bool) != Some(true) {
        return invalid("consent", "Character replacement requires explicit consent: true.");
    }
    if intent != "video" && (map.contains_key("audio") || map.contains_key("input_audio")) {
        return invalid("audio", "Talking Character audio cannot be combined with this intent.");
    }
    if !controlled && map.contains_key("motion_video") {
        return invalid("motion_video", "Use scene or swap_character with a source video.");
    }
    let prompt = match pflicht_text(&map, "prompt") {
        Ok(p) => p.to_string(),
        Err(_) if swap => "Keep the new character consistent and follow the original motion and camera.".to_string(),
        Err(r) => {
            nutzung.fehler();
            return *r;
        }
    };
    // Keep the generic endpoint's alias resolution and error semantics.
    // Named intents instead choose a model with the requested input capabilities.
    let (host, modell, editor) = if intent == "video" {
        match mlx_modell_aufloesen(&state, Some(&angefragt), &[MlxArt::Video], "/v1/videos/generations").await {
            Ok((host, model)) => (host, model, None),
            Err(r) => {
                nutzung.fehler();
                return *r;
            }
        }
    } else {
        let installed = mlx_modelle(&state).await;
        let Some(host) = state.mlx.clone() else {
            nutzung.fehler();
            return fehler_mit(StatusCode::NOT_FOUND, "invalid_request_error",
                "The local MLX lane is unavailable.", Some("model"), Some("lane_unavailable"));
        };
        let supports: fn(&MlxModell) -> bool = if controlled { can_follow_clip } else { can_animate };
        let Some(model) = media_model(&installed, Some(&angefragt), supports) else {
            let reason = if controlled {
                "Scene and Swap need an installed LTX-2.3 pack with Motion Control."
            } else {
                "Animate requires a local video model that accepts a start image."
            };
            return invalid("model", reason);
        };
        let editor = if swap {
            let Some(editor) = media_model(&installed, map.get("edit_model").and_then(Value::as_str), can_edit_pair) else {
                return invalid("edit_model", "Swap requires a local editor that accepts two images, such as Qwen-Image 2.1.");
            };
            Some(editor.clone())
        } else {
            None
        };
        (host, model.clone(), editor)
    };

    let qualifiziert = qualified_id(Lane::Mlx, &modell.id);
    let (width, height) = groesse_lesen_mit_ratio(
        map.get("size").and_then(Value::as_str),
        map.get("width").and_then(Value::as_u64).map(|v| v as u32),
        map.get("height").and_then(Value::as_u64).map(|v| v as u32),
        map.get("aspect_ratio").or_else(|| map.get("aspectRatio")).and_then(Value::as_str),
    );

    let mut init_image = match map
        .get("image")
        .or_else(|| map.get("init_image"))
        .or_else(|| map.get("image_url"))
        .and_then(bild_text_aus_json)
    {
        Some(raw) => match stage_bild_wert(&raw) {
            Ok(p) => Some(p),
            Err(e) => {
                nutzung.fehler();
                return fehler_mit(
                    StatusCode::BAD_REQUEST,
                    "invalid_request_error",
                    &e,
                    Some("image"),
                    Some("invalid_value"),
                );
            }
        },
        None => None,
    };

    if intent == "animate" && init_image.is_none() {
        return invalid("image", "Provide a start image for Animate.");
    }
    let motion_video = if controlled {
        let Some(raw) = map.get("motion_video").and_then(bild_text_aus_json) else {
            return invalid("motion_video", "Provide the source clip as base64 MP4, MOV or WebM.");
        };
        let path = match stage_control_clip(raw).await {
            Ok(path) => path,
            Err(e) => return invalid("motion_video", &e),
        };
        if let Some(editor) = editor {
            let Some(portrait) = init_image.as_deref() else {
                return invalid("image", "Provide a replacement portrait.");
            };
            match swap_start_image(
                Arc::clone(&host), &editor, path.clone(), portrait, map.get("seed").and_then(Value::as_i64),
            ).await {
                Ok(edited) => init_image = Some(edited),
                Err(e) => {
                    nutzung.fehler();
                    return laufzeit_fehler(&e);
                }
            }
        }
        Some(path)
    } else {
        None
    };

    let staged_audio = match map
        .get("audio")
        .or_else(|| map.get("input_audio"))
        .and_then(bild_text_aus_json)
    {
        Some(raw) => match stage_audio_wert(&raw) {
            Ok(p) => Some(p),
            Err(e) => {
                nutzung.fehler();
                return fehler_mit(
                    StatusCode::BAD_REQUEST,
                    "invalid_request_error",
                    &e,
                    Some("audio"),
                    Some("invalid_value"),
                );
            }
        },
        None => None,
    };

    let mut args = json!({
        "id": modell.id,
        "prompt": prompt,
    });
    if let Some(secs) = map
        .get("seconds")
        .or_else(|| map.get("duration"))
        .and_then(Value::as_f64)
    {
        args["seconds"] = json!(secs);
    }
    if let Some(fps) = map.get("fps").and_then(Value::as_u64) {
        args["fps"] = json!(fps);
    }
    if let Some(path) = motion_video {
        args["motion_video"] = json!(path);
        args["preserve_source_audio"] = json!(swap);
    }
    if let Some(img) = init_image {
        args["init_image"] = json!(img);
    }
    if let Some(aud) = staged_audio {
        args["audio"] = json!(aud);
    }
    if let Some(seed) = map.get("seed").and_then(Value::as_i64) {
        args["seed"] = json!(seed);
    }
    if let Some(neg) = map.get("negative_prompt").and_then(Value::as_str) {
        args["negative_prompt"] = json!(neg);
    }
    if let Some(steps) = map.get("steps").and_then(Value::as_u64) {
        args["steps"] = json!(steps);
    }
    if let Some(w) = width {
        args["width"] = json!(w);
    }
    if let Some(h) = height {
        args["height"] = json!(h);
    }
    if let Some(loras) = map.get("loras").filter(|v| v.is_array()) {
        args["loras"] = loras.clone();
    }

    match host.video(args).await {
        Ok(res) => {
            nutzung.zahlen(None);
            let b64 = res
                .get("video_base64")
                .or_else(|| res.get("b64_json"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let artifact_url = speichere_video_artefakt(b64)
                .map(|id| format!("/v1/videos/artifacts/{id}"))
                .unwrap_or_else(|| format!("data:video/mp4;base64,{b64}"));
            let mut item = json!({
                "b64_json": b64,
                "url": artifact_url,
                "data_url": format!("data:video/mp4;base64,{b64}"),
                "model": qualifiziert,
                "mime_type": "video/mp4",
            });
            for k in ["width", "height", "frames", "fps", "seconds", "duration"] {
                if let Some(v) = res.get(k) {
                    item[k] = v.clone();
                }
            }
            Json(json!({
                "created": jetzt_ms() / 1000,
                "model": qualifiziert,
                "data": [item],
            }))
            .into_response()
        }
        Err(e) => {
            nutzung.fehler();
            laufzeit_fehler(&e)
        }
    }
}

pub async fn handle_video_artifact_get(
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Response {
    let found = video_artifact_store()
        .lock()
        .ok()
        .and_then(|q| q.iter().find(|(k, _)| k == &id).map(|(_, b)| b.clone()));
    let Some(bytes) = found else {
        return fehler_mit(
            StatusCode::NOT_FOUND,
            "invalid_request_error",
            &format!("Video artifact '{id}' not found."),
            Some("id"),
            Some("not_found"),
        );
    };
    let len = bytes.len();
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, HeaderValue::from_static("video/mp4"))
        .header(header::CONTENT_LENGTH, len)
        .body(Body::from(bytes))
        .unwrap_or_else(|_| {
            fehler(
                StatusCode::INTERNAL_SERVER_ERROR,
                "api_error",
                "Could not build the video artifact response.",
            )
        })
}

pub async fn handle_video_artifact_delete(
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Response {
    if let Ok(mut q) = video_artifact_store().lock() {
        if let Some(pos) = q.iter().position(|(k, _)| k == &id) {
            q.remove(pos);
            return StatusCode::NO_CONTENT.into_response();
        }
    }
    StatusCode::NOT_FOUND.into_response()
}

// ---------------------------------------------------------------------------
// GET /v1/images/capabilities, GET /v1/videos/capabilities,
// POST /v1/models/load & POST /v1/models/unload (Studio house-wire compatibility)
// ---------------------------------------------------------------------------

pub async fn handle_images_capabilities(AxumState(state): AxumState<LocalApiState>) -> Response {
    let installiert = mlx_modelle(&state).await;
    let loras = match state.mlx {
        Some(host) => tokio::task::spawn_blocking(move || host.installierte_loras())
            .await
            .unwrap_or_default(),
        None => Vec::new(),
    };
    let mut models = Vec::new();
    let mut cached_models = Vec::new();
    let mut edit_models = Vec::new();

    let mut hat_bild_generator = false;
    for m in &installiert {
        if !matches!(
            m.kind,
            MlxArt::Image
                | MlxArt::ImageEdit
                | MlxArt::ImageUpscale
                | MlxArt::ImageCutout
                | MlxArt::ImageErase
        ) {
            continue;
        }
        if matches!(m.kind, MlxArt::Image | MlxArt::ImageEdit) {
            hat_bild_generator = true;
        }
        models.push(m.id.clone());
        cached_models.push(m.id.clone());
        if matches!(
            m.kind,
            MlxArt::ImageEdit | MlxArt::ImageErase | MlxArt::ImageCutout | MlxArt::ImageUpscale
        ) {
            edit_models.push(m.id.clone());
        }
        if m.id == "flux-klein-4b" {
            models.push("flux2-klein-4b".to_string());
            cached_models.push("flux2-klein-4b".to_string());
        } else if m.id == "qwen-image-edit" {
            models.push("Qwen/Qwen-Image-Edit-2511".to_string());
            cached_models.push("Qwen/Qwen-Image-Edit-2511".to_string());
            if m.kind == MlxArt::ImageEdit {
                edit_models.push("Qwen/Qwen-Image-Edit-2511".to_string());
            }
        }
    }
    if hat_bild_generator {
        for alias in ["z-image-turbo", "flux2-klein-4b"] {
            if !models.iter().any(|x| x == alias) {
                models.push(alias.to_string());
            }
            if !cached_models.iter().any(|x| x == alias) {
                cached_models.push(alias.to_string());
            }
            if !edit_models.iter().any(|x| x == alias)
                && mlx_modell_finden_fuer_arten(&installiert, alias, &[MlxArt::ImageEdit]).is_some()
            {
                edit_models.push(alias.to_string());
            }
        }
    }

    let available = !cached_models.is_empty();
    let reason = if available {
        Value::Null
    } else {
        json!("No supported image model is cached yet.")
    };

    Json(json!({
        "available": available,
        "backend": "lu-mlx",
        "generation": available,
        "edit": !edit_models.is_empty(),
        "prompt_edit_models": installiert.iter().filter(|m| m.kind == MlxArt::ImageEdit).map(|m| &m.id).collect::<Vec<_>>(),
        "sizes": ["256x256", "512x512", "1024x1024", "1280x720", "720x1280", "1792x1024", "1024x1792", "768x512", "512x768"],
        "models": models,
        "cached_models": cached_models,
        "edit_models": edit_models,
        "installed_loras": loras,
        "reason": reason,
    }))
    .into_response()
}

pub async fn handle_videos_capabilities(AxumState(state): AxumState<LocalApiState>) -> Response {
    let installiert = mlx_modelle(&state).await;
    let mut models = Vec::new();
    let mut cached_models = Vec::new();

    for m in &installiert {
        if m.kind != MlxArt::Video {
            continue;
        }
        models.push(m.id.clone());
        cached_models.push(m.id.clone());
        if m.id == "ltx-2-3-22b-distilled" {
            models.push("prince-canuma/LTX-2.3-distilled".to_string());
            cached_models.push("prince-canuma/LTX-2.3-distilled".to_string());
        } else if m.id == "ltx-2-19b-distilled" {
            models.push("prince-canuma/LTX-2-distilled".to_string());
            cached_models.push("prince-canuma/LTX-2-distilled".to_string());
        }
    }
    if !cached_models.is_empty() && !models.iter().any(|x| x == "prince-canuma/LTX-2.3-distilled") {
        models.push("prince-canuma/LTX-2.3-distilled".to_string());
        cached_models.push("prince-canuma/LTX-2.3-distilled".to_string());
    }

    let animate_models: Vec<_> = installiert.iter().filter(|m| can_animate(m)).map(|m| &m.id).collect();
    let scene_models: Vec<_> = installiert.iter().filter(|m| can_follow_clip(m)).map(|m| &m.id).collect();
    let swap_edit_models: Vec<_> = installiert.iter().filter(|m| can_edit_pair(m)).map(|m| &m.id).collect();
    let swap_ready = !scene_models.is_empty() && !swap_edit_models.is_empty();
    let available = !cached_models.is_empty();
    let reason = if available {
        Value::Null
    } else {
        json!("No supported LTX or Wan video model is cached yet.")
    };

    Json(json!({
        "available": available,
        "backend": "lu-mlx",
        "generation": available,
        "image_to_video": !animate_models.is_empty(),
        "animate": !animate_models.is_empty(),
        "animate_models": animate_models,
        "scene": !scene_models.is_empty(),
        "scene_models": scene_models,
        "swap_character": swap_ready,
        "swap_edit_models": swap_edit_models,
        "audio_to_video": available,
        "end_frame": true,
        "video_edit": !scene_models.is_empty(),
        "durations": [5, 6, 10, 15],
        "models": models,
        "cached_models": cached_models,
        "reason": reason,
    }))
    .into_response()
}

pub async fn handle_models_load(
    AxumState(state): AxumState<LocalApiState>,
    body: Koerper,
) -> Response {
    let map = match json_koerper_lesen(body) {
        Ok(m) => m,
        Err(r) => return *r,
    };
    let req_model = map.get("model").and_then(Value::as_str).unwrap_or("").trim();
    let task = map.get("task").and_then(Value::as_str).unwrap_or("images");
    if !req_model.is_empty() {
        let installiert = mlx_modelle(&state).await;
        if let Some(m) = mlx_modell_finden(&installiert, req_model) {
            return Json(json!({
                "ok": true,
                "model": qualified_id(Lane::Mlx, &m.id),
                "task": task,
                "status": "ready",
            }))
            .into_response();
        }
        if let Some(error) = missing_qwen_edit_2511(&installiert, req_model) {
            return *error;
        }
        return fehler_mit(
            StatusCode::NOT_FOUND,
            "invalid_request_error",
            &format!("Unknown model '{req_model}'. Call GET /v1/models to see what is loaded locally."),
            Some("model"),
            Some("model_not_found"),
        );
    }
    Json(json!({
        "ok": true,
        "task": task,
        "status": "ready",
    }))
    .into_response()
}

pub async fn handle_models_unload() -> Response {
    Json(json!({
        "ok": true,
        "unloaded": true,
    }))
    .into_response()
}

// ---------------------------------------------------------------------------
// POST /v1/audio/speech & POST /v1/audio/generations
// ---------------------------------------------------------------------------

pub async fn handle_audio_speech(
    AxumState(state): AxumState<LocalApiState>,
    body: Koerper,
) -> Response {
    audio_gemeinsam(state, body, true).await
}

pub async fn handle_audio_generations(
    AxumState(state): AxumState<LocalApiState>,
    body: Koerper,
) -> Response {
    audio_gemeinsam(state, body, false).await
}

async fn audio_gemeinsam(state: LocalApiState, body: Koerper, default_binary: bool) -> Response {
    let map = match json_koerper_lesen(body) {
        Ok(m) => m,
        Err(r) => return *r,
    };
    let angefragt = map.get("model").and_then(Value::as_str).unwrap_or("").to_string();
    let nutzung = Arc::clone(&state.nutzung);
    let _waechter = nutzung.beginn(if angefragt.is_empty() { "mlx" } else { &angefragt });

    let text_oder_prompt = map
        .get("prompt")
        .or_else(|| map.get("input"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if text_oder_prompt.is_empty() {
        nutzung.fehler();
        let param = if default_binary { "input" } else { "prompt" };
        return fehler_mit(
            StatusCode::BAD_REQUEST,
            "invalid_request_error",
            &format!("Missing required parameter: '{param}'."),
            Some(param),
            Some("missing_required_parameter"),
        );
    }

    let (host, modell) = match mlx_modell_aufloesen(
        &state,
        map.get("model").and_then(Value::as_str),
        &[MlxArt::Music],
        if default_binary {
            "/v1/audio/speech"
        } else {
            "/v1/audio/generations"
        },
    )
    .await
    {
        Ok(x) => x,
        Err(r) => {
            nutzung.fehler();
            return *r;
        }
    };

    let qualifiziert = qualified_id(Lane::Mlx, &modell.id);
    let mut args = json!({
        "model": modell.id,
        "prompt": text_oder_prompt,
    });
    if let Some(lyrics) = map.get("lyrics").and_then(Value::as_str) {
        args["lyrics"] = json!(lyrics);
    }
    if let Some(secs) = map
        .get("seconds")
        .or_else(|| map.get("duration"))
        .and_then(Value::as_f64)
    {
        args["seconds"] = json!(secs);
    }
    if let Some(seed) = map.get("seed").and_then(Value::as_i64) {
        args["seed"] = json!(seed);
    }

    match host.audio(args).await {
        Ok(res) => {
            nutzung.zahlen(None);
            let b64 = res
                .get("audio_base64")
                .or_else(|| res.get("b64_json"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let fmt = map
                .get("response_format")
                .and_then(Value::as_str)
                .unwrap_or(if default_binary { "wav" } else { "b64_json" });

            if matches!(fmt, "wav" | "pcm" | "mp3") {
                if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64) {
                    return Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_TYPE, HeaderValue::from_static("audio/wav"))
                        .body(Body::from(bytes))
                        .unwrap_or_else(|_| {
                            fehler(
                                StatusCode::INTERNAL_SERVER_ERROR,
                                "api_error",
                                "Could not build the audio response.",
                            )
                        });
                }
            }

            let mut item = json!({
                "b64_json": b64,
                "url": format!("data:audio/wav;base64,{b64}"),
                "mime_type": "audio/wav",
            });
            for k in ["seconds", "seed"] {
                if let Some(v) = res.get(k) {
                    item[k] = v.clone();
                }
            }
            Json(json!({
                "created": jetzt_ms() / 1000,
                "model": qualifiziert,
                "data": [item],
            }))
            .into_response()
        }
        Err(e) => {
            nutzung.fehler();
            laufzeit_fehler(&e)
        }
    }
}

// ---------------------------------------------------------------------------
// POST /v1/3d/generations
// ---------------------------------------------------------------------------

pub async fn handle_mesh3d_generations(
    AxumState(state): AxumState<LocalApiState>,
    body: Koerper,
) -> Response {
    let map = match json_koerper_lesen(body) {
        Ok(m) => m,
        Err(r) => return *r,
    };
    let angefragt = map.get("model").and_then(Value::as_str).unwrap_or("").to_string();
    let nutzung = Arc::clone(&state.nutzung);
    let _waechter = nutzung.beginn(if angefragt.is_empty() { "mlx" } else { &angefragt });

    let Some(raw_img) = map
        .get("image")
        .or_else(|| map.get("image_url"))
        .or_else(|| map.get("image_base64"))
        .and_then(bild_text_aus_json)
    else {
        nutzung.fehler();
        return fehler_mit(
            StatusCode::BAD_REQUEST,
            "invalid_request_error",
            "Missing required parameter: 'image'. Send a base64 string or data:image/... URL.",
            Some("image"),
            Some("missing_required_parameter"),
        );
    };

    let (host, modell) = match mlx_modell_aufloesen(
        &state,
        map.get("model").and_then(Value::as_str),
        &[MlxArt::Mesh3d],
        "/v1/3d/generations",
    )
    .await
    {
        Ok(x) => x,
        Err(r) => {
            nutzung.fehler();
            return *r;
        }
    };

    let staged_img = match stage_bild_wert(&raw_img) {
        Ok(p) => p,
        Err(e) => {
            nutzung.fehler();
            return fehler_mit(
                StatusCode::BAD_REQUEST,
                "invalid_request_error",
                &e,
                Some("image"),
                Some("invalid_value"),
            );
        }
    };

    let qualifiziert = qualified_id(Lane::Mlx, &modell.id);
    let run_id = format!("api-3d-{}", jetzt_ms());
    let mut args = json!({
        "run": run_id,
        "model": modell.id,
        "imagePath": staged_img,
    });
    if let Some(res) = map.get("resolution").and_then(Value::as_u64) {
        args["resolution"] = json!(res);
    }
    if let Some(tex) = map.get("texture").and_then(Value::as_u64) {
        args["texture"] = json!(tex);
    }
    if let Some(cut) = map.get("cutout").and_then(Value::as_bool) {
        args["cutout"] = json!(cut);
    }

    match host.mesh3d(args).await {
        Ok(res) => {
            nutzung.zahlen(None);
            let b64 = res
                .get("mesh_base64")
                .or_else(|| res.get("b64_json"))
                .and_then(Value::as_str)
                .unwrap_or("");
            Json(json!({
                "created": jetzt_ms() / 1000,
                "model": qualifiziert,
                "data": [{
                    "b64_json": b64,
                    "url": format!("data:model/gltf-binary;base64,{b64}"),
                    "mime_type": "model/gltf-binary",
                    "format": "glb",
                }],
            }))
            .into_response()
        }
        Err(e) => {
            nutzung.fehler();
            laufzeit_fehler(&e)
        }
    }
}

// ---------------------------------------------------------------------------
// Unified Chat Completions & Responses API execution for Lane::Mlx
// ---------------------------------------------------------------------------

struct ExtrahierteEingabe {
    prompt: String,
    bilder: Vec<String>,
    audio: Option<String>,
}

/// Extract text prompt, image URLs/base64, and audio parts from Chat Completions `messages`.
fn eingabe_aus_messages(messages: &[Value]) -> ExtrahierteEingabe {
    let mut texte = Vec::new();
    let mut bilder = Vec::new();
    let mut audio = None;

    for msg in messages {
        let role = msg.get("role").and_then(Value::as_str).unwrap_or("user");
        if role == "assistant" || role == "tool" {
            continue;
        }
        match msg.get("content") {
            Some(Value::String(s)) if !s.trim().is_empty() => texte.push(s.trim().to_string()),
            Some(Value::Array(parts)) => {
                for p in parts {
                    match p.get("type").and_then(Value::as_str).unwrap_or("") {
                        "text" | "input_text" => {
                            if let Some(t) = p.get("text").and_then(Value::as_str).map(str::trim) {
                                if !t.is_empty() {
                                    texte.push(t.to_string());
                                }
                            }
                        }
                        "image_url" | "input_image" => {
                            if let Some(u) = p
                                .get("image_url")
                                .and_then(bild_text_aus_json)
                                .or_else(|| bild_text_aus_json(p))
                            {
                                bilder.push(u);
                            }
                        }
                        "input_audio" | "audio" => {
                            if let Some(a) = p
                                .get("input_audio")
                                .and_then(bild_text_aus_json)
                                .or_else(|| bild_text_aus_json(p))
                            {
                                audio = Some(a);
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    ExtrahierteEingabe {
        prompt: texte.join("\n"),
        bilder,
        audio,
    }
}

pub struct MlxErgebnis {
    pub art: MlxArt,
    pub mime: &'static str,
    pub b64: String,
    pub text: String,
}

/// Execute an `mlx/<id>` model from a unified Chat or Responses turn.
pub async fn ausfuehren_mlx_modell(
    state: &LocalApiState,
    upstream_id: &str,
    messages: &[Value],
    zusatz: &Map<String, Value>,
) -> Result<MlxErgebnis, String> {
    let Some(host) = state.mlx.as_ref().cloned() else {
        return Err("The LU MLX lane is not available.".to_string());
    };
    let installiert = mlx_modelle(state).await;
    let Some(modell) = installiert.into_iter().find(|m| m.id == upstream_id) else {
        return Err(format!("Model 'mlx/{upstream_id}' is not installed."));
    };

    let eingabe = eingabe_aus_messages(messages);
    let mut staged_bilder = Vec::new();
    for raw in &eingabe.bilder {
        staged_bilder.push(stage_bild_wert(raw)?);
    }
    let staged_audio = match &eingabe.audio {
        Some(raw) => Some(stage_audio_wert(raw)?),
        None => None,
    };

    let (width, height) = groesse_lesen_mit_ratio(
        zusatz.get("size").and_then(Value::as_str),
        zusatz.get("width").and_then(Value::as_u64).map(|v| v as u32),
        zusatz.get("height").and_then(Value::as_u64).map(|v| v as u32),
        zusatz.get("aspect_ratio").or_else(|| zusatz.get("aspectRatio")).and_then(Value::as_str),
    );
    let mime = modell.kind.default_mime();

    match modell.kind {
        MlxArt::PromptEnhancer => {
            let res = host
                .bild(
                    MlxArt::PromptEnhancer,
                    json!({
                        "model": modell.id,
                        "prompt": eingabe.prompt,
                    }),
                )
                .await?;
            let enhanced = res
                .get("enhanced_prompt")
                .or_else(|| res.get("prompt"))
                .and_then(Value::as_str)
                .unwrap_or(&eingabe.prompt)
                .to_string();
            Ok(MlxErgebnis {
                art: MlxArt::PromptEnhancer,
                mime,
                b64: String::new(),
                text: enhanced,
            })
        }
        MlxArt::ImageCutout => {
            let Some(first) = staged_bilder.first() else {
                return Err("Model 'mlx/vision-cutout' needs an input image (`input_image` or `image_url`).".to_string());
            };
            let res = host.bild(MlxArt::ImageCutout, json!({ "image": first })).await?;
            let b64 = res
                .get("image_base64")
                .or_else(|| res.get("b64_json"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            Ok(MlxErgebnis {
                art: MlxArt::ImageCutout,
                mime,
                text: format!("data:{mime};base64,{b64}"),
                b64,
            })
        }
        MlxArt::ImageErase => {
            if staged_bilder.len() < 2 {
                return Err("Model 'mlx/lama-erase' needs two input images: the source image and the mask.".to_string());
            }
            let res = host
                .bild(
                    MlxArt::ImageErase,
                    json!({
                        "image": staged_bilder[0],
                        "mask": staged_bilder[1],
                    }),
                )
                .await?;
            let b64 = res
                .get("image_base64")
                .or_else(|| res.get("b64_json"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            Ok(MlxErgebnis {
                art: MlxArt::ImageErase,
                mime,
                text: format!("data:{mime};base64,{b64}"),
                b64,
            })
        }
        MlxArt::ImageUpscale => {
            let Some(first) = staged_bilder.first() else {
                return Err(format!(
                    "Model 'mlx/{}' enhances an input image — attach an `input_image` or `image_url`.",
                    modell.id
                ));
            };
            let res = host
                .bild(
                    MlxArt::ImageUpscale,
                    json!({
                        "model": modell.id,
                        "image": first,
                        "scale": zusatz.get("scale").and_then(Value::as_u64).unwrap_or(2),
                    }),
                )
                .await?;
            let b64 = res
                .get("image_base64")
                .or_else(|| res.get("b64_json"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            Ok(MlxErgebnis {
                art: MlxArt::ImageUpscale,
                mime,
                text: format!("data:{mime};base64,{b64}"),
                b64,
            })
        }
        MlxArt::Image | MlxArt::ImageEdit => {
            let mut args = json!({
                "model": modell.id,
                "prompt": eingabe.prompt,
            });
            if !staged_bilder.is_empty() {
                if modell.kind == MlxArt::ImageEdit {
                    args["images"] = json!(staged_bilder);
                }
                args["image_base64"] = json!(strip_data_url_prefix(&eingabe.bilder[0]));
            }
            if let Some(w) = width {
                args["width"] = json!(w);
            }
            if let Some(h) = height {
                args["height"] = json!(h);
            }
            if let Some(steps) = zusatz.get("steps").and_then(Value::as_u64) {
                args["steps"] = json!(steps);
            }
            if let Some(seed) = zusatz.get("seed").and_then(Value::as_u64) {
                args["seed"] = json!(seed);
            }
            let res = host.bild(modell.kind, args).await?;
            let b64 = res
                .get("image_base64")
                .or_else(|| res.get("b64_json"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            Ok(MlxErgebnis {
                art: modell.kind,
                mime,
                text: format!("data:{mime};base64,{b64}"),
                b64,
            })
        }
        MlxArt::Video => {
            let mut args = json!({
                "id": modell.id,
                "prompt": eingabe.prompt,
            });
            if let Some(first) = staged_bilder.first() {
                args["init_image"] = json!(first);
            }
            if let Some(aud) = staged_audio {
                args["audio"] = json!(aud);
            }
            if let Some(w) = width {
                args["width"] = json!(w);
            }
            if let Some(h) = height {
                args["height"] = json!(h);
            }
            if let Some(secs) = zusatz.get("seconds").or_else(|| zusatz.get("duration")).and_then(Value::as_f64) {
                args["seconds"] = json!(secs);
            }
            let res = host.video(args).await?;
            let b64 = res
                .get("video_base64")
                .or_else(|| res.get("b64_json"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            Ok(MlxErgebnis {
                art: MlxArt::Video,
                mime,
                text: format!("data:{mime};base64,{b64}"),
                b64,
            })
        }
        MlxArt::Music => {
            let mut args = json!({
                "model": modell.id,
                "prompt": eingabe.prompt,
            });
            if let Some(lyrics) = zusatz.get("lyrics").and_then(Value::as_str) {
                args["lyrics"] = json!(lyrics);
            }
            if let Some(secs) = zusatz.get("seconds").or_else(|| zusatz.get("duration")).and_then(Value::as_f64) {
                args["seconds"] = json!(secs);
            }
            let res = host.audio(args).await?;
            let b64 = res
                .get("audio_base64")
                .or_else(|| res.get("b64_json"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            Ok(MlxErgebnis {
                art: MlxArt::Music,
                mime,
                text: format!("data:{mime};base64,{b64}"),
                b64,
            })
        }
        MlxArt::Mesh3d => {
            let Some(first) = staged_bilder.first() else {
                return Err(format!(
                    "Model 'mlx/{}' turns an image into a 3D mesh — attach an `input_image` or `image_url`.",
                    modell.id
                ));
            };
            let res = host
                .mesh3d(json!({
                    "run": format!("api-3d-{}", jetzt_ms()),
                    "model": modell.id,
                    "imagePath": first,
                }))
                .await?;
            let b64 = res
                .get("mesh_base64")
                .or_else(|| res.get("b64_json"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            Ok(MlxErgebnis {
                art: MlxArt::Mesh3d,
                mime,
                text: format!("data:{mime};base64,{b64}"),
                b64,
            })
        }
    }
}

/// Handle `/v1/chat/completions` or `/v1/completions` when the resolved model is in `Lane::Mlx`.
pub async fn weiterleiten_mlx(
    state: &LocalApiState,
    upstream_id: &str,
    json: &Value,
    waechter: Laufend,
) -> Response {
    let qualifiziert = qualified_id(Lane::Mlx, upstream_id);
    let messages: Vec<Value> = match json.get("messages").and_then(Value::as_array) {
        Some(m) => m.clone(),
        None => {
            let prompt = json.get("prompt").and_then(Value::as_str).unwrap_or("");
            vec![json!({ "role": "user", "content": prompt })]
        }
    };
    let empty_map = Map::new();
    let zusatz = json.as_object().unwrap_or(&empty_map);
    let stream_gewuenscht = json.get("stream").and_then(Value::as_bool).unwrap_or(false);

    let ergebnis = match ausfuehren_mlx_modell(state, upstream_id, &messages, zusatz).await {
        Ok(e) => e,
        Err(msg) => {
            drop(waechter);
            return laufzeit_fehler(&msg);
        }
    };

    state.nutzung.zahlen(None);
    drop(waechter);

    let created = jetzt_ms() / 1000;
    let id = format!("chatcmpl-mlx-{}", jetzt_ms());
    let media_obj = if ergebnis.b64.is_empty() {
        Value::Null
    } else {
        json!({
            "type": ergebnis.art.primary_modality(),
            "mime_type": ergebnis.mime,
            "b64_json": ergebnis.b64,
            "url": ergebnis.text,
        })
    };

    if !stream_gewuenscht {
        let mut message = json!({
            "role": "assistant",
            "content": ergebnis.text,
        });
        if !media_obj.is_null() {
            message["media"] = media_obj;
        }
        return Json(json!({
            "id": id,
            "object": "chat.completion",
            "created": created,
            "model": qualifiziert,
            "choices": [{
                "index": 0,
                "message": message,
                "finish_reason": "stop",
            }],
        }))
        .into_response();
    }

    let chunk1 = json!({
        "id": id,
        "object": "chat.completion.chunk",
        "created": created,
        "model": qualifiziert,
        "choices": [{
            "index": 0,
            "delta": {
                "role": "assistant",
                "content": ergebnis.text,
                "media": media_obj,
            },
            "finish_reason": Value::Null,
        }],
    });
    let chunk2 = json!({
        "id": id,
        "object": "chat.completion.chunk",
        "created": created,
        "model": qualifiziert,
        "choices": [{
            "index": 0,
            "delta": {},
            "finish_reason": "stop",
        }],
    });
    let sse = format!("data: {chunk1}\n\ndata: {chunk2}\n\ndata: [DONE]\n\n");
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, HeaderValue::from_static("text/event-stream"))
        .body(Body::from(sse))
        .unwrap_or_else(|_| {
            fehler(
                StatusCode::INTERNAL_SERVER_ERROR,
                "api_error",
                "Could not build the response.",
            )
        })
}

/// Build the sequence of OpenAI `/v1/responses` events (and the final `response`
/// object) for a completed `MlxErgebnis`.
pub fn baue_responses_mlx_events(
    resp_id: &str,
    qualifiziert: &str,
    echo: &Map<String, Value>,
    ergebnis: &MlxErgebnis,
) -> (Vec<Value>, Value, Value) {
    let created_at = jetzt_ms() / 1000;
    let mut seq = 0u64;
    let mut ev = |ty: &str, mut fields: Map<String, Value>| -> Value {
        fields.insert("type".to_string(), json!(ty));
        fields.insert("sequence_number".to_string(), json!(seq));
        seq += 1;
        Value::Object(fields)
    };

    let base_resp = |status: &str, output: Vec<Value>, output_text: &str| -> Value {
        let mut m = Map::new();
        m.insert("id".to_string(), json!(resp_id));
        m.insert("object".to_string(), json!("response"));
        m.insert("created_at".to_string(), json!(created_at));
        m.insert("status".to_string(), json!(status));
        m.insert("model".to_string(), json!(qualifiziert));
        m.insert("output".to_string(), Value::Array(output));
        m.insert("output_text".to_string(), json!(output_text));
        m.insert("usage".to_string(), Value::Null);
        m.insert("error".to_string(), Value::Null);
        m.insert("incomplete_details".to_string(), Value::Null);
        for (k, v) in echo {
            m.entry(k.clone()).or_insert_with(|| v.clone());
        }
        Value::Object(m)
    };

    let mut events = Vec::new();
    let initial = base_resp("in_progress", Vec::new(), "");
    events.push(ev(
        "response.created",
         serde_json::from_value(json!({ "response": initial })).unwrap(),
    ));
    events.push(ev(
        "response.in_progress",
        serde_json::from_value(json!({ "response": initial })).unwrap(),
    ));

    let mut final_output = Vec::new();
    let mut next_idx = 0u64;

    if !ergebnis.b64.is_empty() {
        let gen_id = format!("gen_{}", jetzt_ms());
        let call_type = ergebnis.art.call_item_type();
        let in_prog_item = json!({
            "id": gen_id,
            "type": call_type,
            "status": "in_progress",
            "mime_type": ergebnis.mime,
        });
        events.push(ev(
            "response.output_item.added",
            serde_json::from_value(json!({
                "output_index": next_idx,
                "item": in_prog_item,
            }))
            .unwrap(),
        ));
        let done_item = json!({
            "id": gen_id,
            "type": call_type,
            "status": "completed",
            "mime_type": ergebnis.mime,
            "result": ergebnis.b64,
            "url": ergebnis.text,
        });
        events.push(ev(
            "response.output_item.done",
            serde_json::from_value(json!({
                "output_index": next_idx,
                "item": done_item,
            }))
            .unwrap(),
        ));
        final_output.push(done_item);
        next_idx += 1;
    }

    let msg_id = format!("msg_{}", jetzt_ms());
    events.push(ev(
        "response.output_item.added",
        serde_json::from_value(json!({
            "output_index": next_idx,
            "item": {
                "id": msg_id,
                "type": "message",
                "status": "in_progress",
                "role": "assistant",
                "content": [],
            }
        }))
        .unwrap(),
    ));
    events.push(ev(
        "response.content_part.added",
        serde_json::from_value(json!({
            "item_id": msg_id,
            "output_index": next_idx,
            "content_index": 0,
            "part": { "type": "output_text", "text": "", "annotations": [] },
        }))
        .unwrap(),
    ));
    events.push(ev(
        "response.output_text.delta",
        serde_json::from_value(json!({
            "item_id": msg_id,
            "output_index": next_idx,
            "content_index": 0,
            "delta": ergebnis.text,
        }))
        .unwrap(),
    ));
    events.push(ev(
        "response.output_text.done",
        serde_json::from_value(json!({
            "item_id": msg_id,
            "output_index": next_idx,
            "content_index": 0,
            "text": ergebnis.text,
        }))
        .unwrap(),
    ));
    let done_part = json!({
        "type": "output_text",
        "text": ergebnis.text,
        "annotations": [],
    });
    events.push(ev(
        "response.content_part.done",
        serde_json::from_value(json!({
            "item_id": msg_id,
            "output_index": next_idx,
            "content_index": 0,
            "part": done_part,
        }))
        .unwrap(),
    ));
    let done_msg = json!({
        "id": msg_id,
        "type": "message",
        "status": "completed",
        "role": "assistant",
        "content": [done_part],
    });
    events.push(ev(
        "response.output_item.done",
        serde_json::from_value(json!({
            "output_index": next_idx,
            "item": done_msg,
        }))
        .unwrap(),
    ));
    final_output.push(done_msg);

    let completed = base_resp("completed", final_output, &ergebnis.text);
    events.push(ev(
        "response.completed",
        serde_json::from_value(json!({ "response": completed })).unwrap(),
    ));

    let assistant_msg = json!({
        "role": "assistant",
        "content": ergebnis.text,
    });
    (events, completed, assistant_msg)
}

/// Send failure events on a `/v1/responses` stream when an MLX generation fails.
pub async fn sende_mlx_fehler_events(
    resp_id: &str,
    qualifiziert: &str,
    echo: &Map<String, Value>,
    message: &str,
    tx: &mpsc::Sender<Value>,
) {
    let created_at = jetzt_ms() / 1000;
    let mut base = Map::new();
    base.insert("id".to_string(), json!(resp_id));
    base.insert("object".to_string(), json!("response"));
    base.insert("created_at".to_string(), json!(created_at));
    base.insert("status".to_string(), json!("failed"));
    base.insert("model".to_string(), json!(qualifiziert));
    base.insert("output".to_string(), json!([]));
    base.insert("output_text".to_string(), json!(""));
    base.insert("usage".to_string(), Value::Null);
    base.insert(
        "error".to_string(),
        json!({ "code": "upstream_error", "message": message }),
    );
    base.insert("incomplete_details".to_string(), Value::Null);
    for (k, v) in echo {
        base.entry(k.clone()).or_insert_with(|| v.clone());
    }
    let ev = json!({
        "type": "response.failed",
        "sequence_number": 0,
        "response": Value::Object(base),
    });
    let _ = tx.send(ev).await;
}

// ---------------------------------------------------------------------------
// Desktop production implementation (`AppMlx`)
// ---------------------------------------------------------------------------

#[cfg(desktop)]
pub struct AppMlx {
    pub app: tauri::AppHandle,
}

#[cfg(desktop)]
pub(crate) fn installed_image_model(item: &Value) -> Option<MlxModell> {
    let installed = item["installed"] == true || item["sharedBase"] == true;
    if !installed || (item["retired"].as_bool() == Some(true) && item["id"] != "nsfw-gen-v2") {
        return None;
    }
    let id = item["id"].as_str()?.to_owned();
    let family = item.get("family").and_then(Value::as_str).unwrap_or("diffusers");
    let upscaler = item.get("upscaler").and_then(Value::as_bool).unwrap_or(false);
    let edit_images = item["editImages"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0);
    let default_steps = item["steps"].as_u64().and_then(|n| u32::try_from(n).ok());

    let (kind, modalities, capabilities): (_, &[_], &[_]) = if family == "enhancer" {
        (
            MlxArt::PromptEnhancer,
            &["text"],
            &["prompt_enhancement", "chat", "responses"],
        )
    } else if upscaler {
        (
            MlxArt::ImageUpscale,
            &["image"],
            &["image_edit", "image_upscale", "responses"],
        )
    } else if edit_images > 0 {
        (
            MlxArt::ImageEdit,
            &["text", "image"],
            &["image_generation", "image_edit", "responses"],
        )
    } else {
        (
            MlxArt::Image,
            &["text", "image"],
            &["image_generation", "responses"],
        )
    };
    let user_sampling = match family {
        "mflux" => item["userSampling"].as_bool(),
        "diffusers" => default_steps.map(|steps| steps > 9),
        _ => None,
    };
    Some(MlxModell {
        id,
        kind,
        modality: kind.primary_modality().to_string(),
        modalities: modalities.iter().map(|m| (*m).to_string()).collect(),
        capabilities: capabilities.iter().map(|c| (*c).to_string()).collect(),
        label: item["name"].as_str().map(str::to_string),
        edit_images: match kind {
            MlxArt::Image | MlxArt::ImageEdit => Some(edit_images),
            MlxArt::ImageUpscale => Some(1),
            _ => None,
        },
        user_sampling,
        supports_loras: item["loras"].as_bool(),
        supports_strength: Some(kind == MlxArt::ImageEdit),
        supports_mask: Some(kind == MlxArt::ImageEdit && family == "mflux"),
        default_steps,
        default_guidance: item["guidance"].as_f64(),
    })
}

#[cfg(desktop)]
impl MlxHost for AppMlx {
    fn installiert(&self) -> Vec<MlxModell> {
        use tauri::Manager;
        let st = self.app.state::<crate::state::AppState>();
        let mut raus = Vec::new();

        // 1. MLX Image, Edit, Upscale & Prompt Enhancer models
        if let Ok(Value::Array(items)) =
            crate::commands::mlx::mlx_image_models(st.inner(), &Value::Null)
        {
            raus.extend(items.iter().filter_map(installed_image_model));
        }

        // 2. macOS Vision Cutout & LaMa Object Erase
        #[cfg(target_os = "macos")]
        {
            raus.push(MlxModell {
                id: "vision-cutout".to_string(),
                kind: MlxArt::ImageCutout,
                modality: "image".to_string(),
                modalities: vec!["image".to_string()],
                capabilities: vec![
                    "image_edit".to_string(),
                    "cutout".to_string(),
                    "responses".to_string(),
                ],
                label: Some("Apple Vision Background Cutout".to_string()),
                edit_images: Some(1),
                supports_strength: Some(false),
                supports_mask: Some(false),
                ..MlxModell::default()
            });
            let mlx_dir = crate::os_paths::data_dir().join("mlx");
            if mlx_dir.join("venv/bin/python").is_file()
                || mlx_dir.join("venv-mflux/bin/python").is_file()
            {
                raus.push(MlxModell {
                    id: "lama-erase".to_string(),
                    kind: MlxArt::ImageErase,
                    modality: "image".to_string(),
                    modalities: vec!["image".to_string()],
                    capabilities: vec![
                        "image_edit".to_string(),
                        "erase".to_string(),
                        "inpaint".to_string(),
                        "responses".to_string(),
                    ],
                    label: Some("LaMa Object Erase".to_string()),
                    edit_images: Some(1),
                    supports_strength: Some(false),
                    supports_mask: Some(true),
                    ..MlxModell::default()
                });
            }
        }

        // 3. MLX Video models (Wan 2.1, LTX-Video, LTX-2.3)
        if let Ok(Value::Array(items)) =
            crate::commands::video::video_list_models(st.inner(), &Value::Null)
        {
            for item in items {
                if item.get("installed").and_then(Value::as_bool) != Some(true) {
                    continue;
                }
                let Some(id) = item.get("id").and_then(Value::as_str).map(str::to_string) else {
                    continue;
                };
                let accepts_image = item
                    .get("acceptsImage")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                    || item
                        .get("requiresImage")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                let talking = item
                    .get("talkingReady")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let mut modalities = vec!["text".to_string()];
                if accepts_image {
                    modalities.push("image".to_string());
                }
                if talking {
                    modalities.push("audio".to_string());
                }
                modalities.push("video".to_string());
                let mut capabilities = vec!["video_generation".to_string(), "responses".to_string()];
                if accepts_image {
                    capabilities.push("animate".to_string());
                }
                if item["motion"] == true && item["motionInstalled"] == true {
                    capabilities.push("motion_video".to_string());
                    capabilities.push("scene".to_string());
                    if raus.iter().any(can_edit_pair) {
                        capabilities.push("swap_character".to_string());
                    }
                }
                raus.push(MlxModell {
                    id,
                    kind: MlxArt::Video,
                    modality: "video".to_string(),
                    modalities,
                    capabilities,
                    label: item["name"].as_str().map(str::to_string),
                    supports_strength: Some(false),
                    supports_mask: Some(false),
                    ..MlxModell::default()
                });
            }
        }

        // 4. MLX Music (ACE-Step 1.5 Turbo)
        if let Ok(status) = crate::commands::music::music_status(st.inner(), &Value::Null) {
            if status.get("installed").and_then(Value::as_bool) == Some(true) {
                let id = status
                    .get("model")
                    .and_then(|m| m.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or("acestep-v15-turbo")
                    .to_string();
                raus.push(MlxModell {
                    id,
                    kind: MlxArt::Music,
                    modality: "audio".to_string(),
                    modalities: vec!["text".to_string(), "audio".to_string()],
                    capabilities: vec![
                        "audio_generation".to_string(),
                        "music_generation".to_string(),
                        "audio_speech".to_string(),
                        "responses".to_string(),
                    ],
                    label: status["model"]["name"].as_str().map(str::to_string),
                    supports_strength: Some(false),
                    supports_mask: Some(false),
                    ..MlxModell::default()
                });
            }
        }

        // 5. Local 3D Mesh (TripoSR, Stable Fast 3D)
        if let Ok(status) = crate::commands::mesh3d::mesh3d_status(st.inner(), &Value::Null) {
            if let Some(models) = status.get("models").and_then(Value::as_array) {
                for m in models {
                    if m.get("installed").and_then(Value::as_bool) != Some(true) {
                        continue;
                    }
                    let Some(id) = m.get("id").and_then(Value::as_str).map(str::to_string) else {
                        continue;
                    };
                    raus.push(MlxModell {
                        id,
                        kind: MlxArt::Mesh3d,
                        modality: "3d".to_string(),
                        modalities: vec!["image".to_string(), "3d".to_string()],
                        capabilities: vec![
                            "mesh3d_generation".to_string(),
                            "responses".to_string(),
                        ],
                        label: m["name"].as_str().map(str::to_string),
                        supports_strength: Some(false),
                        supports_mask: Some(false),
                        ..MlxModell::default()
                    });
                }
            }
        }

        raus
    }

    fn installierte_loras(&self) -> Vec<Value> {
        use tauri::Manager;
        let st = self.app.state::<crate::state::AppState>();
        match crate::commands::mlx_loras::mlx_loras(st.inner(), &Value::Null) {
            Ok(mut listing) => match listing["loras"].take() {
                Value::Array(loras) => loras,
                _ => Vec::new(),
            },
            Err(_) => Vec::new(),
        }
    }

    fn bild(&self, art: MlxArt, args: Value) -> MlxZukunft<'_> {
        let app = self.app.clone();
        Box::pin(async move {
            use tauri::Manager;
            use crate::commands::mlx::queue::{submit, Operation};
            match art {
                MlxArt::Image | MlxArt::ImageEdit => submit(app, args, Operation::Generate).await,
                MlxArt::ImageUpscale => submit(app, args, Operation::Upscale).await,
                MlxArt::PromptEnhancer => submit(app, args, Operation::Enhance).await,
                MlxArt::ImageCutout => {
                    tokio::task::spawn_blocking(move || {
                        let st = app.state::<crate::state::AppState>();
                        crate::commands::mlx_cutout::mlx_cutout(st.inner(), &args)
                    })
                    .await
                    .map_err(|e| format!("Cutout task failed: {e}"))?
                }
                MlxArt::ImageErase => {
                    tokio::task::spawn_blocking(move || {
                        let st = app.state::<crate::state::AppState>();
                        crate::commands::mlx_erase::mlx_erase(st.inner(), &args)
                    })
                    .await
                    .map_err(|e| format!("Erase task failed: {e}"))?
                }
                _ => Err("Unsupported image operation.".to_string()),
            }
        })
    }

    fn video(&self, args: Value) -> MlxZukunft<'_> {
        let app = self.app.clone();
        Box::pin(async move {
            use tauri::Manager;
            let app_start = app.clone();
            let started = tokio::task::spawn_blocking(move || {
                let st = app_start.state::<crate::state::AppState>();
                crate::commands::video::video_generate(st.inner(), &args)
            })
            .await
            .map_err(|e| format!("Video start task failed: {e}"))??;

            let output_path = started
                .get("output")
                .and_then(Value::as_str)
                .ok_or_else(|| "Video engine did not return an output path.".to_string())?
                .to_string();

            loop {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                let app_poll = app.clone();
                let prog = tokio::task::spawn_blocking(move || {
                    let st = app_poll.state::<crate::state::AppState>();
                    crate::commands::video::video_progress(st.inner(), &Value::Null)
                })
                .await
                .map_err(|e| format!("Video progress poll failed: {e}"))??;

                let running = prog.get("running").and_then(Value::as_bool).unwrap_or(false);
                if !running {
                    if let Some(err) = prog.get("error").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                        return Err(err.to_string());
                    }
                    break;
                }
            }

            let out_clone = output_path.clone();
            let b64 = tokio::task::spawn_blocking(move || {
                crate::commands::media_cmds::read_media_file(out_clone)
            })
            .await
            .map_err(|e| format!("Video file read failed: {e}"))??;

            let mut res = started;
            res["video_base64"] = json!(b64);
            Ok(res)
        })
    }

    fn audio(&self, args: Value) -> MlxZukunft<'_> {
        let app = self.app.clone();
        Box::pin(async move {
            use tauri::Manager;
            let started = {
                let st = app.state::<crate::state::AppState>();
                crate::commands::music::music_generate(st.inner(), &args).await?
            };

            let output_path = started
                .get("output")
                .and_then(Value::as_str)
                .ok_or_else(|| "Music engine did not return an output path.".to_string())?
                .to_string();

            loop {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                let app_poll = app.clone();
                let prog = tokio::task::spawn_blocking(move || {
                    let st = app_poll.state::<crate::state::AppState>();
                    crate::commands::music::music_progress(st.inner(), &Value::Null)
                })
                .await
                .map_err(|e| format!("Music progress poll failed: {e}"))??;

                let running = prog.get("running").and_then(Value::as_bool).unwrap_or(false);
                if !running {
                    if let Some(err) = prog.get("error").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                        return Err(err.to_string());
                    }
                    break;
                }
            }

            let out_clone = output_path.clone();
            let b64 = tokio::task::spawn_blocking(move || {
                crate::commands::media_cmds::read_media_file(out_clone)
            })
            .await
            .map_err(|e| format!("Music file read failed: {e}"))??;

            let mut res = started;
            res["audio_base64"] = json!(b64);
            Ok(res)
        })
    }

    fn mesh3d(&self, args: Value) -> MlxZukunft<'_> {
        let app = self.app.clone();
        Box::pin(async move {
            use tauri::Manager;
            let started = {
                let st = app.state::<crate::state::AppState>();
                crate::commands::mesh3d::mesh3d_generate(st.inner(), &args).await?
            };

            let output_path = started
                .get("output")
                .and_then(Value::as_str)
                .ok_or_else(|| "3D engine did not return an output path.".to_string())?
                .to_string();

            loop {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                let app_poll = app.clone();
                let prog = tokio::task::spawn_blocking(move || {
                    let st = app_poll.state::<crate::state::AppState>();
                    crate::commands::mesh3d::mesh3d_progress(st.inner(), &Value::Null)
                })
                .await
                .map_err(|e| format!("3D progress poll failed: {e}"))??;

                let running = prog.get("running").and_then(Value::as_bool).unwrap_or(false);
                if !running {
                    if let Some(err) = prog.get("error").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                        return Err(err.to_string());
                    }
                    break;
                }
            }

            let out_clone = output_path.clone();
            let b64 = tokio::task::spawn_blocking(move || {
                crate::commands::media_cmds::read_media_file(out_clone)
            })
            .await
            .map_err(|e| format!("3D file read failed: {e}"))??;

            let mut res = started;
            res["mesh_base64"] = json!(b64);
            Ok(res)
        })
    }
}

#[cfg(test)]
mod local_creative_contract {
    #[test]
    fn local_video_route_documents_all_modes() {
        let docs = include_str!("local_api.rs");
        for name in ["animate", "scene", "swap_character", "motion_video", "consent"] {
            assert!(docs.contains(name), "missing local video field {name}");
        }
    }
}
