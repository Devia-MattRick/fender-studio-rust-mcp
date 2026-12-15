//! Cross-platform, multi-locale path discovery for Fender Studio Pro 8 and Studio One 5-7.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{FspError, Result};

/// Discovered DAW installation and user data locations.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FspPaths {
    /// Active Studio Pro / Studio One user profile directory (e.g. `%APPDATA%\Fender\Studio Pro 8`).
    pub profile_dir: Option<PathBuf>,
    /// Application install directory (e.g. `C:\Program Files\Fender\Studio Pro 8`).
    pub app_dir: Option<PathBuf>,
    /// Candidate song library roots (newest/Fender prioritized).
    pub song_roots: Vec<PathBuf>,
    /// Candidate preset roots.
    pub preset_roots: Vec<PathBuf>,
    /// Local data home for mailbox, CCR, snapshots, and forensic hash chain.
    pub data_dir: PathBuf,
    /// Mailbox directory for SpiderMonkey JSON IPC.
    pub mailbox_dir: PathBuf,
    /// CCR Dual store directory.
    pub ccr_dir: PathBuf,
    /// Forensic hash chain file path.
    pub audit_log_path: PathBuf,
}

/// Plugin metadata resolved from `Plugins-*.settings` or `DataStore.db`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PluginEntry {
    pub name: String,
    pub vendor: String,
    pub category: String,
    pub class_id: String,
    pub source: String,
}

impl FspPaths {
    /// Discover paths automatically respecting environment overrides (`FSP_HOME`, `STUDIO_ONE_MCP_HOME`, `FSP_PROFILE`).
    pub fn discover(profile_override: Option<&Path>) -> Self {
        let data_dir = resolve_data_dir();
        let mailbox_dir = data_dir.join("mailbox");
        let ccr_dir = data_dir.join("ccr");
        let audit_log_path = data_dir.join("forensic_chain.jsonl");

        let profile_dir = profile_override
            .map(Path::to_path_buf)
            .or_else(|| env::var_os("FSP_PROFILE").map(PathBuf::from))
            .or_else(discover_profile_dir);

        let app_dir = discover_app_dir();
        let song_roots = discover_doc_roots("Songs", "STUDIO_ONE_SONGS");
        let preset_roots = discover_doc_roots("Presets", "STUDIO_ONE_PRESETS");

        Self {
            profile_dir,
            app_dir,
            song_roots,
            preset_roots,
            data_dir,
            mailbox_dir,
            ccr_dir,
            audit_log_path,
        }
    }

    /// Returns the `User Devices/studio-one-mcp` target directory inside the active profile.
    pub fn user_device_dir(&self) -> Result<PathBuf> {
        let profile = self.profile_dir.as_ref().ok_or_else(|| {
            FspError::not_found("fender studio pro profile directory not found")
                .with_hint("pass --profile <dir> or set FSP_PROFILE")
        })?;
        Ok(profile.join("User Devices").join("studio-one-mcp"))
    }

    /// Returns the `Extensions/studio-one-mcp.edittasks` target directory inside the active profile.
    pub fn edit_tasks_dir(&self) -> Result<PathBuf> {
        let profile = self.profile_dir.as_ref().ok_or_else(|| {
            FspError::not_found("fender studio pro profile directory not found")
                .with_hint("pass --profile <dir> or set FSP_PROFILE")
        })?;
        Ok(profile.join("Extensions").join("studio-one-mcp.edittasks"))
    }

    /// Finds all localized `Plugins-*.settings` files (e.g. `Plugins-es.settings`, `Plugins-en.settings`).
    pub fn plugin_settings_files(&self) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let Some(profile) = &self.profile_dir else {
            return found;
        };

        for sub in ["x64", "Arm64", ""] {
            let dir = if sub.is_empty() {
                profile.clone()
            } else {
                profile.join(sub)
            };
            if let Ok(entries) = fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if let Some(name) = path.file_name().and_then(|n| n.to_str())
                        && name.starts_with("Plugins-")
                        && name.ends_with(".settings")
                        && path.is_file()
                    {
                        found.push(path);
                    }
                }
            }
        }
        found.sort();
        found
    }

    /// Returns the `DataStore.db` path inside the active profile if present.
    pub fn datastore_db(&self) -> Option<PathBuf> {
        let db = self.profile_dir.as_ref()?.join("DataStore.db");
        db.is_file().then_some(db)
    }

    /// Reads plugin entries from localized `Plugins-*.settings` and `DataStore.db`.
    pub fn scan_installed_plugins(&self) -> Vec<PluginEntry> {
        let mut plugins = Vec::new();
        for settings_path in self.plugin_settings_files() {
            if let Ok(text) = fs::read_to_string(&settings_path) {
                let src = settings_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("Plugins.settings")
                    .to_string();
                plugins.extend(parse_plugins_settings_xml(&text, &src));
            }
        }

        if let Some(db_path) = self.datastore_db()
            && let Ok(db_plugins) = read_datastore_plugins(&db_path)
        {
            for p in db_plugins {
                if !plugins
                    .iter()
                    .any(|existing| existing.class_id == p.class_id)
                {
                    plugins.push(p);
                }
            }
        }
        plugins
    }
}

/// Convert a local filesystem path to a `file:///` URI with forward slashes (SpiderMonkey compatible).
pub fn path_to_file_url(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    if raw.starts_with('/') {
        format!("file://{raw}")
    } else {
        format!("file:///{raw}")
    }
}

/// Convert a `file:///` URI (POSIX or Windows) into a `PathBuf` without panicking on Windows.
pub fn file_url_to_path(url: &str) -> Result<PathBuf> {
    let stripped = url
        .strip_prefix("file:///")
        .or_else(|| url.strip_prefix("file://"))
        .ok_or_else(|| FspError::validation(format!("invalid file url: {url}")))?;

    let decoded = percent_decode(stripped);
    // On Windows, `/C:/Users/...` should lose its leading slash.
    let normalized = if cfg!(windows)
        && decoded.starts_with('/')
        && decoded.len() >= 3
        && decoded.as_bytes()[2] == b':'
    {
        &decoded[1..]
    } else {
        decoded.as_str()
    };

    Ok(PathBuf::from(normalized))
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn resolve_data_dir() -> PathBuf {
    if let Some(p) = env::var_os("FSP_HOME").or_else(|| env::var_os("STUDIO_ONE_MCP_HOME")) {
        return PathBuf::from(p);
    }
    if cfg!(windows)
        && let Some(local) = env::var_os("LOCALAPPDATA")
    {
        return PathBuf::from(local).join("fsp-mcp");
    }
    if let Some(home) = env::var_os("HOME").or_else(|| env::var_os("USERPROFILE")) {
        return PathBuf::from(home).join(".fsp-mcp");
    }
    env::temp_dir().join("fsp-mcp")
}

fn discover_profile_dir() -> Option<PathBuf> {
    let mut base_roots = Vec::new();
    if cfg!(windows) {
        if let Some(appdata) = env::var_os("APPDATA") {
            let base = PathBuf::from(appdata);
            base_roots.push(base.join("Fender"));
            base_roots.push(base.join("PreSonus"));
        }
    } else if cfg!(target_os = "macos") {
        if let Some(home) = env::var_os("HOME") {
            let base = PathBuf::from(home).join("Library/Application Support");
            base_roots.push(base.join("Fender"));
            base_roots.push(base.join("PreSonus"));
        }
    } else if let Some(home) = env::var_os("HOME") {
        let base = PathBuf::from(home).join(".config");
        base_roots.push(base.join("Fender"));
        base_roots.push(base.join("PreSonus"));
    }

    pick_highest_studio_dir(&base_roots)
}

fn discover_app_dir() -> Option<PathBuf> {
    let mut base_roots = Vec::new();
    if cfg!(windows) {
        base_roots.push(PathBuf::from(r"C:\Program Files\Fender"));
        base_roots.push(PathBuf::from(r"C:\Program Files\PreSonus"));
    } else if cfg!(target_os = "macos") {
        base_roots.push(PathBuf::from("/Applications"));
    } else {
        base_roots.push(PathBuf::from("/opt/Fender"));
        base_roots.push(PathBuf::from("/opt/PreSonus"));
    }
    pick_highest_studio_dir(&base_roots)
}

fn pick_highest_studio_dir(roots: &[PathBuf]) -> Option<PathBuf> {
    let mut candidates: Vec<(u32, bool, PathBuf)> = Vec::new();
    for root in roots {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if !ft.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if let Some((ver, is_pro)) = parse_studio_version(name_str) {
                candidates.push((ver, is_pro, entry.path()));
            }
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    candidates.into_iter().next().map(|(_, _, p)| p)
}

fn parse_studio_version(name: &str) -> Option<(u32, bool)> {
    if Path::new(name)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("dmp") || ext.eq_ignore_ascii_case("log"))
    {
        return None;
    }
    let (rest, is_pro) = if let Some(r) = name.strip_prefix("Studio Pro ") {
        (r.trim(), true)
    } else if name == "Studio Pro" {
        ("", true)
    } else if let Some(r) = name.strip_prefix("Studio One ") {
        (r.trim(), false)
    } else if name == "Studio One" {
        ("", false)
    } else {
        return None;
    };
    let major = rest
        .split(|c: char| !c.is_ascii_digit())
        .find(|s| !s.is_empty())
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    Some((major, is_pro))
}

fn discover_doc_roots(subfolder: &str, env_var: &str) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(val) = env::var(env_var) {
        for p in env::split_paths(&val) {
            if p.is_dir() {
                roots.push(p);
            }
        }
    }
    if let Some(home) = env::var_os("USERPROFILE").or_else(|| env::var_os("HOME")) {
        let docs = PathBuf::from(home).join("Documents");
        for vendor in ["Studio Pro", "Studio One"] {
            let candidate = docs.join(vendor).join(subfolder);
            if candidate.is_dir() && !roots.contains(&candidate) {
                roots.push(candidate);
            }
        }
    }
    roots
}

/// Lightweight parser for `Plugins-*.settings` XML `<ClassInformation>` entries.
pub fn parse_plugins_settings_xml(xml: &str, source: &str) -> Vec<PluginEntry> {
    let mut out = Vec::new();
    for line in xml.lines() {
        if !line.contains("classID=") || !line.contains("name=") {
            continue;
        }
        let Some(class_id) = extract_xml_attr(line, "classID") else {
            continue;
        };
        let Some(name) = extract_xml_attr(line, "name") else {
            continue;
        };
        let vendor = extract_xml_attr(line, "vendor").unwrap_or_default();
        let category = extract_xml_attr(line, "subCategory")
            .or_else(|| extract_xml_attr(line, "category"))
            .unwrap_or_default();
        out.push(PluginEntry {
            name,
            vendor,
            category,
            class_id,
            source: source.to_string(),
        });
    }
    out
}

fn extract_xml_attr(line: &str, attr: &str) -> Option<String> {
    let needle = format!("{attr}=\"");
    let start = line.find(&needle)? + needle.len();
    let rest = &line[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn read_datastore_plugins(db_path: &Path) -> Result<Vec<PluginEntry>> {
    let conn = rusqlite::Connection::open_with_flags(
        db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| FspError::internal(format!("failed to open DataStore.db: {e}")))?;

    let mut stmt = conn
        .prepare(
            "SELECT DISTINCT name, vendor, category, classID FROM PresetDescriptor WHERE classID IS NOT NULL AND name IS NOT NULL LIMIT 2000",
        )
        .map_err(|e| FspError::internal(format!("datastore query failed: {e}")))?;

    let rows = stmt
        .query_map([], |row| {
            Ok(PluginEntry {
                name: row.get::<_, String>(0).unwrap_or_default(),
                vendor: row.get::<_, String>(1).unwrap_or_default(),
                category: row.get::<_, String>(2).unwrap_or_default(),
                class_id: row.get::<_, String>(3).unwrap_or_default(),
                source: "DataStore.db".to_string(),
            })
        })
        .map_err(|e| FspError::internal(format!("datastore read failed: {e}")))?;

    let mut out = Vec::new();
    for item in rows.flatten() {
        if !item.class_id.is_empty() {
            out.push(item);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_studio_pro_higher_than_studio_one() {
        assert_eq!(parse_studio_version("Studio Pro 8"), Some((8, true)));
        assert_eq!(parse_studio_version("Studio One 7"), Some((7, false)));
        assert_eq!(parse_studio_version("Studio Pro_8_1_0.dmp"), None);
    }

    #[test]
    fn converts_file_urls_safely() {
        let p = Path::new(r"C:\Users\MattRick\Songs\Demo Song.song");
        let url = path_to_file_url(p);
        assert_eq!(url, "file:///C:/Users/MattRick/Songs/Demo Song.song");

        let back = file_url_to_path("file:///C:/Users/MattRick/Demo%20Song.song").unwrap();
        assert!(back.to_string_lossy().contains("Demo Song.song"));
    }

    #[test]
    fn parses_localized_plugin_settings_line() {
        let xml = r#"<ClassInformation classID="{1234-ABCD}" name="Pro EQ3" vendor="PreSonus" subCategory="EQ"/>"#;
        let entries = parse_plugins_settings_xml(xml, "Plugins-es.settings");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "Pro EQ3");
        assert_eq!(entries[0].class_id, "{1234-ABCD}");
        assert_eq!(entries[0].source, "Plugins-es.settings");
    }
}
