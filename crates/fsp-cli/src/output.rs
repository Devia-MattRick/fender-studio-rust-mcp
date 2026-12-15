//! Dual-mode output formatter (`human`, `json`, `toon`) for `fsp-cli`.

use std::fmt::Write as _;
use std::io::{self, Write as _};

use fsp_bridge::types::{CheckStatus, DoctorReport};
use serde_json::{Map, Value};

use crate::cli::OutputFormat;

/// Format a JSON [`Value`] according to the requested [`OutputFormat`].
pub(crate) fn format_value(
    value: &Value,
    format: OutputFormat,
    title: Option<&str>,
) -> anyhow::Result<String> {
    match format {
        OutputFormat::Json => Ok(serde_json::to_string_pretty(value)?),
        OutputFormat::Toon => Ok(fsp_core::toon::encode(value)),
        OutputFormat::Human => Ok(render_human(value, title)),
    }
}

/// Format and write a JSON [`Value`] to `stdout`.
pub(crate) fn print_value(
    value: &Value,
    format: OutputFormat,
    title: Option<&str>,
) -> anyhow::Result<()> {
    let rendered = format_value(value, format, title)?;
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{rendered}")?;
    stdout.flush()?;
    Ok(())
}

/// Render a [`DoctorReport`] in a concise human-readable diagnostic layout.
pub(crate) fn render_doctor_human(report: &DoctorReport) -> String {
    let mut out = String::new();
    let overall = if report.ok { "OK" } else { "ISSUES DETECTED" };
    let _ = writeln!(
        out,
        "Fender Studio Pro MCP Doctor — {overall} (build {})",
        report.build_hash
    );
    for check in &report.checks {
        let badge = match check.status {
            CheckStatus::Pass => "[PASS]",
            CheckStatus::Warn => "[WARN]",
            CheckStatus::Fail => "[FAIL]",
            CheckStatus::Info => "[INFO]",
        };
        let _ = writeln!(out, "  {badge} {}: {}", check.name, check.detail);
        if let Some(fix) = &check.fix {
            let _ = writeln!(out, "         fix: {fix}");
        }
    }
    out.trim_end().to_owned()
}

fn render_human(value: &Value, title: Option<&str>) -> String {
    let mut out = String::new();
    if let Some(header) = title {
        let _ = writeln!(out, "{header}");
        let _ = writeln!(out, "{}", "-".repeat(header.len().min(60)));
    }
    match value {
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str("(empty)");
            } else if let Some(table) = try_render_table(items) {
                out.push_str(&table);
            } else {
                for item in items {
                    let _ = writeln!(out, "- {}", format_scalar_human(item));
                }
            }
        }
        Value::Object(map) => render_object_human(map, 0, &mut out),
        other => out.push_str(&format_scalar_human(other)),
    }
    out.trim_end().to_owned()
}

fn render_object_human(map: &Map<String, Value>, indent: usize, out: &mut String) {
    if map.is_empty() {
        out.push_str("{}");
        return;
    }
    let pad = " ".repeat(indent);
    for (key, val) in map {
        match val {
            Value::Array(items) if !items.is_empty() => {
                let _ = writeln!(out, "{pad}{key}:");
                if let Some(table) = try_render_table(items) {
                    for line in table.lines() {
                        let _ = writeln!(out, "{pad}  {line}");
                    }
                } else {
                    for item in items {
                        let _ = writeln!(out, "{pad}  - {}", format_scalar_human(item));
                    }
                }
            }
            Value::Object(child) if !child.is_empty() => {
                let _ = writeln!(out, "{pad}{key}:");
                render_object_human(child, indent + 2, out);
            }
            other => {
                let _ = writeln!(out, "{pad}{key}: {}", format_scalar_human(other));
            }
        }
    }
}

fn try_render_table(items: &[Value]) -> Option<String> {
    let first = items.first()?.as_object()?;
    if first.is_empty() {
        return None;
    }
    let cols: Vec<&str> = first.keys().map(String::as_str).collect();
    let mut rows: Vec<Vec<String>> = Vec::with_capacity(items.len());
    let mut widths: Vec<usize> = cols.iter().map(|c| c.len()).collect();

    for item in items {
        let obj = item.as_object()?;
        if obj.len() != cols.len() {
            return None;
        }
        let mut row = Vec::with_capacity(cols.len());
        for (idx, col) in cols.iter().enumerate() {
            let val = obj.get(*col)?;
            if matches!(val, Value::Object(_) | Value::Array(_)) {
                return None;
            }
            let cell = format_scalar_human(val);
            if cell.len() > widths[idx] {
                widths[idx] = cell.len();
            }
            row.push(cell);
        }
        rows.push(row);
    }

    let mut out = String::new();
    for (idx, col) in cols.iter().enumerate() {
        if idx > 0 {
            out.push_str("  ");
        }
        let _ = write!(out, "{col:<width$}", width = widths[idx]);
    }
    out.push('\n');
    for (idx, width) in widths.iter().enumerate() {
        if idx > 0 {
            out.push_str("  ");
        }
        out.push_str(&"-".repeat(*width));
    }
    for row in rows {
        out.push('\n');
        for (idx, cell) in row.iter().enumerate() {
            if idx > 0 {
                out.push_str("  ");
            }
            let _ = write!(out, "{cell:<width$}", width = widths[idx]);
        }
    }
    Some(out)
}

fn format_scalar_human(val: &Value) -> String {
    match val {
        Value::Null => "-".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(a) if a.is_empty() => "[]".to_owned(),
        Value::Object(m) if m.is_empty() => "{}".to_owned(),
        other => serde_json::to_string(other).unwrap_or_else(|_| String::new()),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn formats_json_toon_and_human_table_consistently() {
        let sample = json!([
            {"name": "Kick", "mute": false, "gain": 0.8},
            {"name": "Snare", "mute": true, "gain": 0.65}
        ]);

        let as_json = format_value(&sample, OutputFormat::Json, None).expect("json format");
        let parsed: Value = serde_json::from_str(&as_json).expect("valid json");
        assert_eq!(parsed, sample);

        let as_toon = format_value(&sample, OutputFormat::Toon, None).expect("toon format");
        assert!(as_toon.starts_with("[2] "));
        let decoded = fsp_core::toon::decode(&as_toon).expect("toon round-trip");
        assert_eq!(decoded, sample);

        let as_human =
            format_value(&sample, OutputFormat::Human, Some("Tracks")).expect("human format");
        assert!(as_human.contains("Tracks"));
        assert!(as_human.contains("Kick"));
        assert!(as_human.contains("Snare"));
        assert!(as_human.contains("----"));
    }

    #[test]
    fn renders_doctor_report_with_badges_and_fix_hints() {
        let report = DoctorReport {
            ok: false,
            build_hash: "abcdef012345".to_owned(),
            checks: vec![
                fsp_bridge::types::CheckResult::pass("Studio Pro profile", "C:\\Profile"),
                fsp_bridge::types::CheckResult::fail(
                    "Bridge device",
                    "not installed",
                    Some("Run `fsp setup`"),
                ),
            ],
        };

        let rendered = render_doctor_human(&report);
        assert!(rendered.contains("ISSUES DETECTED"));
        assert!(rendered.contains("[PASS] Studio Pro profile"));
        assert!(rendered.contains("[FAIL] Bridge device"));
        assert!(rendered.contains("fix: Run `fsp setup`"));
    }
}
