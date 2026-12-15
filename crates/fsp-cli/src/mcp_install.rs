//! Idempotent MCP client configuration installer with one-time `.bak` backup.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use fsp_core::error::{FspError, Result};
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::cli::McpClient;

const SERVER_NAME: &str = "fender-studio-pro";

/// Outcome returned by [`install_mcp_client`] / [`install_mcp_client_at`].
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct McpInstallResult {
    pub(crate) client: McpClient,
    pub(crate) config_path: PathBuf,
    pub(crate) backup_path: Option<PathBuf>,
    pub(crate) server_key: String,
    pub(crate) already_configured: bool,
    pub(crate) dry_run: bool,
}

/// Resolve the default JSON configuration file path for an [`McpClient`].
pub(crate) fn default_config_path(client: McpClient) -> Result<PathBuf> {
    let home = env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from)
        .ok_or_else(|| {
            FspError::not_found("could not determine user home directory")
                .with_hint("pass --config-path <path> explicitly")
        })?;

    let path = match client {
        McpClient::Antigravity => {
            let modern = home.join(".gemini").join("config").join("mcp_config.json");
            if modern.exists() {
                modern
            } else {
                home.join(".gemini")
                    .join("antigravity")
                    .join("mcp_config.json")
            }
        }
        McpClient::ClaudeCode => home.join(".claude.json"),
        McpClient::Cursor => home.join(".cursor").join("mcp.json"),
        McpClient::ClaudeDesktop => {
            if cfg!(windows) {
                let appdata = env::var_os("APPDATA")
                    .map_or_else(|| home.join("AppData").join("Roaming"), PathBuf::from);
                appdata.join("Claude").join("claude_desktop_config.json")
            } else if cfg!(target_os = "macos") {
                home.join("Library")
                    .join("Application Support")
                    .join("Claude")
                    .join("claude_desktop_config.json")
            } else {
                home.join(".config")
                    .join("Claude")
                    .join("claude_desktop_config.json")
            }
        }
        McpClient::Vscode => {
            if cfg!(windows) {
                let appdata = env::var_os("APPDATA")
                    .map_or_else(|| home.join("AppData").join("Roaming"), PathBuf::from);
                appdata.join("Code").join("User").join("mcp.json")
            } else if cfg!(target_os = "macos") {
                home.join("Library")
                    .join("Application Support")
                    .join("Code")
                    .join("User")
                    .join("mcp.json")
            } else {
                home.join(".config")
                    .join("Code")
                    .join("User")
                    .join("mcp.json")
            }
        }
    };

    Ok(path)
}

/// Install `fsp mcp serve` into the target MCP client using its default or overridden config path.
pub(crate) fn install_mcp_client(
    client: McpClient,
    config_override: Option<&Path>,
    dry_run: bool,
) -> Result<McpInstallResult> {
    let config_path = match config_override {
        Some(p) => p.to_path_buf(),
        None => default_config_path(client)?,
    };
    let binary_path = env::current_exe().unwrap_or_else(|_| PathBuf::from("fsp"));
    install_mcp_client_at(client, &config_path, &binary_path, dry_run)
}

/// Idempotently merge the `fender-studio-pro` MCP server entry into `config_path`,
/// creating a one-time `.bak` backup if `config_path` already exists.
pub(crate) fn install_mcp_client_at(
    client: McpClient,
    config_path: &Path,
    binary_path: &Path,
    dry_run: bool,
) -> Result<McpInstallResult> {
    let root_section = match client {
        McpClient::Vscode => "servers",
        McpClient::Antigravity
        | McpClient::ClaudeCode
        | McpClient::ClaudeDesktop
        | McpClient::Cursor => "mcpServers",
    };

    let mut root_obj: Map<String, Value> = if config_path.is_file() {
        let raw = fs::read_to_string(config_path)?;
        if raw.trim().is_empty() {
            Map::new()
        } else {
            let parsed: Value = serde_json::from_str(&raw).map_err(|err| {
                FspError::validation(format!(
                    "existing config '{}' is not valid JSON: {err}",
                    config_path.display()
                ))
            })?;
            match parsed {
                Value::Object(map) => map,
                _ => {
                    return Err(FspError::validation(format!(
                        "existing config '{}' must have a JSON object at the root",
                        config_path.display()
                    )));
                }
            }
        }
    } else {
        Map::new()
    };

    let desired_entry = build_server_entry(client, binary_path);

    let servers_val = root_obj
        .entry(root_section.to_owned())
        .or_insert_with(|| Value::Object(Map::new()));

    let servers_map = servers_val.as_object_mut().ok_or_else(|| {
        FspError::validation(format!(
            "config '{}' field '{root_section}' must be a JSON object",
            config_path.display()
        ))
    })?;

    let already_configured = servers_map.get(SERVER_NAME) == Some(&desired_entry);
    let backup_candidate = backup_path_for(config_path);
    let mut backup_created = None;

    if !already_configured {
        servers_map.insert(SERVER_NAME.to_owned(), desired_entry);

        if !dry_run {
            if let Some(parent) = config_path.parent() {
                fs::create_dir_all(parent)?;
            }
            if config_path.is_file() && !backup_candidate.exists() {
                fs::copy(config_path, &backup_candidate)?;
                backup_created = Some(backup_candidate);
            }
            let mut pretty = serde_json::to_string_pretty(&Value::Object(root_obj))?;
            pretty.push('\n');
            fs::write(config_path, pretty.as_bytes())?;
        } else if config_path.is_file() && !backup_candidate.exists() {
            backup_created = Some(backup_candidate);
        }
    }

    Ok(McpInstallResult {
        client,
        config_path: config_path.to_path_buf(),
        backup_path: backup_created,
        server_key: format!("{root_section}.{SERVER_NAME}"),
        already_configured,
        dry_run,
    })
}

fn build_server_entry(client: McpClient, binary_path: &Path) -> Value {
    let cmd = binary_path.display().to_string();
    match client {
        McpClient::Vscode => json!({
            "type": "stdio",
            "command": cmd,
            "args": ["mcp", "serve", "--transport", "stdio"]
        }),
        McpClient::Antigravity
        | McpClient::ClaudeCode
        | McpClient::ClaudeDesktop
        | McpClient::Cursor => json!({
            "command": cmd,
            "args": ["mcp", "serve", "--transport", "stdio"]
        }),
    }
}

fn backup_path_for(config_path: &Path) -> PathBuf {
    let mut os = config_path.as_os_str().to_os_string();
    os.push(".bak");
    PathBuf::from(os)
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn idempotent_merge_preserves_other_servers_and_creates_one_time_backup() {
        let dir = tempdir().expect("tempdir");
        let cfg = dir.path().join("claude_desktop_config.json");
        let bin = Path::new("/usr/local/bin/fsp");

        let original = serde_json::to_string_pretty(&json!({
            "mcpServers": {
                "existing-server": { "command": "npx", "args": ["foo"] }
            },
            "theme": "dark"
        }))
        .expect("serialize original");
        fs::write(&cfg, &original).expect("write original");

        // First install merges entry and creates .bak.
        let first = install_mcp_client_at(McpClient::ClaudeDesktop, &cfg, bin, false)
            .expect("first install");
        assert!(!first.already_configured);
        let bak = first.backup_path.expect("backup created");
        assert!(bak.is_file());
        assert_eq!(fs::read_to_string(&bak).expect("read bak"), original);

        let merged: Value =
            serde_json::from_str(&fs::read_to_string(&cfg).expect("read merged")).expect("json");
        assert_eq!(merged["theme"], json!("dark"));
        assert_eq!(
            merged["mcpServers"]["existing-server"]["command"],
            json!("npx")
        );
        assert_eq!(
            merged["mcpServers"]["fender-studio-pro"]["command"],
            json!("/usr/local/bin/fsp")
        );

        // Second install is idempotent and does not touch .bak.
        let second = install_mcp_client_at(McpClient::ClaudeDesktop, &cfg, bin, false)
            .expect("second install");
        assert!(second.already_configured);
        assert!(second.backup_path.is_none());
    }

    #[test]
    fn vscode_uses_servers_key_and_dry_run_does_not_write() {
        let dir = tempdir().expect("tempdir");
        let cfg = dir.path().join("mcp.json");
        let bin = Path::new("fsp");

        let dry = install_mcp_client_at(McpClient::Vscode, &cfg, bin, true).expect("dry run");
        assert!(dry.dry_run);
        assert!(!cfg.exists());
        assert_eq!(dry.server_key, "servers.fender-studio-pro");

        let real = install_mcp_client_at(McpClient::Vscode, &cfg, bin, false).expect("real");
        assert!(!real.already_configured);
        assert!(real.backup_path.is_none());
        let parsed: Value =
            serde_json::from_str(&fs::read_to_string(&cfg).expect("read")).expect("json");
        assert_eq!(
            parsed["servers"]["fender-studio-pro"]["type"],
            json!("stdio")
        );
    }

    #[test]
    fn rejects_invalid_json_in_existing_config() {
        let dir = tempdir().expect("tempdir");
        let cfg = dir.path().join("mcp_config.json");
        fs::write(&cfg, "{ not valid json").expect("write corrupt");

        let err = install_mcp_client_at(McpClient::Antigravity, &cfg, Path::new("fsp"), false)
            .expect_err("must reject invalid json");
        assert_eq!(err.kind(), fsp_core::error::ErrorKind::Validation);
    }
}
