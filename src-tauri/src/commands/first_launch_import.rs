//! First-launch import of upstream Locally Uncensored data into the macOS fork.
//!
//! This is not the Linux AppImage self-migrate (`self_migrate.rs`) and not
//! the updater. A separately installed macOS fork may copy a **sanitized**
//! durable store backup plus referenced chat attachments into the fork's
//! own [`crate::os_paths`] directories. The original profile is never
//! written. Existing fork files are never replaced. Partial runs are
//! retried by skipping names that already landed.
//!
//! Production commands resolve the live upstream root only outside tests
//! and only on macOS. Tests inject synthetic directories and never call
//! `dirs`.

// The importer only runs in the macOS fork; Linux and Windows compile it for
// the shared tests and the "not available" commands.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use crate::app_identity::KEYCHAIN_SERVICE;
// The upstream names are read only by the live macOS resolver and by the
// macOS tests.
#[cfg(target_os = "macos")]
use crate::app_identity::UPSTREAM_KEYCHAIN_SERVICE;
#[cfg(all(not(test), desktop, target_os = "macos"))]
use crate::app_identity::UPSTREAM_APP_DIR;
use crate::commands::chat_attachments::attachment_ids_in;
use crate::commands::system::{backup_candidates, is_usable_backup, pick_backup};
use crate::os_error;
use serde_json::{json, Map, Value};
use std::io::{Read, Write};
use std::path::Path;
#[cfg(all(not(test), desktop, target_os = "macos"))]
use std::path::PathBuf;

/// Store keys restore would hydrate but that must not travel into a new
/// product: tokens, opt-in grants, shell trust, remote pairing.
pub const EXCLUDED_STORE_KEYS: &[&str] = &[
    "locally-uncensored-permissions",
    "locally-uncensored-command-rules",
    "locally-uncensored-mcp-servers",
    "locally-uncensored-computer",
    "lu-local-api",
    "lu-providers",
    "lu-mobile-remote",
    "lu-mobile-remote-desktops",
    "lu-mobile-remote-token",
    "lu-cloud-gate",
    "lu-pending-cloud-jobs",
    "lu-cloud-submit-intents",
    "lu-update-checker-v2",
];

/// Persist-blob fields stripped from `chat-settings` in addition to dropping
/// the onboarding marker so the fork wizard still runs.
const SCRUB_SETTING_FIELDS: &[&str] = &[
    "onboardingDone",
    "braveApiKey",
    "tavilyApiKey",
    "youApiKey",
    "hfToken",
    "civitaiApiKey",
];

pub const INCLUDE_DISCLOSURE: &[&str] = &[
    "Existing model and storage folder paths, when unset in the fork",
    "Conversations, chat look, and referenced local attachments",
    "Preferences restore already reads (theme, UI, models list, downloads metadata, gallery, RAG chunks)",
    "The durable store_backup.json snapshot (sanitized) that restore_stores hydrates",
];

pub const EXCLUDE_DISCLOSURE: &[&str] = &[
    "Provider API keys and the macOS Keychain (this fork uses a separate service)",
    "Local API token, search API keys, and cloud submit/gate state",
    "MCP servers and their environment, shell permissions, command rules, computer-control grants",
    "Remote pairing and mobile remote state",
    "Onboarding completion marker (the fork wizard still runs)",
    "Models, caches, WebKit data, logs, other config.json fields, and the agent workspace",
];

const STORE_BACKUP: &str = "store_backup.json";
const RAG_BACKUP: &str = "rag_chunks_backup.json";
const ATTACHMENTS: &str = "chat-attachments";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub copied: Vec<String>,
    pub skipped: Vec<String>,
    pub refused: Vec<String>,
    pub excluded_keys: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Probe {
    pub available: bool,
    pub store_backup: bool,
    pub rag_chunks: bool,
    pub attachments: usize,
    pub includes: Vec<String>,
    pub excludes: Vec<String>,
}

/// Probe a synthetic or live **stores** directory. Does not write.
pub fn probe_persistent(source: &Path) -> Probe {
    let backup = read_picked_backup(source);
    let rag = source.join(RAG_BACKUP).is_file();
    let attachments = backup
        .as_deref()
        .map(attachment_ids_in)
        .map(|ids| {
            ids.into_iter()
                .filter(|id| source.join(ATTACHMENTS).join(id).exists())
                .count()
        })
        .unwrap_or(0);
    Probe {
        available: backup.is_some() || rag,
        store_backup: backup.as_deref().is_some_and(is_usable_backup),
        rag_chunks: rag,
        attachments,
        includes: INCLUDE_DISCLOSURE.iter().map(|s| (*s).to_string()).collect(),
        excludes: EXCLUDE_DISCLOSURE.iter().map(|s| (*s).to_string()).collect(),
    }
}

/// Copy the allowlisted snapshot from `source` stores into `dest` stores.
/// Never writes `source`. Never replaces a file that already exists in `dest`.
pub fn import_between(source: &Path, dest: &Path) -> Result<ImportReport, String> {
    if paths_overlap(source, dest) {
        return Err("Refusing to import a profile onto itself".into());
    }
    let mut report = ImportReport::default();
    std::fs::create_dir_all(dest).map_err(|e| os_error::english(&e))?;

    if let Some(raw) = read_picked_backup(source) {
        let (sanitized, dropped) = sanitize_store_backup(&raw)?;
        report.excluded_keys = dropped;
        match write_new_file(&dest.join(STORE_BACKUP), sanitized.as_bytes())? {
            WriteOutcome::Copied => report.copied.push(STORE_BACKUP.into()),
            WriteOutcome::Skipped => report.skipped.push(STORE_BACKUP.into()),
        }
        copy_referenced_attachments(source, dest, &sanitized, &mut report)?;
    }

    let rag_src = source.join(RAG_BACKUP);
    if rag_src.is_file() {
        match copy_regular_file(&rag_src, &dest.join(RAG_BACKUP), source, dest)? {
            CopyOutcome::Copied => report.copied.push(RAG_BACKUP.into()),
            CopyOutcome::Skipped => report.skipped.push(RAG_BACKUP.into()),
            CopyOutcome::Refused(why) => report.refused.push(format!("{RAG_BACKUP}: {why}")),
        }
    }

    // The onboarding marker (`onboarding_done`) is never copied and never
    // created here, so the fork wizard still runs; whatever the fork already
    // wrote stays.
    Ok(report)
}

fn read_picked_backup(source: &Path) -> Option<String> {
    pick_backup(
        backup_candidates(source)
            .into_iter()
            .filter(|p| !p.is_symlink())
            .filter_map(|p| std::fs::read_to_string(p).ok()),
    )
}

pub fn sanitize_store_backup(raw: &str) -> Result<(String, Vec<String>), String> {
    let mut map: Map<String, Value> = serde_json::from_str(raw)
        .map_err(|_| "Upstream store backup is not a JSON object".to_string())?;
    let mut dropped = Vec::new();
    for key in EXCLUDED_STORE_KEYS {
        if map.remove(*key).is_some() {
            dropped.push((*key).to_string());
        }
    }
    if let Some(Value::String(blob)) = map.get_mut("chat-settings") {
        *blob = scrub_chat_settings(blob);
    }
    Ok((Value::Object(map).to_string(), dropped))
}

fn scrub_chat_settings(blob: &str) -> String {
    let mut value: Value = match serde_json::from_str(blob) {
        Ok(v) => v,
        Err(_) => return blob.to_string(),
    };
    scrub_value(&mut value);
    value.to_string()
}

fn scrub_value(value: &mut Value) {
    let Value::Object(map) = value else { return };
    for field in SCRUB_SETTING_FIELDS {
        map.remove(*field);
    }
    let extra: Vec<String> = map
        .keys()
        .filter(|k| {
            let lower = k.to_ascii_lowercase();
            lower.contains("apikey")
                || lower.ends_with("secret")
                || lower.ends_with("password")
                || (lower.ends_with("token") && lower != "maxtokens")
        })
        .cloned()
        .collect();
    for key in extra {
        map.remove(&key);
    }
    for child in map.values_mut() {
        scrub_value(child);
    }
}

fn copy_referenced_attachments(
    source: &Path,
    dest: &Path,
    sanitized_backup: &str,
    report: &mut ImportReport,
) -> Result<(), String> {
    let ids = attachment_ids_in(sanitized_backup);
    if ids.is_empty() {
        return Ok(());
    }
    let src_dir = source.join(ATTACHMENTS);
    let dest_dir = dest.join(ATTACHMENTS);
    std::fs::create_dir_all(&dest_dir).map_err(|e| os_error::english(&e))?;
    for id in ids {
        let src = src_dir.join(&id);
        if !src.exists() {
            continue;
        }
        let dest_file = dest_dir.join(&id);
        match copy_regular_file(&src, &dest_file, source, dest)? {
            CopyOutcome::Copied => report.copied.push(format!("{ATTACHMENTS}/{id}")),
            CopyOutcome::Skipped => report.skipped.push(format!("{ATTACHMENTS}/{id}")),
            CopyOutcome::Refused(why) => report.refused.push(format!("{ATTACHMENTS}/{id}: {why}")),
        }
    }
    Ok(())
}

enum CopyOutcome {
    Copied,
    Skipped,
    Refused(String),
}

enum WriteOutcome {
    Copied,
    Skipped,
}

fn write_new_file(dest: &Path, bytes: &[u8]) -> Result<WriteOutcome, String> {
    if dest.exists() {
        return Ok(WriteOutcome::Skipped);
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| os_error::english(&e))?;
    }
    let tmp = dest.with_extension("import-tmp");
    {
        let mut file = std::fs::File::create(&tmp).map_err(|e| os_error::english(&e))?;
        file.write_all(bytes).map_err(|e| os_error::english(&e))?;
        file.sync_all().map_err(|e| os_error::english(&e))?;
    }
    std::fs::rename(&tmp, dest).map_err(|e| os_error::english(&e))?;
    Ok(WriteOutcome::Copied)
}

fn copy_regular_file(
    src: &Path,
    dest: &Path,
    source_jail: &Path,
    dest_jail: &Path,
) -> Result<CopyOutcome, String> {
    if dest.exists() {
        return Ok(CopyOutcome::Skipped);
    }
    let src_meta = match std::fs::symlink_metadata(src) {
        Ok(m) => m,
        Err(e) => return Ok(CopyOutcome::Refused(os_error::english(&e))),
    };
    if src_meta.file_type().is_symlink() {
        let target = match std::fs::canonicalize(src) {
            Ok(p) => p,
            Err(_) => return Ok(CopyOutcome::Refused("symlink target is missing".into())),
        };
        if !stays_inside(&target, source_jail) {
            return Ok(CopyOutcome::Refused("symlink escapes the source profile".into()));
        }
        if !target.is_file() {
            return Ok(CopyOutcome::Refused("symlink does not point at a file".into()));
        }
        return copy_bytes(&target, dest, dest_jail);
    }
    if !src_meta.is_file() {
        return Ok(CopyOutcome::Refused("not a regular file".into()));
    }
    let canonical = match std::fs::canonicalize(src) {
        Ok(p) => p,
        Err(e) => return Ok(CopyOutcome::Refused(os_error::english(&e))),
    };
    if !stays_inside(&canonical, source_jail) {
        return Ok(CopyOutcome::Refused("path escapes the source profile".into()));
    }
    copy_bytes(&canonical, dest, dest_jail)
}

fn copy_bytes(src: &Path, dest: &Path, dest_jail: &Path) -> Result<CopyOutcome, String> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| os_error::english(&e))?;
        let parent_canon = std::fs::canonicalize(parent).map_err(|e| os_error::english(&e))?;
        if !stays_inside(&parent_canon, dest_jail) {
            return Ok(CopyOutcome::Refused("destination escapes the fork profile".into()));
        }
    }
    let tmp = dest.with_extension("import-tmp");
    {
        let mut from = std::fs::File::open(src).map_err(|e| os_error::english(&e))?;
        let mut to = std::fs::File::create(&tmp).map_err(|e| os_error::english(&e))?;
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = from.read(&mut buf).map_err(|e| os_error::english(&e))?;
            if n == 0 {
                break;
            }
            to.write_all(&buf[..n]).map_err(|e| os_error::english(&e))?;
        }
        to.sync_all().map_err(|e| os_error::english(&e))?;
    }
    std::fs::rename(&tmp, dest).map_err(|e| os_error::english(&e))?;
    Ok(CopyOutcome::Copied)
}

fn stays_inside(path: &Path, jail: &Path) -> bool {
    let jail = std::fs::canonicalize(jail).unwrap_or_else(|_| jail.to_path_buf());
    path.starts_with(&jail)
}

fn paths_overlap(a: &Path, b: &Path) -> bool {
    let a = std::fs::canonicalize(a).unwrap_or_else(|_| a.to_path_buf());
    let b = std::fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf());
    a == b || a.starts_with(&b) || b.starts_with(&a)
}

// A marker or even a damaged/rotated backup belongs to the fork. Never
// substitute the upstream profile for a fork that needs recovery.
fn fresh_profile(dest: &Path) -> bool {
    !dest.is_symlink()
        && !dest.parent().is_some_and(Path::is_symlink)
        && !dest.join("onboarding_done").exists()
        && !dest.join(RAG_BACKUP).exists()
        && !backup_candidates(dest).iter().any(|p| p.exists())
}

/// Carry pointers to existing storage only. Never copy a config wholesale
/// (it may contain credentials), create missing roots or follow config links.
fn import_roots(source: &Path, dest: &Path) -> Result<Vec<String>, String> {
    use crate::commands::storage::{MODELS_ROOT_KEY, STORAGE_ROOT_KEY};
    let parent = dest.parent().ok_or("Missing config directory")?;
    let upstream = source.parent().ok_or("Missing upstream config directory")?;
    if source.is_symlink() || upstream.is_symlink() || parent.is_symlink()
        || dest.is_symlink() || paths_overlap(upstream, parent)
    {
        return Err("Refusing linked or overlapping configuration paths".into());
    }
    if !source.is_file() {
        return Ok(vec![]);
    }
    let read = |file: &Path| -> Result<Map<String, Value>, String> {
        let bytes = std::fs::read(file).map_err(|e| os_error::english(&e))?;
        serde_json::from_slice(&bytes).map_err(|_| "Cannot merge invalid config.json".into())
    };
    let old = read(source)?;
    let existing = dest.exists();
    let mut config = if existing { read(dest)? } else { Map::new() };
    let mut copied = Vec::new();
    for key in [MODELS_ROOT_KEY, STORAGE_ROOT_KEY] {
        if config.get(key).is_some_and(|v| !v.is_null() && !v.as_str().is_some_and(|s| s.trim().is_empty())) {
            continue;
        }
        let Some(root) = old.get(key).and_then(Value::as_str).map(str::trim) else { continue };
        let path = Path::new(root);
        if path.is_absolute() && path.is_dir() {
            config.insert(key.into(), json!(root));
            copied.push(format!("config.json/{key}"));
        }
    }
    if !copied.is_empty() {
        std::fs::create_dir_all(parent).map_err(|e| os_error::english(&e))?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(|e| os_error::english(&e))?;
        serde_json::to_writer_pretty(&mut tmp, &config).map_err(|e| e.to_string())?;
        tmp.as_file().sync_all().map_err(|e| os_error::english(&e))?;
        if existing { tmp.persist(dest) } else { tmp.persist_noclobber(dest) }
            .map_err(|e| os_error::english(&e.error))?;
    }
    Ok(copied)
}

#[cfg(all(not(test), desktop, target_os = "macos"))]
fn upstream_config() -> Result<PathBuf, String> {
    Ok(dirs::config_dir().ok_or("No macOS configuration directory")?
        .join(crate::app_identity::UPSTREAM_APP_CONFIG_DIR).join("config.json"))
}

/// Live upstream stores directory. Compiled only into the packaged macOS
/// app — tests never resolve the host profile.
#[cfg(all(not(test), desktop, target_os = "macos"))]
fn live_upstream_persistent() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(UPSTREAM_APP_DIR)
        .join("stores")
}

#[cfg(all(not(test), desktop, target_os = "macos"))]
fn live_fork_persistent() -> Result<PathBuf, String> {
    crate::commands::system::persistent_dir()
}

#[tauri::command(async)]
pub fn probe_first_launch_import() -> Result<Value, String> {
    #[cfg(all(not(test), desktop, target_os = "macos"))]
    {
        let source = live_upstream_persistent();
        let dest = live_fork_persistent()?;
        if paths_overlap(&source, &dest) {
            return Ok(json!({
                "available": false,
                "reason": "fork and upstream resolve to the same folder",
                "includes": INCLUDE_DISCLOSURE,
                "excludes": EXCLUDE_DISCLOSURE,
                "keychainService": KEYCHAIN_SERVICE,
            }));
        }
        if !fresh_profile(&dest) {
            return Ok(json!({ "available": false, "reason": "existing fork profile" }));
        }
        let probe = probe_persistent(&source);
        return Ok(json!({
            "available": probe.available || (source.parent().is_some_and(Path::is_dir) && upstream_config()?.is_file()),
            "storeBackup": probe.store_backup,
            "ragChunks": probe.rag_chunks,
            "attachments": probe.attachments,
            "includes": probe.includes,
            "excludes": probe.excludes,
            "keychainService": KEYCHAIN_SERVICE,
            "upstreamKeychainService": UPSTREAM_KEYCHAIN_SERVICE,
        }));
    }
    #[cfg(not(all(not(test), desktop, target_os = "macos")))]
    {
        Ok(json!({
            "available": false,
            "reason": "macOS first-launch import is not available in this build",
            "includes": INCLUDE_DISCLOSURE,
            "excludes": EXCLUDE_DISCLOSURE,
            "keychainService": KEYCHAIN_SERVICE,
        }))
    }
}

#[tauri::command(async)]
pub fn import_first_launch_profile() -> Result<Value, String> {
    #[cfg(all(not(test), desktop, target_os = "macos"))]
    {
        let source = live_upstream_persistent();
        let dest = live_fork_persistent()?;
        let mut report = ImportReport::default();
        if fresh_profile(&dest) {
            match import_roots(&upstream_config()?, &crate::os_paths::app_config_json()) {
                Ok(keys) => report.copied.extend(keys),
                Err(why) => report.refused.push(format!("config.json: {why}")),
            }
            let stores = import_between(&source, &dest)?;
            report.copied.extend(stores.copied);
            report.skipped.extend(stores.skipped);
            report.refused.extend(stores.refused);
            report.excluded_keys = stores.excluded_keys;
        }
        return Ok(json!({
            "copied": report.copied,
            "skipped": report.skipped,
            "refused": report.refused,
            "excludedKeys": report.excluded_keys,
        }));
    }
    #[cfg(not(all(not(test), desktop, target_os = "macos")))]
    {
        Err("macOS first-launch import is not available in this build".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::chat_attachments::PREFIX;
    use sha2::{Digest, Sha256};
    use std::collections::BTreeMap;

    const ONBOARDING_MARKER: &str = "onboarding_done";

    fn scratch() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("lu-first-launch-import-")
            .tempdir()
            .expect("scratch")
    }

    fn hex_id(label: &str) -> String {
        format!("{:x}", Sha256::digest(label.as_bytes()))
    }

    fn sample_backup(include_secret_keys: bool, attachment: Option<&str>) -> String {
        let chat = if let Some(id) = attachment {
            format!(
                r#"{{"state":{{"conversations":[{{"id":"c1","messages":[{{"content":"{PREFIX}{id}"}}]}}]}},"version":1}}"#
            )
        } else {
            r#"{"state":{"conversations":[{"id":"c1","title":"hello"}]},"version":1}"#.into()
        };
        let settings = r#"{"state":{"settings":{"theme":"dark","onboardingDone":true,"braveApiKey":"BSA-secret","tavilyApiKey":"tvly-secret","temperature":0.7}},"version":12}"#;
        let mut map = serde_json::Map::new();
        map.insert("chat-conversations".into(), Value::String(chat));
        map.insert("chat-settings".into(), Value::String(settings.into()));
        map.insert("locally-uncensored-ui".into(), Value::String(r#"{"state":{"sidebar":true},"version":0}"#.into()));
        if include_secret_keys {
            map.insert(
                "lu-providers".into(),
                Value::String(r#"{"state":{"providers":{"openai":{"apiKey":"sk-secret"}}},"version":3}"#.into()),
            );
            map.insert(
                "locally-uncensored-permissions".into(),
                Value::String(r#"{"state":{"shell":"allow"},"version":0}"#.into()),
            );
            map.insert(
                "locally-uncensored-mcp-servers".into(),
                Value::String(r#"{"state":{"servers":[{"env":{"TOKEN":"ghp_secret"}}]},"version":0}"#.into()),
            );
            map.insert(
                "lu-local-api".into(),
                Value::String(r#"{"state":{"token":"lu-token"},"version":0}"#.into()),
            );
            map.insert(
                "locally-uncensored-computer".into(),
                Value::String(r#"{"state":{"enabled":true},"version":0}"#.into()),
            );
            map.insert(
                "locally-uncensored-command-rules".into(),
                Value::String(r#"{"state":{"rules":[]},"version":0}"#.into()),
            );
        }
        Value::Object(map).to_string()
    }

    fn fingerprint(root: &Path) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        if !root.exists() {
            return out;
        }
        for entry in walkdir::WalkDir::new(root).follow_links(false).into_iter().filter_map(Result::ok) {
            let rel = entry
                .path()
                .strip_prefix(root)
                .unwrap_or(entry.path())
                .to_string_lossy()
                .replace('\\', "/");
            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            if meta.file_type().is_symlink() {
                let target = std::fs::read_link(entry.path()).map(|p| p.display().to_string()).unwrap_or_default();
                out.insert(rel, format!("symlink:{target}"));
            } else if meta.is_dir() {
                out.insert(rel, "dir".into());
            } else if meta.is_file() {
                let bytes = std::fs::read(entry.path()).unwrap_or_default();
                out.insert(rel, format!("file:{}:{:x}", bytes.len(), Sha256::digest(&bytes)));
            }
        }
        out
    }

    fn write(path: &Path, body: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, body).unwrap();
    }

    #[test]
    fn only_existing_roots_travel_and_existing_fork_choices_win() {
        let tmp = scratch();
        let base = tmp.path();
        let source = base.join("old/config.json");
        let dest = base.join("new/config.json");
        let models = base.join("Models");
        let storage = base.join("Storage");
        std::fs::create_dir_all(&models).unwrap();
        std::fs::create_dir_all(&storage).unwrap();
        write(&source, &json!({"models_root":models,"storage_root":storage,"secret":"omit"}).to_string());
        let before = fingerprint(&base.join("old"));
        assert_eq!(import_roots(&source, &dest).unwrap().len(), 2);
        let got = || serde_json::from_slice::<Value>(&std::fs::read(&dest).unwrap()).unwrap();
        assert_eq!(got(), json!({"models_root":models,"storage_root":storage}));
        assert!(import_roots(&source, &dest).unwrap().is_empty());
        write(&dest, r#"{"models_root":"/workspace/custom","other":42}"#);
        assert_eq!(import_roots(&source, &dest).unwrap(), ["config.json/storage_root"]);
        assert_eq!(got(), json!({"models_root":"/workspace/custom","storage_root":storage,"other":42}));
        assert_eq!(fingerprint(&base.join("old")), before);
    }

    #[test]
    fn missing_relative_or_file_roots_and_unreadable_fork_config_are_safe() {
        let tmp = scratch();
        let source = tmp.path().join("old/config.json");
        let dest = tmp.path().join("fork/config.json");
        for bad in [tmp.path().join("gone"), source.clone(), ".".into()] {
            write(&source, &json!({"models_root":bad,"storage_root":bad}).to_string());
            assert!(import_roots(&source, &dest).unwrap().is_empty());
            assert!(!dest.exists());
        }
        write(&dest, "{");
        assert!(import_roots(&source, &dest).is_err());
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "{");
        assert!(fresh_profile(tmp.path()));
        write(&tmp.path().join("store_backup.1.json"), "damaged");
        assert!(!fresh_profile(tmp.path()));
    }

    #[cfg(unix)]
    #[test]
    fn a_fork_config_link_cannot_write_upstream() {
        let tmp = scratch();
        let source = tmp.path().join("old/config.json");
        let dest = tmp.path().join("fork/config.json");
        write(&source, "{}");
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&source, &dest).unwrap();
        assert!(import_roots(&source, &dest).is_err());
        assert_eq!(std::fs::read_to_string(source).unwrap(), "{}");
    }

    #[test]
    fn probe_and_import_commands_never_read_the_host_in_tests() {
        let probe = probe_first_launch_import().unwrap();
        assert_eq!(probe["available"], false);
        assert!(import_first_launch_profile().is_err());
    }

    #[test]
    fn writer_leaves_the_old_profile_unchanged_and_is_idempotent() {
        let tmp = scratch();
        let source = tmp.path().join("upstream/stores");
        let dest = tmp.path().join("fork/stores");
        let id = hex_id("photo");
        write(&source.join(STORE_BACKUP), &sample_backup(true, Some(&id)));
        write(&source.join(ATTACHMENTS).join(&id), "attachment-bytes");
        write(&source.join(RAG_BACKUP), r#"{"doc":[]}"#);
        write(&source.join(ONBOARDING_MARKER), "1");
        write(&source.join("models/weights.bin"), "do-not-copy");
        write(&source.join("WebKit/blob"), "do-not-copy");
        let before = fingerprint(&source);

        let first = import_between(&source, &dest).unwrap();
        assert!(first.copied.iter().any(|p| p == STORE_BACKUP));
        assert!(first.copied.iter().any(|p| p == RAG_BACKUP));
        assert!(first.copied.iter().any(|p| p == &format!("{ATTACHMENTS}/{id}")));
        assert!(first.excluded_keys.contains(&"lu-providers".to_string()));
        assert!(first.excluded_keys.contains(&"locally-uncensored-permissions".to_string()));
        assert_eq!(fingerprint(&source), before, "source profile must not change");

        let dest_backup = std::fs::read_to_string(dest.join(STORE_BACKUP)).unwrap();
        assert!(!dest_backup.contains("sk-secret"));
        assert!(!dest_backup.contains("BSA-secret"));
        assert!(!dest_backup.contains("onboardingDone"));
        assert!(!dest_backup.contains("lu-providers"));
        assert!(!dest_backup.contains("locally-uncensored-permissions"));
        assert!(dest_backup.contains("chat-conversations"));
        assert!(dest_backup.contains("theme"));
        assert!(!dest.join(ONBOARDING_MARKER).exists());
        assert!(!dest.join("models/weights.bin").exists());
        assert!(!dest.join("WebKit/blob").exists());
        assert_eq!(
            std::fs::read_to_string(dest.join(ATTACHMENTS).join(&id)).unwrap(),
            "attachment-bytes"
        );

        let second = import_between(&source, &dest).unwrap();
        assert!(second.copied.is_empty());
        assert!(second.skipped.iter().any(|p| p == STORE_BACKUP));
        assert!(second.skipped.iter().any(|p| p == &format!("{ATTACHMENTS}/{id}")));
        assert_eq!(fingerprint(&source), before);
        assert_eq!(
            std::fs::read_to_string(dest.join(STORE_BACKUP)).unwrap(),
            dest_backup,
            "second run must not replace fork data"
        );
    }

    #[test]
    fn existing_fork_store_is_not_replaced() {
        let tmp = scratch();
        let source = tmp.path().join("upstream/stores");
        let dest = tmp.path().join("fork/stores");
        write(&source.join(STORE_BACKUP), &sample_backup(false, None));
        write(&dest.join(STORE_BACKUP), r#"{"chat-conversations":"already-here"}"#);
        let report = import_between(&source, &dest).unwrap();
        assert!(report.skipped.iter().any(|p| p == STORE_BACKUP));
        assert_eq!(
            std::fs::read_to_string(dest.join(STORE_BACKUP)).unwrap(),
            r#"{"chat-conversations":"already-here"}"#
        );
    }

    #[test]
    fn partial_failure_retries_missing_attachments() {
        let tmp = scratch();
        let source = tmp.path().join("upstream/stores");
        let dest = tmp.path().join("fork/stores");
        let id = hex_id("later");
        write(&source.join(STORE_BACKUP), &sample_backup(false, Some(&id)));
        write(&source.join(ATTACHMENTS).join(&id), "img");
        write(&dest.join(STORE_BACKUP), &sanitize_store_backup(&sample_backup(false, Some(&id))).unwrap().0);
        let report = import_between(&source, &dest).unwrap();
        assert!(report.skipped.iter().any(|p| p == STORE_BACKUP));
        assert!(report.copied.iter().any(|p| p == &format!("{ATTACHMENTS}/{id}")));
        assert_eq!(std::fs::read_to_string(dest.join(ATTACHMENTS).join(&id)).unwrap(), "img");
    }

    #[cfg(unix)]
    #[test]
    fn symlink_escape_is_refused_and_source_stays() {
        use std::os::unix::fs::symlink;
        let tmp = scratch();
        let source = tmp.path().join("upstream/stores");
        let dest = tmp.path().join("fork/stores");
        let outside = tmp.path().join("outside-secret");
        write(&outside, "host-secret");
        let id = hex_id("link");
        write(&source.join(STORE_BACKUP), &sample_backup(false, Some(&id)));
        std::fs::create_dir_all(source.join(ATTACHMENTS)).unwrap();
        symlink(&outside, source.join(ATTACHMENTS).join(&id)).unwrap();
        let before = fingerprint(&source);
        let report = import_between(&source, &dest).unwrap();
        assert!(report.refused.iter().any(|r| r.contains(&id) && r.contains("escapes")));
        assert!(!dest.join(ATTACHMENTS).join(&id).exists());
        assert_eq!(fingerprint(&source), before);
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "host-secret");
    }

    #[test]
    fn unreferenced_attachment_is_not_copied() {
        let tmp = scratch();
        let source = tmp.path().join("upstream/stores");
        let dest = tmp.path().join("fork/stores");
        let kept = hex_id("kept");
        let stray = hex_id("stray");
        write(&source.join(STORE_BACKUP), &sample_backup(false, Some(&kept)));
        write(&source.join(ATTACHMENTS).join(&kept), "keep");
        write(&source.join(ATTACHMENTS).join(&stray), "drop");
        import_between(&source, &dest).unwrap();
        assert!(dest.join(ATTACHMENTS).join(&kept).exists());
        assert!(!dest.join(ATTACHMENTS).join(&stray).exists());
    }

    #[test]
    fn pick_backup_reads_a_generation_when_live_is_missing() {
        let tmp = scratch();
        let source = tmp.path().join("upstream/stores");
        let dest = tmp.path().join("fork/stores");
        write(&source.join("store_backup.1.json"), &sample_backup(false, None));
        let report = import_between(&source, &dest).unwrap();
        assert!(report.copied.iter().any(|p| p == STORE_BACKUP));
        let dest_backup = std::fs::read_to_string(dest.join(STORE_BACKUP)).unwrap();
        assert!(dest_backup.contains("chat-conversations"));
    }

    #[test]
    fn disclosure_lists_match_the_supported_inclusions_and_exclusions() {
        let probe = probe_persistent(Path::new("/tmp/does-not-exist-oh-my-lu-import"));
        assert!(!probe.available);
        assert_eq!(probe.includes, INCLUDE_DISCLOSURE.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert!(probe.excludes.iter().any(|s| s.contains("Keychain")));
        assert!(probe.excludes.iter().any(|s| s.contains("permissions")));
        assert!(EXCLUDED_STORE_KEYS.contains(&"lu-local-api"));
        assert!(EXCLUDED_STORE_KEYS.contains(&"locally-uncensored-mcp-servers"));
    }

    /// Only the macOS product fork has a Keychain service of its own; Linux
    /// and Windows keep the upstream one (see `app_identity`).
    #[cfg(target_os = "macos")]
    #[test]
    fn fork_keychain_is_not_the_upstream_service() {
        assert_ne!(KEYCHAIN_SERVICE, UPSTREAM_KEYCHAIN_SERVICE);
        assert_eq!(UPSTREAM_KEYCHAIN_SERVICE, "com.locallyuncensored.providerkeys");
    }
}
