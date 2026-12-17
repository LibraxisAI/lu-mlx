//! Settings → Storage: one folder for everything LU downloads and makes.
//!
//! Discord "Storage Management" (12. and 17.10.2026) and
//! a report in #bug-reports: choose where the models go, all of them in one
//! folder (LU Engine, ComfyUI models, voice), choose where the gallery lives,
//! and stop filling drive C:. 3.0.7 had the pieces, each in its own row: the
//! model folder (read, and the LU Engine downloads into it), the voice engine
//! and LU's Python on another drive (`runtime_root`), and ComfyUI downloads
//! into ComfyUI's own folders. ComfyUI downloads and the gallery could not
//! leave the ComfyUI install, and nothing that was already there moved.
//!
//! One folder now, with three parts below it:
//!
//! * `Models`: the model folder of Settings (`custom_model_dir`). The LU
//!   Engine reads and downloads GGUFs there; ComfyUI is handed its
//!   ComfyUI-shaped subfolders (custom_models.rs) and, new, ComfyUI downloads
//!   go there too ([`COMFY_DOWNLOADS_KEY`], read in `comfy_user_paths`).
//! * `Gallery`: ComfyUI's output folder ([`GALLERY_KEY`]), passed as
//!   `--output-directory` to a ComfyUI that LU starts. Not on the Mac, whose
//!   pictures are not made by ComfyUI.
//! * `Runtime`: the voice engine, the read-aloud voices and LU's Python
//!   (`runtime_root`), which must not sit inside the model folder (its scan).
//!
//! On a Mac the engines are not ComfyUI but MLX, and they have stores of
//! their own (`media_store::MlxStore`): the image packs, the video models,
//! the hub cache, the LoRAs and the weights of Erase, music and 3D. Choosing
//! the folder writes `models_root` (`<folder>/Models`) as well, each store
//! follows it into `<folder>/Models/<store>` by the rule of
//! `media_store::pick_root`, and the gallery of the Mac (stills, clips,
//! tracks, 3D models) goes into `<folder>/Gallery/<sub>` by the same rule
//! ([`gallery_dir`]).
//!
//! Choosing the folder changes where NEW files go. Moving what is there is a
//! second, explicit step ([`storage_apply`] with `move_files`), and it follows
//! the rules of `storage_move`: a move and not a copy, the space checked
//! first, nothing overwritten, nothing deleted that was not moved.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::commands::custom_models::{self, RememberedRoot, COMFY_MODEL_FOLDERS};
use crate::runtime_root::{self, Kind};
use crate::state::AppState;
use crate::storage_move::{self, TreePlan, TreeReport};
use crate::os_error;

/// The one folder, as chosen. Shown in Settings; the parts below it are
/// stored under their own keys, so each part keeps working on its own.
pub const STORAGE_ROOT_KEY: &str = "storage_root";
/// True: ComfyUI downloads go into the model folder (`custom_model_dir`).
pub const COMFY_DOWNLOADS_KEY: &str = "comfy_downloads_in_model_folder";
/// The gallery: ComfyUI's output folder. Empty or missing is ComfyUI's own.
pub const GALLERY_KEY: &str = "comfy_output_dir";
/// W69: true when other computers use the folder too. Then only the models
/// live there; LU's Python, the voice engine and the gallery stay on this
/// computer (`shared_folder.rs` says why).
pub const SHARED_KEY: &str = "storage_shared";

/// The models root of the Mac's engines (`os_paths::configured_models_root`).
/// Written by [`choose_in`] on a Mac only, in lockstep with the model folder.
pub const MODELS_ROOT_KEY: &str = "models_root";

pub const MODELS_SUB: &str = "Models";
pub const GALLERY_SUB: &str = "Gallery";
pub const RUNTIME_SUB: &str = "Runtime";

/// Free space a move leaves on the drive, at least: the system and the next
/// download need room too.
const SPARE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// How the image sidecar of the Mac is named in the list of what a move stops.
const IMAGE_ENGINE: &str = "the image engine";

/// The four gallery folders of the Mac, as they are named below `Gallery`.
const GALLERY_SUBS: [&str; 4] = ["images", "videos", "music", "3d"];

static MOVING: AtomicBool = AtomicBool::new(false);
static CANCEL: AtomicBool = AtomicBool::new(false);

// ── what config.json says ───────────────────────────────────────────────────

fn read_json(config: &Path) -> serde_json::Value {
    std::fs::read_to_string(config)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .filter(|v: &serde_json::Value| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}))
}

fn path_key(json: &serde_json::Value, key: &str) -> Option<PathBuf> {
    json.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

/// LU's own choice for ComfyUI, as `comfy_user_paths` folds it in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LuChoice {
    /// ComfyUI downloads go below this folder, in ComfyUI's layout.
    pub downloads_root: Option<PathBuf>,
    pub gallery: Option<PathBuf>,
}

pub fn lu_choice_in(config: &Path) -> LuChoice {
    let json = read_json(config);
    let downloads = json.get(COMFY_DOWNLOADS_KEY).and_then(|v| v.as_bool()).unwrap_or(false);
    LuChoice {
        downloads_root: if downloads { path_key(&json, custom_models::REMEMBERED_ROOT_KEY) } else { None },
        gallery: path_key(&json, GALLERY_KEY),
    }
}

pub fn lu_choice() -> LuChoice {
    lu_choice_in(&crate::os_paths::app_config_json())
}

/// The folder a ComfyUI model of `key` goes into below `root`: the layout
/// that is there (`root/key` or `root/models/key`, the two the handover to
/// ComfyUI reads), else `root/key`.
pub fn comfy_dir_below(root: &Path, key: &str) -> PathBuf {
    [root.join(key), root.join("models").join(key)]
        .into_iter()
        .find(|p| p.is_dir())
        .unwrap_or_else(|| root.join(key))
}

/// The folder keys created below the model folder, so ComfyUI is handed every
/// one of them on its next start and sees a download the moment it lands.
/// The two old names (`clip`, `unet`) only when they are there already.
pub fn keys_to_create() -> impl Iterator<Item = &'static str> {
    COMFY_MODEL_FOLDERS.iter().copied().filter(|k| *k != "clip" && *k != "unet")
}

pub fn create_comfy_folders(root: &Path) -> std::io::Result<()> {
    for key in keys_to_create() {
        std::fs::create_dir_all(comfy_dir_below(root, key))?;
    }
    Ok(())
}

fn write_keys(config: &Path, values: &[(&str, serde_json::Value)]) -> Result<(), String> {
    crate::config_file::update(config, |json| {
        for (k, v) in values {
            json[*k] = v.clone();
        }
    })
}

/// `<storage_root>/Gallery` for the Mac's gallery, or None: no folder chosen,
/// or a folder shared with other computers (W69), whose gallery stays on
/// this one.
fn mac_gallery_root(json: &serde_json::Value) -> Option<PathBuf> {
    if json.get(SHARED_KEY).and_then(|v| v.as_bool()).unwrap_or(false) {
        return None;
    }
    path_key(json, STORAGE_ROOT_KEY).map(|root| root.join(GALLERY_SUB))
}

/// Where a gallery folder of the Mac (`images`, `videos`, `music`, `3d`) is
/// read and written. With a storage folder chosen (and not shared) that is
/// `<folder>/Gallery/<sub>` once it holds files or `legacy` holds none, and
/// `legacy` while its files were not moved: whole, never half here and half
/// there (`media_store::pick_root`). On Windows and Linux, and without a
/// storage folder, it is `legacy` as it always was. The four output roots
/// (`mlx::images_root`, `video::outputs_root`, `music::outputs_root`,
/// `mesh3d::outputs_root`) ask here and stay the one truth.
pub(crate) fn gallery_dir(sub: &str, legacy: PathBuf) -> PathBuf {
    if !cfg!(target_os = "macos") {
        return legacy;
    }
    match mac_gallery_root(&read_json(&crate::os_paths::app_config_json())) {
        Some(gallery) => crate::media_store::pick_root(Some(&gallery), sub, &legacy),
        None => legacy,
    }
}

/// If `active` is already at or inside `to` (for instance right after choosing
/// `root` "for new files only"), check `legacy` so unmoved stock in the old
/// folder is still planned and movable.
fn move_source(active: PathBuf, legacy: PathBuf, to: &Path) -> PathBuf {
    if storage_move::is_within(&active, to) || storage_move::is_within(&real_path(&active), &real_path(to)) {
        legacy
    } else {
        active
    }
}

/// The four gallery folders of the Mac for planning a move to `root`.
fn mac_gallery_for(root: &Path) -> Vec<(String, PathBuf)> {
    let config = crate::os_paths::config_root();
    let gallery = root.join(GALLERY_SUB);
    GALLERY_SUBS
        .iter()
        .zip([
            crate::commands::mlx::images_root(),
            crate::commands::video::outputs_root(),
            crate::commands::music::outputs_root(),
            crate::commands::mesh3d::outputs_root(),
        ])
        .map(|(sub, active)| (sub.to_string(), move_source(active, config.join(sub), &gallery.join(sub))))
        .collect()
}

/// Every store of the Mac's engines where it is now, by its id.
fn mac_stores_now() -> Vec<(String, PathBuf)> {
    crate::media_store::MlxStore::ALL
        .iter()
        .map(|store| (store.id().to_string(), crate::media_store::portable_root(*store)))
        .collect()
}

/// Every store of the Mac's engines for planning a move to `root`.
fn mac_stores_for(root: &Path) -> Vec<(String, PathBuf)> {
    let models = root.join(MODELS_SUB);
    crate::media_store::MlxStore::ALL
        .iter()
        .map(|store| {
            let id = store.id();
            (id.to_string(), move_source(crate::media_store::portable_root(*store), store.legacy_root(), &models.join(id)))
        })
        .collect()
}

// ── drives ──────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Drive {
    /// `C:\` on Windows, the mount point elsewhere.
    pub mount: String,
    pub free: u64,
    pub total: u64,
    /// The drive the system runs from (C: on Windows).
    pub system: bool,
}

fn system_mount() -> PathBuf {
    if cfg!(windows) {
        let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
        PathBuf::from(format!("{}\\", drive.trim_end_matches('\\')))
    } else {
        PathBuf::from("/")
    }
}

/// The drive `path` is on (its nearest existing folder decides, following
/// symlinks on Unix/macOS so a folder linked onto an external volume reports
/// that volume rather than the system drive).
pub fn drive_of(path: &Path) -> Option<Drive> {
    let existing = path.ancestors().find(|p| p.exists())?;
    let resolved = if cfg!(windows) { existing.to_path_buf() } else { real_path(existing) };
    let target = resolved.as_path();
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let disk = disks
        .iter()
        .filter(|d| storage_move::is_within(target, d.mount_point()))
        .max_by_key(|d| d.mount_point().as_os_str().len())?;
    let mount = disk.mount_point().to_path_buf();
    // On a Mac the data volume is mounted below / (System/Volumes/Data) and
    // the home folder reads as "/"; both are the system drive.
    let system = storage_move::same_volume(&mount, &system_mount())
        || (cfg!(target_os = "macos") && storage_move::same_volume(target, &crate::os_paths::home()));
    Some(Drive { mount: mount.to_string_lossy().to_string(), free: disk.available_space(), total: disk.total_space(), system })
}

// ── where things are ────────────────────────────────────────────────────────

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Place {
    /// `models`, `comfyModels`, `gallery`, `runtime`; on a Mac `models`,
    /// `mlx:<store>` for each store of its engines, `gallery`, `runtime`.
    pub id: String,
    pub path: String,
    pub drive: Option<Drive>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageStatus {
    pub root: Option<String>,
    /// This machine runs ComfyUI (not the Mac), so there are ComfyUI models
    /// and a ComfyUI gallery to place.
    pub comfy_here: bool,
    /// The ComfyUI install LU uses, if it knows one on this machine.
    pub comfy_path: Option<String>,
    pub comfy_downloads_in_model_folder: bool,
    /// This machine runs the Mac's MLX engines, so their stores and its
    /// gallery are places.
    pub mlx_here: bool,
    /// `models_root` in `config.json`, where the stores of the Mac's engines
    /// go.
    pub models_root: Option<String>,
    pub places: Vec<Place>,
    pub moving: bool,
    /// W69: the folder is marked as shared with other computers.
    pub shared: bool,
    /// The other computers that use the model folder, newest first.
    pub shared_with: Vec<crate::commands::shared_folder::ComputerNote>,
    pub example: String,
}

fn example_root() -> &'static str {
    if cfg!(windows) {
        "D:\\LU"
    } else if cfg!(target_os = "macos") {
        "/Volumes/Data/LU"
    } else {
        "/mnt/data/LU"
    }
}

/// The ComfyUI folder on this machine, or None (Mac, none known, or a
/// ComfyUI on another host whose folders are not ours to move).
fn local_comfy(state: &AppState) -> Option<PathBuf> {
    if !crate::commands::process::comfy_supported_here() {
        return None;
    }
    let host = state.comfy_host.lock().map(|h| h.clone()).unwrap_or_default();
    if !crate::commands::process::is_local_host(host.trim().trim_matches(|c| c == '[' || c == ']')) {
        return None;
    }
    let path = state.comfy_path.lock().ok().and_then(|p| p.clone())?;
    let path = PathBuf::from(path.trim());
    path.join("main.py").is_file().then_some(path)
}

fn model_folder() -> PathBuf {
    match custom_models::remembered_root() {
        RememberedRoot::Folder(dir) => PathBuf::from(dir),
        _ => crate::os_paths::builtin_models_dir(),
    }
}

fn place(id: &str, path: &Path) -> Place {
    Place { id: id.to_string(), path: path.to_string_lossy().to_string(), drive: drive_of(path) }
}

fn status_now(app: &AppHandle, state: &AppState) -> StorageStatus {
    let json = read_json(&crate::os_paths::app_config_json());
    let comfy = local_comfy(state);
    let mut places = vec![place("models", &model_folder())];
    let mlx_here = cfg!(target_os = "macos");
    if mlx_here {
        for (id, dir) in mac_stores_now() {
            places.push(place(&format!("mlx:{id}"), &dir));
        }
        // The folder above the stills: `<folder>/Gallery` once the gallery
        // lives in the storage folder, the app's config folder before.
        let images = crate::commands::mlx::images_root();
        places.push(place("gallery", images.parent().unwrap_or(&images)));
    } else if let Some(comfy) = &comfy {
        let user = crate::commands::comfy_user_paths::UserComfyPaths::discover(comfy);
        let downloads = user.write_dir("checkpoints").unwrap_or_else(|| comfy.join("models").join("checkpoints"));
        let downloads = downloads.parent().map(Path::to_path_buf).unwrap_or(downloads);
        places.push(place("comfyModels", &downloads));
        places.push(place("gallery", &user.output_dir_or(comfy)));
    }
    let defaults = crate::commands::runtime_folder::defaults(app);
    if let Some(voice) = runtime_root::current(Kind::Voice, &runtime_root::roots(), &defaults) {
        let shown = voice.parent().map(Path::to_path_buf).unwrap_or(voice);
        places.push(place("runtime", &shown));
    }
    let models_now = model_folder();
    let _ = crate::commands::shared_folder::announce(&models_now);
    StorageStatus {
        shared: json.get(SHARED_KEY).and_then(|v| v.as_bool()).unwrap_or(false),
        shared_with: crate::commands::shared_folder::others(&models_now),
        root: path_key(&json, STORAGE_ROOT_KEY).map(|p| p.to_string_lossy().to_string()),
        comfy_here: crate::commands::process::comfy_supported_here(),
        comfy_path: comfy.map(|p| p.to_string_lossy().to_string()),
        comfy_downloads_in_model_folder: json.get(COMFY_DOWNLOADS_KEY).and_then(|v| v.as_bool()).unwrap_or(false),
        mlx_here,
        models_root: path_key(&json, MODELS_ROOT_KEY).map(|p| p.to_string_lossy().to_string()),
        places,
        moving: MOVING.load(Ordering::SeqCst),
        example: example_root().to_string(),
    }
}

async fn blocking<T, F>(work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|_| "The storage task ended unexpectedly. Try again.".to_string())?
}

#[tauri::command]
pub async fn storage_status(app: AppHandle) -> Result<StorageStatus, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        Ok(status_now(&app, &state))
    })
    .await
}

// ── the plan ────────────────────────────────────────────────────────────────

/// One folder that would move.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemPlan {
    /// `luEngine`, `modelFolder`, `comfy:<key>`, `gallery`, `runtime:<kind>`;
    /// on a Mac also `mlx:<store>` and `gallery:<sub>`.
    pub id: String,
    /// `models`, `comfyModels`, `mlxModels`, `gallery`, `runtime`: the row it
    /// belongs to, in that order.
    pub group: String,
    pub from: String,
    pub to: String,
    pub plan: TreePlan,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoragePlan {
    pub root: String,
    pub models_dir: String,
    pub gallery_dir: Option<String>,
    pub runtime_dir: String,
    pub items: Vec<ItemPlan>,
    /// Bytes that have to be copied to the folder's drive.
    pub cross_bytes: u64,
    pub drive: Option<Drive>,
    pub enough_space: bool,
    /// Why the move cannot start right now, in a sentence. Choosing the folder
    /// for new files works anyway.
    pub blocker: Option<String>,
    /// Running engines LU stops for the move and starts again on demand.
    pub stops: Vec<String>,
    /// W69: planned as a shared folder (asked for, or other computers found).
    pub shared: bool,
    /// The other computers that use `<root>/Models` already.
    pub shared_with: Vec<crate::commands::shared_folder::ComputerNote>,
}

/// What a typed or picked folder has to clear. Created when missing, and
/// written to once, so a drive that is read-only or gone says so now.
pub fn check_root(raw: &str) -> Result<PathBuf, String> {
    let text = raw.trim();
    if text.is_empty() {
        return Err("Choose a folder first.".to_string());
    }
    if text.starts_with('~') {
        return Err(format!("\"{text}\" starts with ~. Use a full path, for example {}.", example_root()));
    }
    let path = PathBuf::from(text);
    if !path.is_absolute() {
        return Err(format!("\"{text}\" is not a full path. Use one that starts at the drive, for example {}.", example_root()));
    }
    std::fs::create_dir_all(&path).map_err(|e| {
        format!(
            "LU cannot create {}: {}. Check that the drive is connected and that your account may write there.",
            path.display(),
            os_error::io_english(&e)
        )
    })?;
    let probe = path.join(format!(".lu-storage-probe-{}", std::process::id()));
    std::fs::write(&probe, b"probe")
        .map_err(|e| format!("LU cannot write to {}: {}. Choose a folder your account may write to.", path.display(), os_error::io_english(&e)))?;
    let _ = std::fs::remove_file(&probe);
    Ok(path)
}

/// The folders to move for `root`, before anything is decided. Pure, for the
/// tests: every input is handed in.
pub fn items_for(
    root: &Path,
    lu_engine_default: &Path,
    model_folder: Option<&Path>,
    comfy: Option<&Path>,
    gallery_now: Option<&Path>,
    runtime_found: &[(Kind, PathBuf)],
) -> Result<Vec<ItemPlan>, String> {
    let models = root.join(MODELS_SUB);
    let mut out: Vec<ItemPlan> = Vec::new();
    let mut sources: Vec<PathBuf> = Vec::new();
    let mut push = |id: String, group: &str, from: &Path, to: &Path, out: &mut Vec<ItemPlan>| {
        if storage_move::is_within(from, to) || !from.is_dir() {
            return;
        }
        let plan = storage_move::plan_tree(from, to);
        sources.push(from.to_path_buf());
        if plan.files == 0 && plan.conflicts == 0 {
            return;
        }
        out.push(ItemPlan {
            id,
            group: group.to_string(),
            from: from.to_string_lossy().to_string(),
            to: to.to_string_lossy().to_string(),
            plan,
        });
    };
    push("luEngine".to_string(), "models", lu_engine_default, &models, &mut out);
    if let Some(folder) = model_folder.filter(|f| !storage_move::is_within(f, lu_engine_default) && *f != lu_engine_default) {
        push("modelFolder".to_string(), "models", folder, &models, &mut out);
    }
    if let Some(comfy) = comfy {
        for key in COMFY_MODEL_FOLDERS {
            let from = comfy.join("models").join(key);
            push(format!("comfy:{key}"), "comfyModels", &from, &comfy_dir_below(&models, key), &mut out);
        }
        if let Some(gallery) = gallery_now {
            push("gallery".to_string(), "gallery", gallery, &root.join(GALLERY_SUB), &mut out);
        }
    }
    for (kind, from) in runtime_found {
        let to = root.join(RUNTIME_SUB).join(kind.sub());
        if from == &to || !from.exists() {
            continue;
        }
        let bytes = runtime_root::tree_size(from);
        // The runtime move copies, checks and starts the copy before the old
        // folder goes (runtime_root::move_entry), so it needs its whole size
        // on the drive even within one drive.
        out.push(ItemPlan {
            id: format!("runtime:{}", kind.sub()),
            group: "runtime".to_string(),
            from: from.to_string_lossy().to_string(),
            to: to.to_string_lossy().to_string(),
            plan: TreePlan { files: 1, bytes, cross_bytes: bytes, same_volume: storage_move::same_volume(from, &to), conflicts: 0 },
        });
    }
    // A folder inside one of the folders that move would be carried into
    // itself.
    if let Some(src) = sources.iter().find(|s| storage_move::is_within(root, s)) {
        return Err(format!("{} is inside {}, which is one of the folders that move. Choose a folder outside of it.", root.display(), src.display()));
    }
    Ok(out)
}

/// `path` with its nearest existing folder followed through every link, for
/// comparing a folder with one that may not exist yet. On a Mac `/var` and
/// `/tmp` are links themselves, and an external drive can be reached by more
/// than one name.
fn real_path(path: &Path) -> PathBuf {
    let Some(existing) = path.ancestors().find(|p| p.exists()) else { return path.to_path_buf() };
    let rest = path.strip_prefix(existing).unwrap_or(Path::new(""));
    std::fs::canonicalize(existing).map(|real| real.join(rest)).unwrap_or_else(|_| path.to_path_buf())
}

/// The Mac's own folders to move for `root`, appended to what [`items_for`]
/// plans: each store of its engines into `<root>/Models/<store>` (group
/// `mlxModels`), and, unless the folder is shared (W69), each gallery folder
/// into `<root>/Gallery/<sub>` (group `gallery`). A folder that is a link
/// itself (a gallery folder left behind as a link by an earlier move), or
/// that is already at or inside its new place, is not planned. Pure, for the
/// tests: every place is handed in.
pub fn mac_items_for(
    root: &Path,
    stores: &[(String, PathBuf)],
    gallery: &[(String, PathBuf)],
    shared: bool,
) -> Result<Vec<ItemPlan>, String> {
    let models = root.join(MODELS_SUB);
    let mut wanted: Vec<(String, &str, &Path, PathBuf)> =
        stores.iter().map(|(id, from)| (format!("mlx:{id}"), "mlxModels", from.as_path(), models.join(id))).collect();
    if !shared {
        wanted.extend(gallery.iter().map(|(sub, from)| (format!("gallery:{sub}"), "gallery", from.as_path(), root.join(GALLERY_SUB).join(sub))));
    }
    let mut out = Vec::new();
    let mut sources: Vec<PathBuf> = Vec::new();
    for (id, group, from, to) in wanted {
        let is_link = std::fs::symlink_metadata(from).map(|m| m.file_type().is_symlink()).unwrap_or(false);
        if is_link || !from.is_dir() || storage_move::is_within(from, &to) || storage_move::is_within(&real_path(from), &real_path(&to)) {
            continue;
        }
        sources.push(from.to_path_buf());
        let plan = storage_move::plan_tree(from, &to);
        if plan.files == 0 && plan.conflicts == 0 {
            continue;
        }
        out.push(ItemPlan {
            id,
            group: group.to_string(),
            from: from.to_string_lossy().to_string(),
            to: to.to_string_lossy().to_string(),
            plan,
        });
    }
    if let Some(src) = sources.iter().find(|s| storage_move::is_within(root, s)) {
        return Err(format!("{} is inside {}, which is one of the folders that move. Choose a folder outside of it.", root.display(), src.display()));
    }
    Ok(out)
}

/// `items` with the Mac's items in their rows: after the models and the
/// gallery of ComfyUI, before the runtime. When an earlier `modelFolder` is
/// also the previous `models_root`, its child `mlx:*` subtrees are excluded
/// from `modelFolder` so each MLX store keeps its own independent row and
/// unticking one never carries it inside `modelFolder`.
fn with_mac_items(items: Vec<ItemPlan>, mac: Vec<ItemPlan>) -> Vec<ItemPlan> {
    let (runtime, base): (Vec<ItemPlan>, Vec<ItemPlan>) = items.into_iter().partition(|i| i.group == "runtime");
    let mlx_froms: Vec<PathBuf> = mac.iter().filter(|m| m.id.starts_with("mlx:")).map(|m| PathBuf::from(&m.from)).collect();
    let mut out: Vec<ItemPlan> = Vec::new();
    for mut item in base {
        if item.id == "modelFolder" {
            let from = PathBuf::from(&item.from);
            let exclude: Vec<PathBuf> = mlx_froms.iter().filter(|m| m.as_path() != from.as_path() && storage_move::is_within(m, &from)).cloned().collect();
            if !exclude.is_empty() {
                item.plan = storage_move::plan_tree_excluding(&from, Path::new(&item.to), &exclude);
                if item.plan.files == 0 && item.plan.conflicts == 0 {
                    continue;
                }
            }
        }
        out.push(item);
    }
    out.extend(mac);
    out.extend(runtime);
    out
}

/// Why a move cannot start on a Mac right now: an engine of the Mac is at
/// work on files that would move. In the words of the blocker line.
fn mlx_busy_reason(state: &AppState) -> Option<String> {
    let installs = [
        state.install_mlx_diffusion(),
        state.install_mlx_image_model(),
        state.install_mlx_video(),
        state.install_video_model(),
        state.install_music(),
        state.install_mesh3d(),
    ];
    let reason = if crate::commands::mlx::train::busy() {
        "A character is being trained on this Mac. Let the training finish or stop it, then move the files."
    } else if crate::commands::mlx::image_engine_busy() {
        "An image is being made. Let it finish or cancel it, then move the files."
    } else if state.video_process().lock().map(|child| child.is_some()).unwrap_or(true) {
        "A video is being made. Let it finish or cancel it, then move the files."
    } else if crate::commands::music::busy() {
        "A track is being made. Let it finish or cancel it, then move the files."
    } else if crate::commands::mesh3d::busy() {
        "A 3D model is being made. Let it finish or cancel it, then move the files."
    } else if installs.iter().any(|slot| slot.is_running()) {
        "An engine or a model is installing on this Mac. Let it finish or stop it in the Model Manager, then move the files."
    } else {
        return None;
    };
    Some(reason.to_string())
}

/// The engines that hold files open, and whether LU can stop them itself.
fn running(state: &AppState) -> (Vec<String>, Option<String>) {
    let mut stops = Vec::new();
    let mut blocker = None;
    let comfy_child = state.comfy_process.lock().map(|p| p.is_some()).unwrap_or(false);
    let port = state.comfy_port.lock().map(|p| *p).unwrap_or(8188);
    if comfy_child {
        stops.push("ComfyUI".to_string());
    } else if crate::commands::process::comfy_supported_here() && crate::commands::process::is_comfyui_running_on_port(port) {
        blocker = Some("A ComfyUI that LU did not start is running. Close it, then move the files.".to_string());
    }
    if state.bundled_engine.lock().map(|e| e.is_some()).unwrap_or(false) || state.bundled_embed.lock().map(|e| e.is_some()).unwrap_or(false) {
        stops.push("the LU Engine".to_string());
    }
    let downloading = state
        .downloads
        .lock()
        .map(|d| d.values().any(|p| matches!(p.status.as_str(), "connecting" | "downloading" | "pausing" | "paused")))
        .unwrap_or(false);
    if downloading {
        blocker = Some("A download is running or paused. Let it finish or cancel it in the Model Manager, then move the files.".to_string());
    }
    if blocker.is_none() {
        blocker = crate::commands::runtime_folder::busy_reason(state).map(str::to_string);
    }
    if cfg!(target_os = "macos") {
        if blocker.is_none() {
            blocker = mlx_busy_reason(state);
        }
        // The sidecar holds the hub cache it was started with, and that
        // cache is one of the folders that move.
        if crate::commands::mlx::sidecar_alive() {
            stops.push(IMAGE_ENGINE.to_string());
        }
    }
    if MOVING.load(Ordering::SeqCst) {
        blocker = Some("A move is already running.".to_string());
    }
    (stops, blocker)
}

/// W69: the gallery of this computer below a shared folder, in a folder of
/// its own, so two ComfyUIs never number their pictures into one place.
pub fn shared_gallery(root: &Path, machine_folder: &str) -> PathBuf {
    root.join(GALLERY_SUB).join(machine_folder)
}

/// W69: a plan for a shared folder. LU's Python and the voice engine are
/// built for this computer and stay on it, and the gallery moves into this
/// computer's own folder below `Gallery`. Pure, for the tests.
pub fn shared_items(items: Vec<ItemPlan>, gallery_to: &Path) -> Vec<ItemPlan> {
    items
        .into_iter()
        .filter(|i| i.group != "runtime")
        .map(|mut i| {
            if i.id == "gallery" {
                i.plan = storage_move::plan_tree(Path::new(&i.from), gallery_to);
                i.to = gallery_to.to_string_lossy().to_string();
            }
            i
        })
        .collect()
}

fn this_machine_folder() -> String {
    crate::commands::shared_folder::folder_name_for(
        &crate::commands::shared_folder::machine_name(),
        &crate::commands::shared_folder::machine_id(),
    )
}

fn plan_now(app: &AppHandle, state: &AppState, raw_root: &str, shared: Option<bool>) -> Result<StoragePlan, String> {
    let root = check_root(raw_root)?;
    let shared_with = crate::commands::shared_folder::others(&root.join(MODELS_SUB));
    // Other computers found in the folder make it shared whatever the switch
    // says: their notes are the proof, and taking their Python would be the
    // very fault this exists for.
    let shared = shared.unwrap_or(false) || !shared_with.is_empty();
    let comfy = local_comfy(state);
    let gallery_now = comfy.as_ref().map(|c| crate::commands::comfy_user_paths::UserComfyPaths::discover(c).output_dir_or(c));
    let defaults = crate::commands::runtime_folder::defaults(app);
    let roots = runtime_root::roots();
    let runtime_found: Vec<(Kind, PathBuf)> =
        Kind::ALL.iter().filter_map(|k| runtime_root::found(*k, &roots, &defaults).map(|p| (*k, p))).collect();
    let folder = match custom_models::remembered_root() {
        RememberedRoot::Folder(dir) => Some(PathBuf::from(dir)),
        _ => None,
    };
    let items = items_for(
        &root,
        &crate::os_paths::builtin_models_dir(),
        folder.as_deref(),
        comfy.as_deref(),
        gallery_now.as_deref(),
        &runtime_found,
    )?;
    let items = if shared { shared_items(items, &shared_gallery(&root, &this_machine_folder())) } else { items };
    let mac = cfg!(target_os = "macos");
    let items = if mac { with_mac_items(items, mac_items_for(&root, &mac_stores_for(&root), &mac_gallery_for(&root), shared)?) } else { items };
    let cross_bytes: u64 = items.iter().map(|i| i.plan.cross_bytes).sum();
    let drive = drive_of(&root);
    let enough_space = drive.as_ref().map(|d| d.free >= cross_bytes.saturating_add(SPARE_BYTES)).unwrap_or(true);
    let (stops, blocker) = running(state);
    Ok(StoragePlan {
        root: root.to_string_lossy().to_string(),
        models_dir: root.join(MODELS_SUB).to_string_lossy().to_string(),
        gallery_dir: if mac {
            // The Mac's gallery stays on this computer when the folder is shared.
            (!shared).then(|| root.join(GALLERY_SUB).to_string_lossy().to_string())
        } else {
            comfy.as_ref().map(|_| {
                if shared { shared_gallery(&root, &this_machine_folder()) } else { root.join(GALLERY_SUB) }.to_string_lossy().to_string()
            })
        },
        runtime_dir: root.join(RUNTIME_SUB).to_string_lossy().to_string(),
        items,
        cross_bytes,
        drive,
        enough_space,
        blocker,
        stops,
        shared,
        shared_with,
    })
}

/// What choosing `root` would mean: the folders, what would move, the space.
/// Creates the folder (and only it); changes no setting and moves nothing.
#[tauri::command]
pub async fn storage_plan(app: AppHandle, root: String, shared: Option<bool>) -> Result<StoragePlan, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        plan_now(&app, &state, &root, shared)
    })
    .await
}

// ── choosing and moving ─────────────────────────────────────────────────────

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemReport {
    pub id: String,
    pub group: String,
    pub from: String,
    pub to: String,
    pub report: TreeReport,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageApplied {
    pub root: String,
    /// The model folder to store in Settings (`hfDownloadPathOverride`).
    pub models_dir: String,
    pub gallery_dir: Option<String>,
    pub runtime_dir: String,
    /// `models_root` as `config.json` has it after the choice (a Mac writes
    /// `<folder>/Models`), or None.
    pub models_root: Option<String>,
    pub moved: Vec<ItemReport>,
    pub runtime: Vec<runtime_root::MoveOutcome>,
    /// What LU stopped for the move; each starts again when it is next used.
    pub stopped: Vec<String>,
    pub cancelled: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Progress<'a> {
    id: &'a str,
    done: u64,
    total: u64,
    all_done: u64,
    all_total: u64,
    file: String,
}

/// Store the folder as the one for new files. The model folder itself is
/// stored by the frontend too (`hfDownloadPathOverride`, which then hands it
/// to ComfyUI); it is written here as well so a ComfyUI that starts before the
/// frontend has pushed it down already reads the new folders.
fn choose(root: &Path, comfy_here: bool, shared: bool) -> Result<(PathBuf, Option<PathBuf>, PathBuf), String> {
    let me = Computer {
        id: crate::commands::shared_folder::machine_id(),
        name: crate::commands::shared_folder::machine_name(),
    };
    choose_in(root, comfy_here, shared, &crate::os_paths::app_config_json(), &runtime_root::Defaults::here(None), &me)
}

/// Which computer chooses, for [`choose_in`].
pub struct Computer {
    pub id: String,
    pub name: String,
}

/// [`choose`] with everything handed in that belongs to one computer: its
/// `config.json`, its default folders, its id and name. Two of these against
/// one folder are two computers, which is how the tests check W69.
pub fn choose_in(
    root: &Path,
    comfy_here: bool,
    shared: bool,
    config: &Path,
    defaults: &runtime_root::Defaults,
    me: &Computer,
) -> Result<(PathBuf, Option<PathBuf>, PathBuf), String> {
    let models = root.join(MODELS_SUB);
    std::fs::create_dir_all(&models).map_err(|e| format!("LU cannot create {}: {}.", models.display(), os_error::io_english(&e)))?;
    // The other computers see this one from now on.
    let _ = crate::commands::shared_folder::announce_in(&models, &me.id, &me.name);
    let gallery = if comfy_here {
        let g = if shared {
            shared_gallery(root, &crate::commands::shared_folder::folder_name_for(&me.name, &me.id))
        } else {
            root.join(GALLERY_SUB)
        };
        std::fs::create_dir_all(&g).map_err(|e| format!("LU cannot create {}: {}.", g.display(), os_error::io_english(&e)))?;
        create_comfy_folders(&models).map_err(|e| format!("LU cannot create the model folders in {}: {}.", models.display(), os_error::io_english(&e)))?;
        Some(g)
    } else {
        None
    };
    let mut roots_now = runtime_root::read_roots(config);
    // Shared: the Python and the voice engine stay on this computer. They
    // are built for it, and another computer that found them in the shared
    // folder would run on them (W69). A computer set up that way under 3.1.3
    // points into the shared folder already; that pointer goes, and LU sets
    // up its own Python here the next time one is needed. Nothing is deleted.
    if shared {
        roots_now = runtime_root::forget_below(config, root)?;
    }
    let runtime = if shared {
        runtime_root::current(Kind::Python, &roots_now, defaults)
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| defaults.data_dir.clone())
    } else {
        runtime_root::check_candidate(&root.join(RUNTIME_SUB).to_string_lossy(), defaults)?
    };
    let s = |p: &Path| serde_json::json!(p.to_string_lossy().to_string());
    let mut values: Vec<(&str, serde_json::Value)> = vec![
        (STORAGE_ROOT_KEY, s(root)),
        (custom_models::REMEMBERED_ROOT_KEY, s(&models)),
        (SHARED_KEY, serde_json::json!(shared)),
    ];
    // The Mac's engines read their stores below the models root, which goes
    // with the model folder. On Windows and Linux this choice never writes
    // it: there only the built-in engine reads it, and its folder is the
    // model folder above already.
    if cfg!(target_os = "macos") {
        values.push((MODELS_ROOT_KEY, s(&models)));
    }
    if let Some(g) = &gallery {
        values.push((COMFY_DOWNLOADS_KEY, serde_json::json!(true)));
        values.push((GALLERY_KEY, s(g)));
    }
    write_keys(config, &values)?;
    if !shared && roots_now.chosen.as_deref() != Some(runtime.as_path()) {
        runtime_root::write_roots(config, Some(&runtime))?;
    }
    Ok((models, gallery, runtime))
}

/// Choose `root` for everything LU downloads and makes from now on, and with
/// `move_files` move what is there already. `skip` names plan items (ids from
/// [`storage_plan`]) the user unticked.
#[tauri::command]
pub async fn storage_apply(
    app: AppHandle,
    root: String,
    move_files: bool,
    skip: Option<Vec<String>>,
    shared: Option<bool>,
) -> Result<StorageApplied, String> {
    let skip = skip.unwrap_or_default();
    let state = app.state::<AppState>();
    let plan = {
        let app = app.clone();
        let root = root.clone();
        blocking(move || {
            let state = app.state::<AppState>();
            plan_now(&app, &state, &root, shared)
        })
        .await?
    };
    if move_files {
        if let Some(why) = &plan.blocker {
            return Err(why.clone());
        }
        let wanted: u64 = plan.items.iter().filter(|i| !skip.contains(&i.id)).map(|i| i.plan.cross_bytes).sum();
        if let Some(drive) = &plan.drive {
            if drive.free < wanted.saturating_add(SPARE_BYTES) {
                return Err(format!(
                    "The move needs {} on {} and {} is free there (LU keeps {} spare). Nothing was moved or changed.",
                    gib(wanted),
                    drive.mount,
                    gib(drive.free),
                    gib(SPARE_BYTES)
                ));
            }
        }
        if MOVING.swap(true, Ordering::SeqCst) {
            return Err("A move is already running.".to_string());
        }
    }
    let comfy_here = local_comfy(&state).is_some();
    let mac = cfg!(target_os = "macos");
    // Where the image sidecar's hub cache is before the choice: a choice that
    // changes it needs the sidecar started again on the new one.
    let hf_before = crate::media_store::portable_root(crate::media_store::MlxStore::HfHome);
    let root_path = PathBuf::from(&plan.root);
    let chosen = {
        let root_path = root_path.clone();
        let shared = plan.shared;
        blocking(move || choose(&root_path, comfy_here, shared)).await
    };
    let (models, gallery, runtime) = match chosen {
        Ok(c) => c,
        Err(e) => {
            if move_files {
                MOVING.store(false, Ordering::SeqCst);
            }
            return Err(e);
        }
    };
    let mut applied = StorageApplied {
        root: plan.root.clone(),
        models_dir: models.to_string_lossy().to_string(),
        // On a Mac the gallery is the Mac's own, below the folder (none when
        // shared), as the plan said; elsewhere ComfyUI's output folder.
        gallery_dir: if mac { plan.gallery_dir.clone() } else { gallery.as_ref().map(|g| g.to_string_lossy().to_string()) },
        runtime_dir: runtime.to_string_lossy().to_string(),
        models_root: crate::os_paths::configured_models_root().map(|p| p.to_string_lossy().to_string()),
        moved: Vec::new(),
        runtime: Vec::new(),
        stopped: Vec::new(),
        cancelled: false,
    };
    if !move_files {
        // "For new files only": nothing moves, but a hub cache that is now
        // read from another folder is a sidecar to start again. Never while
        // it is at an image.
        if mac && crate::media_store::portable_root(crate::media_store::MlxStore::HfHome) != hf_before {
            let _ = blocking(|| {
                if crate::commands::mlx::sidecar_alive() && !crate::commands::mlx::image_engine_busy() {
                    crate::commands::mlx::stop_sidecar();
                }
                Ok(())
            })
            .await;
        }
        return Ok(applied);
    }

    CANCEL.store(false, Ordering::SeqCst);
    // Files the engines hold open cannot move on Windows. Both start again
    // the next time something needs them.
    {
        let app = app.clone();
        let stops = plan.stops.clone();
        applied.stopped = stops.clone();
        let _ = blocking(move || {
            let state = app.state::<AppState>();
            if stops.iter().any(|s| s == "ComfyUI") {
                let _ = crate::commands::process::stop_comfyui_blocking(&state);
            }
            crate::commands::engine::stop_engine_on_request(&state);
            crate::commands::engine::stop_embed_locked(&state);
            // The Mac's image sidecar holds the hub cache it started with.
            if stops.iter().any(|s| s == IMAGE_ENGINE) {
                crate::commands::mlx::stop_sidecar();
            }
            Ok(())
        })
        .await;
    }

    let model_exclude: Vec<PathBuf> = plan
        .items
        .iter()
        .filter(|i| i.id.starts_with("mlx:"))
        .map(|i| PathBuf::from(&i.from))
        .collect();
    let files: Vec<ItemPlan> = plan.items.iter().filter(|i| !skip.contains(&i.id) && i.group != "runtime").cloned().collect();
    let all_total: u64 = files.iter().map(|i| i.plan.bytes).sum();
    let moved = {
        let app = app.clone();
        blocking(move || {
            let mut out = Vec::new();
            let mut all_done = 0u64;
            let mut last = std::time::Instant::now() - std::time::Duration::from_secs(1);
            for item in files {
                if CANCEL.load(Ordering::SeqCst) {
                    break;
                }
                let (from, to) = (PathBuf::from(&item.from), PathBuf::from(&item.to));
                let exclude: Vec<PathBuf> = if mac && item.id == "modelFolder" {
                    model_exclude.iter().filter(|m| m.as_path() != from.as_path() && storage_move::is_within(m, &from)).cloned().collect()
                } else {
                    Vec::new()
                };
                let base = all_done;
                let mut emit_progress = |done: u64, file: &Path| {
                    if last.elapsed() >= std::time::Duration::from_millis(250) {
                        last = std::time::Instant::now();
                        let _ = app.emit(
                            "storage-move-progress",
                            Progress {
                                id: &item.id,
                                done,
                                total: item.plan.bytes,
                                all_done: base + done,
                                all_total,
                                file: file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                            },
                        );
                    }
                };
                let report = if exclude.is_empty() {
                    storage_move::move_tree(&from, &to, &CANCEL, &mut emit_progress)
                } else {
                    storage_move::move_tree_excluding(&from, &to, &CANCEL, &mut emit_progress, &exclude)
                };
                all_done = base + report.moved_bytes;
                // A gallery folder of the Mac that the move left empty becomes
                // a link to its new place: the gallery's history keeps the old
                // absolute paths, and they go on leading to the files.
                if mac && item.group == "gallery" && report.failed_count == 0 && !report.cancelled && report.kept == 0 {
                    storage_move::leave_link(&from, &to);
                }
                out.push(ItemReport { id: item.id.clone(), group: item.group.clone(), from: item.from.clone(), to: item.to.clone(), report });
            }
            Ok(out)
        })
        .await
    };
    match moved {
        Ok(m) => applied.moved = m,
        Err(e) => {
            MOVING.store(false, Ordering::SeqCst);
            return Err(e);
        }
    }
    applied.cancelled = CANCEL.load(Ordering::SeqCst) || applied.moved.iter().any(|m| m.report.cancelled);
    // The voice engine and the Python: their own move, which copies, starts
    // the copy once and only then hands the old folder to the trash.
    let runtime_wanted = plan.items.iter().any(|i| i.group == "runtime" && !skip.contains(&i.id));
    if runtime_wanted && !applied.cancelled {
        match crate::commands::runtime_folder::run_runtime_move(&app, &state).await {
            Ok(outcomes) => applied.runtime = outcomes,
            Err(e) => applied.runtime.push(runtime_root::MoveOutcome {
                kind: Kind::Voice,
                from: String::new(),
                to: applied.runtime_dir.clone(),
                status: runtime_root::MoveStatus::Failed,
                detail: e,
            }),
        }
    }
    MOVING.store(false, Ordering::SeqCst);
    Ok(applied)
}

/// Stop a running move between files (or inside a copy).
#[tauri::command]
pub fn storage_cancel() -> bool {
    let running = MOVING.load(Ordering::SeqCst);
    if running {
        CANCEL.store(true, Ordering::SeqCst);
    }
    running
}

fn gib(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn the_choice_is_read_from_config_and_the_downloads_need_the_switch() {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("config.json");
        let models = tmp.path().join("D").join("LU").join("Models");
        let gallery = tmp.path().join("D").join("LU").join("Gallery");
        std::fs::write(
            &config,
            serde_json::json!({
                "comfyui_port": 8188,
                "custom_model_dir": models.to_string_lossy(),
                "comfy_output_dir": gallery.to_string_lossy(),
            })
            .to_string(),
        )
        .unwrap();
        // A model folder alone (3.0.7 users) does not take the ComfyUI
        // downloads: that changed nothing for them.
        assert_eq!(lu_choice_in(&config), LuChoice { downloads_root: None, gallery: Some(gallery.clone()) });

        write_keys(&config, &[(COMFY_DOWNLOADS_KEY, serde_json::json!(true))]).unwrap();
        assert_eq!(lu_choice_in(&config), LuChoice { downloads_root: Some(models), gallery: Some(gallery) });
        // Every other key stays.
        assert_eq!(read_json(&config)["comfyui_port"], 8188);
    }

    #[test]
    fn a_relative_or_broken_value_is_no_choice() {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("config.json");
        std::fs::write(&config, r#"{"comfy_downloads_in_model_folder": true, "custom_model_dir": "models", "comfy_output_dir": " "}"#).unwrap();
        assert_eq!(lu_choice_in(&config), LuChoice::default());
        std::fs::write(&config, "not json").unwrap();
        assert_eq!(lu_choice_in(&config), LuChoice::default());
    }

    #[test]
    fn the_comfy_layout_that_is_there_wins_else_the_flat_one() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Models");
        std::fs::create_dir_all(root.join("models").join("loras")).unwrap();
        assert_eq!(comfy_dir_below(&root, "loras"), root.join("models").join("loras"));
        assert_eq!(comfy_dir_below(&root, "vae"), root.join("vae"));
        create_comfy_folders(&root).unwrap();
        assert!(root.join("checkpoints").is_dir() && root.join("diffusion_models").is_dir());
        assert!(!root.join("loras").exists(), "the layout that was there is kept");
        assert!(!root.join("clip").exists() && !root.join("unet").exists(), "no old key names are made");
    }

    #[test]
    fn the_plan_names_every_folder_that_moves_and_skips_empty_ones() {
        let tmp = tempfile::tempdir().unwrap();
        let c = tmp.path().join("C");
        let engine = c.join("AppData").join("engine").join("models");
        put(&engine.join("qwen.gguf"), b"gguf");
        let comfy = c.join("ComfyUI");
        put(&comfy.join("main.py"), b"");
        put(&comfy.join("models").join("loras").join("a.safetensors"), b"lora");
        std::fs::create_dir_all(comfy.join("models").join("vae")).unwrap();
        put(&comfy.join("output").join("LU_0001.png"), b"png");
        let voice = c.join("AppData").join("app").join("voice");
        put(&voice.join("install.json"), b"{}");
        let root = tmp.path().join("D").join("LU");

        let items = items_for(&root, &engine, None, Some(&comfy), Some(&comfy.join("output")), &[(Kind::Voice, voice.clone())]).unwrap();
        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["luEngine", "comfy:loras", "gallery", "runtime:voice"]);
        let lora = items.iter().find(|i| i.id == "comfy:loras").unwrap();
        assert_eq!(PathBuf::from(&lora.to), root.join("Models").join("loras"));
        assert_eq!(lora.plan.bytes, 4);
        assert_eq!(PathBuf::from(&items[2].to), root.join("Gallery"));
        assert_eq!(PathBuf::from(&items[3].to), root.join("Runtime").join("voice"));
        assert_eq!(items[3].plan.cross_bytes, 2, "the runtime move copies first, so it needs its size");
    }

    #[test]
    fn a_folder_inside_a_folder_that_moves_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let comfy = tmp.path().join("ComfyUI");
        put(&comfy.join("models").join("loras").join("a.safetensors"), b"lora");
        let engine = tmp.path().join("engine");
        let err = items_for(&comfy.join("models").join("loras").join("LU"), &engine, None, Some(&comfy), None, &[]).unwrap_err();
        assert!(err.contains("inside"), "{err}");
    }

    #[test]
    fn the_model_folder_already_in_place_is_not_moved_onto_itself() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("LU");
        put(&root.join("Models").join("x.gguf"), b"x");
        let engine = tmp.path().join("engine");
        let items = items_for(&root, &engine, Some(&root.join("Models")), None, None, &[]).unwrap();
        assert!(items.is_empty(), "{items:?}");
    }

    /// The real thing on a machine with two drives (C: and D: on Windows), run by
    /// hand: `LU_STORAGE_REAL_FROM=C:\\lu-work\\x\\src LU_STORAGE_REAL_TO=D:\\x\\LU
    /// cargo test real_move_across_drives -- --ignored --nocapture`. Only the
    /// two folders named there are written; the test makes its own files.
    #[test]
    #[ignore]
    fn real_move_across_drives() {
        let (Ok(from), Ok(to)) = (std::env::var("LU_STORAGE_REAL_FROM"), std::env::var("LU_STORAGE_REAL_TO")) else {
            panic!("set LU_STORAGE_REAL_FROM and LU_STORAGE_REAL_TO");
        };
        let mb: usize = std::env::var("LU_STORAGE_REAL_MB").ok().and_then(|v| v.parse().ok()).unwrap_or(200);
        let (from, to) = (PathBuf::from(from), PathBuf::from(to));
        assert!(!to.exists(), "the target must be new: {}", to.display());
        let body = |seed: u8, len: usize| -> Vec<u8> { (0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect() };
        let files = [
            ("checkpoints/big.safetensors", body(1, mb * 1024 * 1024)),
            ("loras/small.safetensors", body(2, 4096)),
            ("loras/sub/deeper.safetensors", body(3, 3 * 1024 * 1024 + 5)),
        ];
        for (rel, data) in &files {
            put(&from.join(rel), data);
        }
        // One already at the new place: it must stay untouched, and so must the original.
        put(&to.join("loras").join("small.safetensors"), b"already here");

        let df = drive_of(&from);
        let dt = drive_of(&to);
        println!("from {:?}\nto   {:?}", df, dt);
        let plan = storage_move::plan_tree(&from, &to);
        println!("plan {plan:?}");
        assert_eq!(plan.files, 2);
        assert_eq!(plan.conflicts, 1);
        if std::env::var("LU_STORAGE_EXPECT_CROSS").as_deref() == Ok("1") {
            assert!(!plan.same_volume, "two drives");
            assert_eq!(plan.cross_bytes, plan.bytes);
        }
        let started = std::time::Instant::now();
        let mut ticks = 0u32;
        let report = storage_move::move_tree(&from, &to, &AtomicBool::new(false), &mut |_, _| ticks += 1);
        println!("report {report:?} in {:.1} s, {ticks} progress calls", started.elapsed().as_secs_f64());
        assert_eq!((report.moved_files, report.kept, report.failed_count), (2, 1, 0));
        assert_eq!(std::fs::read(to.join(files[0].0)).unwrap(), files[0].1);
        assert_eq!(std::fs::read(to.join(files[2].0)).unwrap(), files[2].1);
        assert!(!from.join(files[0].0).exists() && !from.join(files[2].0).exists(), "moved, not copied");
        assert_eq!(std::fs::read(from.join(files[1].0)).unwrap(), files[1].1, "the one in the way stays at the old place");
        assert_eq!(std::fs::read(to.join(files[1].0)).unwrap(), b"already here");
        let parts = walkdir::WalkDir::new(&to).into_iter().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(storage_move::PART_SUFFIX)).count();
        assert_eq!(parts, 0, "no part file left");
        println!("OK");
    }

    /// The whole backend flow on two real drives, run by hand on a machine with two drives:
    /// a ComfyUI-shaped folder on the system drive, the Storage folder on
    /// another drive. Plan, move, choose, then what ComfyUI and the downloads
    /// read from it; at the end everything moves back, so the other drive
    /// keeps only empty folders.
    /// `LU_STORAGE_REAL_COMFY=C:\\lu-work\\w1\\comfy LU_STORAGE_REAL_ROOT=D:\\w1\\LU
    /// cargo test real_storage_flow_on_two_drives -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_storage_flow_on_two_drives() {
        let (Ok(comfy), Ok(root)) = (std::env::var("LU_STORAGE_REAL_COMFY"), std::env::var("LU_STORAGE_REAL_ROOT")) else {
            panic!("set LU_STORAGE_REAL_COMFY and LU_STORAGE_REAL_ROOT");
        };
        let (comfy, root) = (PathBuf::from(comfy), PathBuf::from(root));
        assert!(!comfy.exists() && !root.exists(), "both folders must be new");
        let engine = comfy.parent().unwrap().join("engine-models");
        let mb = |n: usize, seed: u8| -> Vec<u8> { (0..n * 1024 * 1024).map(|i| (i as u8) ^ seed).collect() };
        put(&comfy.join("main.py"), b"# not a ComfyUI");
        put(&comfy.join("models").join("checkpoints").join("model.safetensors"), &mb(64, 1));
        put(&comfy.join("models").join("loras").join("style.safetensors"), &mb(8, 2));
        put(&comfy.join("models").join("custom_thing").join("keep.bin"), b"not a ComfyUI key, stays");
        put(&comfy.join("output").join("LU_00001_.png"), &mb(2, 3));
        put(&comfy.join("output").join("video").join("LU_00002_.mp4"), &mb(3, 4));
        put(&engine.join("qwen.gguf"), &mb(16, 5));

        let items = items_for(&root, &engine, None, Some(&comfy), Some(&comfy.join("output")), &[]).unwrap();
        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        println!("plan {ids:?}");
        assert_eq!(ids, vec!["luEngine", "comfy:checkpoints", "comfy:loras", "gallery"]);
        let cross: u64 = items.iter().map(|i| i.plan.cross_bytes).sum();
        println!("cross {cross} bytes, root drive {:?}, comfy drive {:?}", drive_of(&root), drive_of(&comfy));
        if std::env::var("LU_STORAGE_EXPECT_CROSS").as_deref() == Ok("1") {
            assert!(items.iter().all(|i| !i.plan.same_volume), "two drives");
            assert_eq!(cross, (64 + 8 + 2 + 3 + 16) * 1024 * 1024);
        }

        let started = std::time::Instant::now();
        for item in &items {
            let r = storage_move::move_tree(Path::new(&item.from), Path::new(&item.to), &AtomicBool::new(false), &mut |_, _| {});
            println!("{} -> {}: {r:?}", item.from, item.to);
            assert_eq!((r.failed_count, r.kept, r.cancelled), (0, 0, false), "{}", item.id);
        }
        println!("moved in {:.1} s", started.elapsed().as_secs_f64());
        assert_eq!(std::fs::read(root.join("Models").join("checkpoints").join("model.safetensors")).unwrap(), mb(64, 1));
        assert_eq!(std::fs::read(root.join("Models").join("qwen.gguf")).unwrap(), mb(16, 5));
        assert_eq!(std::fs::read(root.join("Gallery").join("video").join("LU_00002_.mp4")).unwrap(), mb(3, 4));
        assert!(!comfy.join("models").join("loras").join("style.safetensors").exists());
        assert!(comfy.join("models").join("custom_thing").join("keep.bin").is_file(), "only ComfyUI's model keys move");

        // What the choice makes of it, against a config of its own.
        let config = root.parent().unwrap().join("w1-config.json");
        let models = root.join("Models");
        create_comfy_folders(&models).unwrap();
        write_keys(&config, &[
            (custom_models::REMEMBERED_ROOT_KEY, serde_json::json!(models.to_string_lossy())),
            (COMFY_DOWNLOADS_KEY, serde_json::json!(true)),
            (GALLERY_KEY, serde_json::json!(root.join("Gallery").to_string_lossy())),
        ]).unwrap();
        let mut user = crate::commands::comfy_user_paths::UserComfyPaths::default();
        user.take_lu_storage(&lu_choice_in(&config), &config);
        assert!(storage_move::is_within(&user.write_dir("loras").unwrap(), &models));
        assert!(storage_move::is_within(&user.write_dir("diffusion_models").unwrap(), &models));
        assert_eq!(user.output_dir_or(&comfy), root.join("Gallery"));
        let args = user.launch_args();
        println!("ComfyUI args {args:?}");
        assert!(args.windows(2).any(|w| w[0] == "--output-directory" && Path::new(&w[1]) == root.join("Gallery")));
        let yaml_file = root.parent().unwrap().join("w1-extra.yaml");
        let res = custom_models::sync_custom_model_paths_to(&yaml_file, Some(&models.to_string_lossy())).unwrap();
        let yaml = std::fs::read_to_string(&yaml_file).unwrap();
        println!("yaml folders {}", res["folders"]);
        assert!(yaml.contains("checkpoints:") && yaml.contains("loras:") && yaml.contains("vae:"), "{yaml}");

        // And back, so the other drive keeps nothing but empty folders. The
        // ComfyUI folders first: the LU Engine part is the whole Models folder.
        for item in items.iter().rev() {
            let r = storage_move::move_tree(Path::new(&item.to), Path::new(&item.from), &AtomicBool::new(false), &mut |_, _| {});
            assert_eq!(r.failed_count, 0, "back: {}", item.id);
        }
        let left = walkdir::WalkDir::new(&root).into_iter().flatten().filter(|e| e.file_type().is_file()).count();
        assert_eq!(left, 0, "no file left on the other drive");
        assert_eq!(std::fs::read(comfy.join("models").join("checkpoints").join("model.safetensors")).unwrap(), mb(64, 1));
        println!("OK");
    }

    #[test]
    fn check_root_wants_a_full_path_and_a_folder_it_can_write() {
        assert!(check_root("").is_err());
        assert!(check_root("~/LU").unwrap_err().contains("~"));
        assert!(check_root("LU").unwrap_err().contains("full path"));
        let tmp = tempfile::tempdir().unwrap();
        let ok = check_root(&tmp.path().join("new").join("LU").to_string_lossy()).unwrap();
        assert!(ok.is_dir());
        assert_eq!(std::fs::read_dir(&ok).unwrap().count(), 0, "the probe is gone again");
    }

    // ── W69: two computers on one folder ──────────────────────────────────

    struct Pc {
        config: PathBuf,
        defaults: runtime_root::Defaults,
        me: Computer,
    }

    fn pc(base: &Path, name: &str, id: &str) -> Pc {
        let data = base.join(name).join("data");
        // Each computer has its own Python already, as a real one would.
        put(&data.join("python").join(crate::private_python::COMPLETE_MARKER), b"sha");
        Pc {
            config: base.join(name).join("config").join("config.json"),
            defaults: runtime_root::Defaults { data_dir: data, app_data_dir: None },
            me: Computer { id: id.to_string(), name: name.to_string() },
        }
    }

    fn python_of(pc: &Pc) -> Option<PathBuf> {
        runtime_root::found(Kind::Python, &runtime_root::read_roots(&pc.config), &pc.defaults)
    }

    #[test]
    fn w69_the_fault_as_it_was_the_second_computer_runs_on_the_first_ones_python() {
        // The layout of 3.1.3 and before: no "shared" at all, so both
        // computers chose the folder the same way.
        let tmp = tempfile::tempdir().unwrap();
        let share = tmp.path().join("share").join("LU");
        let studio = pc(tmp.path(), "STUDIO", "id-studio-1");
        let laptop = pc(tmp.path(), "LAPTOP", "id-laptop-2");

        choose_in(&share, true, false, &studio.config, &studio.defaults, &studio.me).unwrap();
        // STUDIO moved its Python into the folder, as "Move the files" does.
        put(&share.join(RUNTIME_SUB).join("python").join(crate::private_python::COMPLETE_MARKER), b"sha");
        assert_eq!(python_of(&studio), Some(share.join(RUNTIME_SUB).join("python")));

        let (_, laptop_gallery, _) = choose_in(&share, true, false, &laptop.config, &laptop.defaults, &laptop.me).unwrap();
        // The fault: LAPTOP now runs on STUDIO's Python. ComfyUI's
        // environment is built from it, so it goes when STUDIO repairs,
        // moves or removes that Python, with the models still on the disk.
        assert_eq!(python_of(&laptop), Some(share.join(RUNTIME_SUB).join("python")));
        // And both ComfyUIs number their pictures into one folder.
        assert_eq!(laptop_gallery, Some(share.join(GALLERY_SUB)));
    }

    #[test]
    fn w69_shared_the_second_computer_keeps_its_own_python_and_gallery() {
        let tmp = tempfile::tempdir().unwrap();
        let share = tmp.path().join("share").join("LU");
        let studio = pc(tmp.path(), "STUDIO", "id-studio-1");
        let laptop = pc(tmp.path(), "LAPTOP", "id-laptop-2");

        choose_in(&share, true, false, &studio.config, &studio.defaults, &studio.me).unwrap();
        put(&share.join(RUNTIME_SUB).join("python").join(crate::private_python::COMPLETE_MARKER), b"sha");

        // STUDIO's note is in the folder, so LAPTOP's plan says shared.
        let seen = crate::commands::shared_folder::others_in(&share.join(MODELS_SUB), &laptop.me.id, u64::MAX / 2);
        assert!(seen.is_empty(), "far in the future the note is stale; checked with now below");
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let seen = crate::commands::shared_folder::others_in(&share.join(MODELS_SUB), &laptop.me.id, now);
        assert_eq!(seen.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), vec!["STUDIO"]);

        let (models, gallery, runtime) = choose_in(&share, true, true, &laptop.config, &laptop.defaults, &laptop.me).unwrap();
        assert_eq!(models, share.join(MODELS_SUB), "the models are shared");
        assert_eq!(python_of(&laptop), Some(laptop.defaults.data_dir.join("python")), "LAPTOP keeps its own Python");
        assert_eq!(runtime, laptop.defaults.data_dir, "and says where it stays");
        let gallery = gallery.unwrap();
        assert!(gallery.starts_with(share.join(GALLERY_SUB)) && gallery != share.join(GALLERY_SUB), "a gallery folder of its own: {}", gallery.display());
        let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&laptop.config).unwrap()).unwrap();
        assert_eq!(json[SHARED_KEY], serde_json::json!(true));
        // STUDIO, which chose first, still runs on its own Python in the folder.
        assert_eq!(python_of(&studio), Some(share.join(RUNTIME_SUB).join("python")));
    }

    #[test]
    fn w69_a_shared_plan_moves_no_python_and_puts_the_gallery_in_its_own_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let from_gallery = tmp.path().join("ComfyUI").join("output");
        put(&from_gallery.join("a.png"), b"png");
        let tree = storage_move::plan_tree(&from_gallery, &tmp.path().join("x"));
        let items = vec![
            ItemPlan { id: "luEngine".into(), group: "models".into(), from: "a".into(), to: "b".into(), plan: tree.clone() },
            ItemPlan { id: "gallery".into(), group: "gallery".into(), from: from_gallery.to_string_lossy().to_string(), to: "old".into(), plan: tree.clone() },
            ItemPlan { id: "runtime:python".into(), group: "runtime".into(), from: "c".into(), to: "d".into(), plan: tree },
        ];
        let mine = tmp.path().join("share").join(GALLERY_SUB).join("LAPTOP-abc123");
        let out = shared_items(items, &mine);
        assert_eq!(out.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), vec!["luEngine", "gallery"]);
        assert_eq!(out[1].to, mine.to_string_lossy());
        assert_eq!(out[1].plan.files, 1);
    }

    #[test]
    fn w69_a_computer_set_up_the_old_way_lets_go_of_the_shared_python() {
        let tmp = tempfile::tempdir().unwrap();
        let share = tmp.path().join("share").join("LU");
        let studio = pc(tmp.path(), "STUDIO", "id-studio-1");
        let laptop = pc(tmp.path(), "LAPTOP", "id-laptop-2");
        choose_in(&share, true, false, &studio.config, &studio.defaults, &studio.me).unwrap();
        put(&share.join(RUNTIME_SUB).join("python").join(crate::private_python::COMPLETE_MARKER), b"sha");
        // LAPTOP as 3.1.3 left it: on STUDIO's Python.
        choose_in(&share, true, false, &laptop.config, &laptop.defaults, &laptop.me).unwrap();
        assert_eq!(python_of(&laptop), Some(share.join(RUNTIME_SUB).join("python")));
        // The same folder chosen again as shared.
        choose_in(&share, true, true, &laptop.config, &laptop.defaults, &laptop.me).unwrap();
        assert_eq!(python_of(&laptop), Some(laptop.defaults.data_dir.join("python")));
        assert!(runtime_root::read_roots(&laptop.config).history.iter().all(|p| !p.starts_with(&share)), "not in the earlier folders either");
        assert!(share.join(RUNTIME_SUB).join("python").join(crate::private_python::COMPLETE_MARKER).is_file(), "STUDIO's Python is left alone");
    }

    #[test]
    fn choose_in_writes_models_root_in_lockstep_on_macos_only() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("External").join("LU");
        let machine = pc(tmp.path(), "MAC", "id-mac-1");
        let (models, _, _) = choose_in(&root, false, false, &machine.config, &machine.defaults, &machine.me).unwrap();
        let json = read_json(&machine.config);
        assert_eq!(path_key(&json, STORAGE_ROOT_KEY), Some(root.clone()));
        assert_eq!(path_key(&json, custom_models::REMEMBERED_ROOT_KEY), Some(models.clone()));
        if cfg!(target_os = "macos") {
            assert_eq!(path_key(&json, MODELS_ROOT_KEY), Some(models));
        } else {
            assert_eq!(path_key(&json, MODELS_ROOT_KEY), None);
        }
    }

    #[test]
    fn mac_items_for_plans_mlx_and_gallery_skips_links_and_drops_gallery_when_shared() {
        let tmp = tempfile::tempdir().unwrap();
        let old_mflux = tmp.path().join("data").join("mlx").join("mflux");
        put(&old_mflux.join("pack").join("weights.safetensors"), b"12345");
        let old_loras = tmp.path().join("data").join("loras");
        std::fs::create_dir_all(&old_loras).unwrap(); // empty -> skipped
        let old_images = tmp.path().join("config").join("images");
        put(&old_images.join("mlx-1.png"), b"png");
        let root = tmp.path().join("Drive").join("LU");

        let stores = vec![("mflux".to_string(), old_mflux.clone()), ("loras".to_string(), old_loras)];
        let gallery = vec![("images".to_string(), old_images.clone())];

        let planned = mac_items_for(&root, &stores, &gallery, false).unwrap();
        let ids: Vec<&str> = planned.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["mlx:mflux", "gallery:images"]);
        assert_eq!(planned[0].group, "mlxModels");
        assert_eq!(PathBuf::from(&planned[0].to), root.join("Models").join("mflux"));
        assert_eq!(planned[1].group, "gallery");
        assert_eq!(PathBuf::from(&planned[1].to), root.join("Gallery").join("images"));

        // Shared folder omits gallery:* items on macOS.
        let shared_plan = mac_items_for(&root, &stores, &gallery, true).unwrap();
        assert_eq!(shared_plan.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), vec!["mlx:mflux"]);

        // Choosing a folder inside a source is refused.
        assert!(mac_items_for(&old_mflux.join("sub"), &stores, &gallery, false).is_err());

        #[cfg(unix)]
        {
            let link_gallery = tmp.path().join("link-images");
            std::os::unix::fs::symlink(&old_images, &link_gallery).unwrap();
            let with_link = mac_items_for(&root, &[], &[("images".to_string(), link_gallery)], false).unwrap();
            assert!(with_link.is_empty(), "a symlink source is never re-planned");
        }
    }

    #[test]
    fn with_mac_items_excludes_mlx_subtrees_from_an_earlier_models_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let prev_models = tmp.path().join("OldDrive").join("LU").join("Models");
        put(&prev_models.join("chat.gguf"), b"gguf");
        put(&prev_models.join("mflux").join("pack.safetensors"), b"mflux-bytes");
        let next_root = tmp.path().join("NewDrive").join("LU");

        let base = items_for(&next_root, &tmp.path().join("empty-engine"), Some(&prev_models), None, None, &[]).unwrap();
        let mac = mac_items_for(&next_root, &[("mflux".to_string(), prev_models.join("mflux"))], &[], false).unwrap();
        let merged = with_mac_items(base, mac);
        assert_eq!(merged.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), vec!["modelFolder", "mlx:mflux"]);
        assert_eq!(merged[0].plan.files, 1, "modelFolder counts only chat.gguf, not mflux");
        assert_eq!(merged[1].plan.files, 1, "mlx:mflux keeps its own row");
    }

    #[test]
    fn mac_stores_include_both_3d_models_and_every_mlx_store() {
        let now = mac_stores_now();
        let ids: Vec<&str> = now.iter().map(|(id, _)| id.as_str()).collect();
        for expected in ["mflux", "mlx-video", "hf-home", "loras", "mlx-lama", "acestep", "mesh3d", "mesh3d-sf3d"] {
            assert!(ids.contains(&expected), "missing store {expected} in {ids:?}");
        }
        let tmp = tempfile::tempdir().unwrap();
        let old_sf3d = tmp.path().join("data").join("mesh3d-sf3d").join("weights");
        put(&old_sf3d.join("model.safetensors"), b"sf3d");
        let root = tmp.path().join("Drive").join("LU");
        let planned = mac_items_for(&root, &[("mesh3d-sf3d".to_string(), old_sf3d)], &[], false).unwrap();
        assert_eq!(planned.len(), 1);
        assert_eq!(planned[0].id, "mlx:mesh3d-sf3d");
        assert_eq!(planned[0].group, "mlxModels");
        assert_eq!(PathBuf::from(&planned[0].to), root.join("Models").join("mesh3d-sf3d"));
    }

    #[cfg(unix)]
    #[test]
    fn drive_of_resolves_symlinks_to_real_target_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let real_target = tmp.path().join("external").join("loras");
        std::fs::create_dir_all(&real_target).unwrap();
        let link_dir = tmp.path().join("app-support-link");
        std::os::unix::fs::symlink(&real_target, &link_dir).unwrap();

        let direct = drive_of(&real_target).expect("drive_of resolves real target");
        let via_link = drive_of(&link_dir.join("future-model.safetensors")).expect("drive_of resolves through symlink");
        assert_eq!(via_link.mount, direct.mount);
        assert_eq!(via_link.system, direct.system);
    }
}
