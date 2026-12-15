//! Unit and integration tests for `fsp-mcp`: 20-tool catalog invariants, insta snapshot,
//! offline tools, MRTR anti-tampering & replay rejection, audit chain, and HTTP security guards.

use std::collections::BTreeSet;
use std::path::Path;

use fsp_core::paths::FspPaths;
use fsp_song::archive::{SongArchive, WriteMode};
use rmcp::handler::server::wrapper::Parameters;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::response::ResponseFormat;
use crate::server::{FspMcpServer, McpServerConfig};
use crate::tools::read::{
    AnalyzeAudioParams, AudioAnalyzeOp, InspectSessionParams, InspectSongFileParams,
    SessionInspectOp, SongFileInspectOp,
};
use crate::tools::write_edit::{EditSongFileParams, SongFileEditOp};
use crate::transport::build_http_router;

fn make_test_server() -> (TempDir, FspMcpServer) {
    let dir = tempfile::tempdir().expect("create tempdir");
    let root = dir.path().to_path_buf();
    let songs_dir = root.join("Songs");
    std::fs::create_dir_all(&songs_dir).expect("create Songs dir");

    let paths = FspPaths {
        profile_dir: None,
        app_dir: None,
        song_roots: vec![songs_dir],
        preset_roots: Vec::new(),
        data_dir: root.clone(),
        mailbox_dir: root.join("mailbox"),
        ccr_dir: root.join("ccr"),
        audit_log_path: root.join("forensic_chain.jsonl"),
    };
    let config = McpServerConfig {
        paths,
        allow_eval: false,
        mrtr_secret: b"fsp-mcp-test-mrtr-secret-2026".to_vec(),
    };
    let server = FspMcpServer::new(config);
    (dir, server)
}

fn write_sample_song(path: &Path) {
    let song_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Song>
  <Attributes x:id="Root">
    <Attributes x:id="timeContext">
      <List x:id="tempoMap">
        <TempoMapSegment start="0" tempo="0.5"/>
      </List>
    </Attributes>
    <List x:id="Tracks">
      <MediaTrack name="Lead Vox" mediaType="Audio" trackID="t1"/>
    </List>
  </Attributes>
</Song>"#;

    let mixer_xml = concat!(
        "\u{FEFF}<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
        "<AudioMixer>\n",
        "\t<ChannelGroup name=\"AudioTrack\">\n",
        "\t\t<AudioTrackChannel label=\"Lead Vox\" gain=\"1.0\" pan=\"0.5\">\n",
        "\t\t\t<UID x:id=\"uniqueID\" uid=\"{1111}\"/>\n",
        "\t\t\t<Connection x:id=\"destination\" objectID=\"{9999}/Input\" friendlyName=\"Main\"/>\n",
        "\t\t\t<Attributes x:id=\"Sends\"></Attributes>\n",
        "\t\t</AudioTrackChannel>\n",
        "\t</ChannelGroup>\n",
        "\t<ChannelGroup name=\"AudioGroup\">\n",
        "\t\t<AudioGroupChannel label=\"Vox Bus\" gain=\"1.0\" pan=\"0.5\">\n",
        "\t\t\t<UID x:id=\"uniqueID\" uid=\"{2222}\"/>\n",
        "\t\t\t<Connection x:id=\"destination\" objectID=\"{9999}/Input\" friendlyName=\"Main\"/>\n",
        "\t\t</AudioGroupChannel>\n",
        "\t</ChannelGroup>\n",
        "\t<ChannelGroup name=\"AudioOutput\">\n",
        "\t\t<AudioOutputChannel label=\"Main\" gain=\"1.0\" pan=\"0.5\">\n",
        "\t\t\t<UID x:id=\"uniqueID\" uid=\"{9999}\"/>\n",
        "\t\t</AudioOutputChannel>\n",
        "\t</ChannelGroup>\n",
        "</AudioMixer>\n"
    );

    let mut archive = SongArchive::default();
    archive.upsert_entry(
        "Song/song.xml",
        song_xml.as_bytes().to_vec(),
        zip::CompressionMethod::Deflated,
    );
    archive.upsert_entry(
        "Devices/audiomixer.xml",
        mixer_xml.as_bytes().to_vec(),
        zip::CompressionMethod::Deflated,
    );
    archive
        .write_to(path, WriteMode::CreateNew)
        .expect("write sample .song");
}

fn first_text(res: &rmcp::model::CallToolResult) -> &str {
    res.content
        .first()
        .and_then(|c| c.as_text())
        .map(|t| t.text.as_str())
        .expect("expected text content block")
}

fn assert_tool_grade_a(
    tool: &rmcp::model::Tool,
    expected_read_only: &BTreeSet<&str>,
    expected_destructive: &BTreeSet<&str>,
) {
    let name = tool.name.as_ref();
    assert!(
        !name.is_empty()
            && name.len() <= 48
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-'),
        "tool name '{name}' violates ^[a-z0-9_-]{{1,48}}$"
    );

    let desc = tool
        .description
        .as_deref()
        .expect("every tool must have a description");
    assert!(
        (25..=1000).contains(&desc.len()),
        "tool '{name}' description length {} outside [25, 1000]",
        desc.len()
    );

    let ann = tool
        .annotations
        .as_ref()
        .expect("every tool must declare ToolAnnotations");
    if expected_read_only.contains(name) {
        assert_eq!(ann.read_only_hint, Some(true), "{name} must be read_only");
        assert_eq!(
            ann.destructive_hint,
            Some(false),
            "{name} must not be destructive"
        );
        assert_eq!(ann.idempotent_hint, Some(true), "{name} must be idempotent");
    } else {
        assert_eq!(
            ann.read_only_hint,
            Some(false),
            "{name} must not be read_only"
        );
        assert_eq!(
            ann.destructive_hint,
            Some(expected_destructive.contains(name)),
            "unexpected destructive_hint on {name}"
        );
    }

    let schema = tool.schema_as_json_value();
    assert_eq!(
        schema["type"],
        json!("object"),
        "{name} schema must be object"
    );
    assert_eq!(
        schema["additionalProperties"],
        json!(false),
        "{name} schema must forbid unknown fields"
    );
    assert!(
        schema["properties"]["response_format"].is_object(),
        "{name} schema must include response_format"
    );
}

#[tokio::test]
async fn catalog_has_exact_20_grade_a_tools() {
    let (_dir, server) = make_test_server();
    let tools = server.list_registered_tools();
    assert_eq!(tools.len(), 20, "must expose exactly 20 curated MCP tools");

    let expected_names: BTreeSet<&str> = [
        "inspect_session",
        "inspect_mixer",
        "inspect_midi_arrangement",
        "inspect_song_file",
        "analyze_audio",
        "control_transport",
        "manage_session",
        "mutate_tracks",
        "mutate_mixer",
        "mutate_plugins",
        "mutate_events",
        "mutate_midi_notes",
        "mutate_midi_cc",
        "mutate_automation",
        "mutate_arrangement",
        "control_recording",
        "control_show_page",
        "edit_song_file",
        "workflow_mix_assistant",
        "workflow_track_setup",
    ]
    .into_iter()
    .collect();

    let expected_read_only: BTreeSet<&str> = [
        "inspect_session",
        "inspect_mixer",
        "inspect_midi_arrangement",
        "inspect_song_file",
        "analyze_audio",
    ]
    .into_iter()
    .collect();

    let expected_destructive: BTreeSet<&str> = [
        "manage_session",
        "mutate_tracks",
        "mutate_events",
        "mutate_automation",
        "mutate_arrangement",
        "control_recording",
        "edit_song_file",
    ]
    .into_iter()
    .collect();

    let actual_names: BTreeSet<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
    assert_eq!(actual_names, expected_names);

    for tool in &tools {
        assert_tool_grade_a(tool, &expected_read_only, &expected_destructive);
    }

    server.shutdown();
}

#[tokio::test]
async fn snapshot_exported_tool_catalog() {
    let (_dir, server) = make_test_server();
    let summary: Vec<Value> = server
        .list_registered_tools()
        .into_iter()
        .map(|t| {
            let schema = t.schema_as_json_value();
            let mut prop_names: Vec<String> = schema["properties"]
                .as_object()
                .map(|m| m.keys().cloned().collect())
                .unwrap_or_default();
            prop_names.sort();
            json!({
                "name": t.name,
                "title": t.title,
                "annotations": t.annotations,
                "required": schema["required"],
                "properties": prop_names,
            })
        })
        .collect();

    insta::assert_json_snapshot!("tool_catalog_20", summary);
    server.shutdown();
}

#[tokio::test]
async fn offline_ccr_retrieve_and_invalid_handle_sep_1303() {
    let (_dir, server) = make_test_server();
    let payload = json!({
        "tracks": [
            { "name": "Kick", "muted": false },
            { "name": "Snare", "muted": false }
        ]
    });
    let entry = server.ccr_store().store(&payload).expect("store CCR");

    let ok_res = server
        .inspect_session(Parameters(InspectSessionParams {
            operation: SessionInspectOp::CcrRetrieve,
            query: None,
            category: None,
            limit: None,
            handle: Some(entry.handle.clone()),
            response_format: Some(ResponseFormat::Concise),
        }))
        .await;
    assert_eq!(ok_res.is_error, Some(false));
    let parsed: Value = serde_json::from_str(first_text(&ok_res)).expect("valid json");
    assert_eq!(parsed, payload);

    // Invalid handle must return SEP-1303 tool error (is_error == Some(true)).
    let err_res = server
        .inspect_session(Parameters(InspectSessionParams {
            operation: SessionInspectOp::CcrRetrieve,
            query: None,
            category: None,
            limit: None,
            handle: Some("ccr://../traversal".to_owned()),
            response_format: None,
        }))
        .await;
    assert_eq!(err_res.is_error, Some(true));
    let err_json: Value = serde_json::from_str(first_text(&err_res)).expect("valid error json");
    assert_eq!(err_json["error_kind"], json!("validation"));

    server.shutdown();
}

#[tokio::test]
async fn offline_analyze_audio_capabilities_and_missing_wav_error() {
    let (_dir, server) = make_test_server();

    let caps_res = server
        .analyze_audio(Parameters(AnalyzeAudioParams {
            operation: AudioAnalyzeOp::Capabilities,
            wav_path: None,
            reference_path: None,
            duration_seconds: None,
            track: None,
            output_path: None,
            min_bpm: None,
            max_bpm: None,
            sensitivity: None,
            response_format: Some(ResponseFormat::Concise),
        }))
        .await;
    assert_eq!(caps_res.is_error, Some(false));
    let caps: Value = serde_json::from_str(first_text(&caps_res)).expect("valid caps json");
    assert!(caps["backend"].is_string());
    assert!(caps["recommended_mode"].is_string());

    let missing_res = server
        .analyze_audio(Parameters(AnalyzeAudioParams {
            operation: AudioAnalyzeOp::AnalyzeWav,
            wav_path: Some("nonexistent_audio_file_12345.wav".to_owned()),
            reference_path: None,
            duration_seconds: None,
            track: None,
            output_path: None,
            min_bpm: None,
            max_bpm: None,
            sensitivity: None,
            response_format: None,
        }))
        .await;
    assert_eq!(missing_res.is_error, Some(true));
    let err_json: Value = serde_json::from_str(first_text(&missing_res)).expect("valid error json");
    assert_eq!(err_json["error_kind"], json!("audio"));

    server.shutdown();
}

fn mix_edit_params(
    song_path: &Path,
    out_path: &Path,
    target_bus: &str,
    request_state: Option<String>,
) -> EditSongFileParams {
    EditSongFileParams {
        operation: SongFileEditOp::MixEdit,
        song_path: song_path.display().to_string(),
        output_path: out_path.display().to_string(),
        channel: Some("Lead Vox".to_owned()),
        target_bus: Some(target_bus.to_owned()),
        send_level_db: None,
        prefader: None,
        volume_db: None,
        source_song_path: None,
        source_preset: None,
        destination_preset: None,
        xml_tag: None,
        xml_attr: None,
        xml_value: None,
        confirm: None,
        request_state,
        response_format: Some(ResponseFormat::Concise),
    }
}

#[tokio::test]
async fn offline_song_inspect_and_mrtr_gated_edit_flow() {
    let (dir, server) = make_test_server();
    let song_path = dir.path().join("Songs").join("Demo.song");
    let out_path = dir.path().join("Songs").join("Demo_routed.song");
    write_sample_song(&song_path);

    let list_res = server
        .inspect_song_file(Parameters(InspectSongFileParams {
            operation: SongFileInspectOp::ListSongs,
            song_path: None,
            compare_path: None,
            search_dir: None,
            query: Some("demo".to_owned()),
            limit: Some(10),
            detailed: None,
            response_format: Some(ResponseFormat::Concise),
        }))
        .await;
    assert_eq!(list_res.is_error, Some(false));
    let list_val: Value = serde_json::from_str(first_text(&list_res)).expect("list json");
    assert_eq!(list_val["count"], json!(1));

    let read_res = server
        .inspect_song_file(Parameters(InspectSongFileParams {
            operation: SongFileInspectOp::ReadSong,
            song_path: Some(song_path.display().to_string()),
            compare_path: None,
            search_dir: None,
            query: None,
            limit: None,
            detailed: Some(false),
            response_format: Some(ResponseFormat::Concise),
        }))
        .await;
    assert_eq!(read_res.is_error, Some(false));
    let read_val: Value = serde_json::from_str(first_text(&read_res)).expect("read json");
    assert_eq!(read_val["tracks"][0]["name"], json!("Lead Vox"));

    // 1. Missing confirm/request_state returns MRTR challenge (isError: true).
    let veto_res = server
        .edit_song_file(Parameters(mix_edit_params(
            &song_path, &out_path, "Vox Bus", None,
        )))
        .await;
    assert_eq!(veto_res.is_error, Some(true));
    let veto_json: Value = serde_json::from_str(first_text(&veto_res)).expect("veto json");
    assert_eq!(veto_json["mrtr_required"], json!(true));
    let token = veto_json["request_state"]
        .as_str()
        .expect("minted request_state")
        .to_owned();
    assert!(!out_path.exists());

    // 2. Tampered arguments with the minted token MUST be rejected.
    let tampered_res = server
        .edit_song_file(Parameters(mix_edit_params(
            &song_path,
            &out_path,
            "Main",
            Some(token.clone()),
        )))
        .await;
    assert_eq!(tampered_res.is_error, Some(true));
    assert!(!out_path.exists());

    // 3. Exact matching arguments with the minted token succeed via Copy-on-Write.
    let ok_edit = server
        .edit_song_file(Parameters(mix_edit_params(
            &song_path,
            &out_path,
            "Vox Bus",
            Some(token.clone()),
        )))
        .await;
    assert_eq!(ok_edit.is_error, Some(false));
    assert!(out_path.is_file());

    // 4. Replaying the same single-use MRTR token MUST be rejected.
    let replay_res = server
        .edit_song_file(Parameters(mix_edit_params(
            &song_path,
            &out_path,
            "Vox Bus",
            Some(token),
        )))
        .await;
    assert_eq!(replay_res.is_error, Some(true));

    // 5. Forensic SHA-256 hash chain must be cryptographically intact.
    let chain = server.audit_chain().verify_chain().expect("verify chain");
    assert!(chain.valid);
    assert_eq!(chain.records, 4);

    server.shutdown();
}

async fn send_raw_http(addr: std::net::SocketAddr, request: &str) -> String {
    let mut stream = TcpStream::connect(addr).await.expect("connect http");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write http req");
    stream.flush().await.expect("flush http req");
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.expect("read http resp");
    String::from_utf8_lossy(&buf).into_owned()
}

#[tokio::test]
async fn http_well_known_discovery_and_origin_403_guard() {
    let (_dir, server) = make_test_server();
    let router = build_http_router(&server);
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind ephemeral port");
    let addr = listener.local_addr().expect("local addr");

    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    // 1. GET /.well-known/mcp returns discovery metadata with tool_count: 20.
    let well_known_req = format!(
        "GET /.well-known/mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
        addr.port()
    );
    let resp = send_raw_http(addr, &well_known_req).await;
    assert!(
        resp.starts_with("HTTP/1.1 200 OK"),
        "expected 200 OK, got: {resp}"
    );
    let body = resp.split("\r\n\r\n").nth(1).expect("http body");
    let meta: Value = serde_json::from_str(body).expect("well-known json");
    assert_eq!(meta["server_name"], json!("fender-studio-pro-mcp"));
    assert_eq!(meta["tool_count"], json!(20));
    assert_eq!(
        meta["protocol_versions"],
        json!(["2026-07-28", "2025-11-25"])
    );

    // 2. Non-localhost Origin on /mcp MUST return 403 Forbidden.
    let evil_origin_req = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: https://evil.example\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}",
        addr.port()
    );
    let evil_resp = send_raw_http(addr, &evil_origin_req).await;
    assert!(
        evil_resp.starts_with("HTTP/1.1 403 Forbidden"),
        "expected 403 Forbidden for non-localhost Origin, got: {evil_resp}"
    );

    // 3. Non-localhost Host on /mcp MUST return 403 Forbidden.
    let evil_host_req = "POST /mcp HTTP/1.1\r\nHost: evil.example\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
    let evil_host_resp = send_raw_http(addr, evil_host_req).await;
    assert!(
        evil_host_resp.starts_with("HTTP/1.1 403 Forbidden"),
        "expected 403 Forbidden for non-localhost Host, got: {evil_host_resp}"
    );

    handle.abort();
    server.shutdown();
}
