//! Stateful interactive REPL (`fsp> `) built on `rustyline`.

use std::fs;
use std::io::{self, Write as _};
use std::path::PathBuf;

use fsp_bridge::actor::read_bridge_status;
use fsp_bridge::installer::run_doctor;
use fsp_core::audit::AuditChain;
use fsp_core::ccr::CcrStore;
use fsp_core::paths::FspPaths;
use rustyline::DefaultEditor;
use rustyline::error::ReadlineError;
use serde_json::json;

use crate::cli::OutputFormat;
use crate::output::{print_value, render_doctor_human};

/// Stateful context retained across REPL commands.
#[derive(Debug, Clone)]
pub(crate) struct ReplContext {
    pub(crate) paths: FspPaths,
    pub(crate) format: OutputFormat,
    pub(crate) active_song: Option<PathBuf>,
    pub(crate) selected_track: Option<String>,
    pub(crate) history_path: PathBuf,
}

impl ReplContext {
    /// Initialize a new REPL context from discovered [`FspPaths`] and default [`OutputFormat`].
    pub(crate) fn new(paths: FspPaths, format: OutputFormat) -> Self {
        let history_path = paths.data_dir.join("repl_history.txt");
        Self {
            paths,
            format,
            active_song: None,
            selected_track: None,
            history_path,
        }
    }
}

/// Run the interactive `fsp> ` REPL until `exit`, `quit`, or `EOF`.
pub(crate) async fn run_repl(mut ctx: ReplContext) -> anyhow::Result<()> {
    let mut editor = DefaultEditor::new()?;
    if ctx.history_path.is_file() {
        let _ = editor.load_history(&ctx.history_path);
    }

    writeln!(
        io::stdout(),
        "fsp interactive REPL (type 'help' for commands, 'exit' to quit)"
    )?;

    loop {
        match editor.readline("fsp> ") {
            Ok(line) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let _ = editor.add_history_entry(trimmed);

                match execute_repl_line(&mut ctx, trimmed).await {
                    Ok(ReplFlow::Continue) => {}
                    Ok(ReplFlow::Exit) => break,
                    Err(err) => {
                        let _ = writeln!(io::stderr(), "error: {err}");
                    }
                }
            }
            Err(ReadlineError::Interrupted) => {
                let _ = writeln!(io::stderr(), "(Ctrl-C) type 'exit' or press Ctrl-D to quit");
            }
            Err(ReadlineError::Eof) => break,
            Err(err) => return Err(err.into()),
        }
    }

    if let Some(parent) = ctx.history_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = editor.save_history(&ctx.history_path);
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReplFlow {
    Continue,
    Exit,
}

async fn execute_repl_line(ctx: &mut ReplContext, line: &str) -> anyhow::Result<ReplFlow> {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    let Some((&head, rest)) = tokens.split_first() else {
        return Ok(ReplFlow::Continue);
    };

    match head {
        "exit" | "quit" | "q" => return Ok(ReplFlow::Exit),
        "help" | "?" => print_help()?,
        "context" | "ctx" => {
            let val = json!({
                "active_song": ctx.active_song.as_ref().map(|p| p.display().to_string()),
                "selected_track": ctx.selected_track,
                "format": ctx.format,
                "profile_dir": ctx.paths.profile_dir.as_ref().map(|p| p.display().to_string()),
            });
            print_value(&val, ctx.format, Some("REPL Context"))?;
        }
        "use" => handle_use(ctx, rest)?,
        "clear" => handle_clear(ctx, rest)?,
        "format" => handle_format(ctx, rest)?,
        "status" => {
            let status = read_bridge_status(&ctx.paths.mailbox_dir);
            let val = serde_json::to_value(&status)?;
            print_value(&val, ctx.format, Some("Bridge Status"))?;
        }
        "doctor" => {
            let report = run_doctor(&ctx.paths, None).await;
            if ctx.format == OutputFormat::Human {
                writeln!(io::stdout(), "{}", render_doctor_human(&report))?;
            } else {
                let val = serde_json::to_value(&report)?;
                print_value(&val, ctx.format, None)?;
            }
        }
        "song" => handle_song(ctx, rest)?,
        "audit" => handle_audit(ctx, rest)?,
        "ccr" => handle_ccr(ctx, rest)?,
        other => {
            writeln!(
                io::stderr(),
                "unknown command '{other}' (type 'help' for available commands)"
            )?;
        }
    }

    Ok(ReplFlow::Continue)
}

fn handle_use(ctx: &mut ReplContext, args: &[&str]) -> anyhow::Result<()> {
    match args {
        ["song", path_parts @ ..] if !path_parts.is_empty() => {
            let joined = path_parts.join(" ");
            ctx.active_song = Some(PathBuf::from(&joined));
            writeln!(io::stdout(), "active_song = {joined}")?;
        }
        ["track", name_parts @ ..] if !name_parts.is_empty() => {
            let joined = name_parts.join(" ");
            ctx.selected_track = Some(joined.clone());
            writeln!(io::stdout(), "selected_track = {joined}")?;
        }
        _ => {
            writeln!(io::stderr(), "usage: use song <path> | use track <name>")?;
        }
    }
    Ok(())
}

fn handle_clear(ctx: &mut ReplContext, args: &[&str]) -> anyhow::Result<()> {
    match args {
        ["song"] => {
            ctx.active_song = None;
            writeln!(io::stdout(), "cleared active_song")?;
        }
        ["track"] => {
            ctx.selected_track = None;
            writeln!(io::stdout(), "cleared selected_track")?;
        }
        _ => writeln!(io::stderr(), "usage: clear song | clear track")?,
    }
    Ok(())
}

fn handle_format(ctx: &mut ReplContext, args: &[&str]) -> anyhow::Result<()> {
    match args {
        ["human"] => ctx.format = OutputFormat::Human,
        ["json"] => ctx.format = OutputFormat::Json,
        ["toon"] => ctx.format = OutputFormat::Toon,
        _ => {
            writeln!(io::stderr(), "usage: format <human|json|toon>")?;
            return Ok(());
        }
    }
    writeln!(io::stdout(), "format = {:?}", ctx.format)?;
    Ok(())
}

fn handle_song(ctx: &ReplContext, args: &[&str]) -> anyhow::Result<()> {
    match args {
        ["list", query_parts @ ..] => {
            let query = if query_parts.is_empty() {
                None
            } else {
                Some(query_parts.join(" "))
            };
            let songs = fsp_song::parser::list_songs(&ctx.paths.song_roots, query.as_deref(), 25)?;
            let val = serde_json::to_value(&songs)?;
            print_value(&val, ctx.format, Some("Songs"))?;
        }
        ["read", path_parts @ ..] => {
            let target = if path_parts.is_empty() {
                ctx.active_song.clone().ok_or_else(|| {
                    anyhow::anyhow!(
                        "no song path provided and active_song is unset (run `use song <path>`)"
                    )
                })?
            } else {
                PathBuf::from(path_parts.join(" "))
            };
            let summary = fsp_song::parser::read_song(&target, false)?;
            let val = serde_json::to_value(&summary)?;
            print_value(&val, ctx.format, Some("Song Summary"))?;
        }
        _ => writeln!(io::stderr(), "usage: song list [query] | song read [path]")?,
    }
    Ok(())
}

fn handle_audit(ctx: &ReplContext, args: &[&str]) -> anyhow::Result<()> {
    match args {
        ["verify-chain"] => {
            let chain = AuditChain::new(ctx.paths.audit_log_path.clone());
            let verification = chain.verify_chain()?;
            let val = serde_json::to_value(&verification)?;
            print_value(&val, ctx.format, Some("Forensic Chain"))?;
        }
        _ => writeln!(io::stderr(), "usage: audit verify-chain")?,
    }
    Ok(())
}

fn handle_ccr(ctx: &ReplContext, args: &[&str]) -> anyhow::Result<()> {
    let store = CcrStore::new(ctx.paths.ccr_dir.clone());
    match args {
        ["list"] => {
            let entries = store.list()?;
            let val = serde_json::to_value(&entries)?;
            print_value(&val, ctx.format, Some("CCR Entries"))?;
        }
        ["get", handle] => {
            let payload = store.retrieve(handle)?;
            print_value(&payload, ctx.format, Some(handle))?;
        }
        ["prune"] => {
            let removed = store.prune()?;
            let val = json!({ "removed": removed });
            print_value(&val, ctx.format, Some("CCR Prune"))?;
        }
        _ => writeln!(
            io::stderr(),
            "usage: ccr list | ccr get <handle> | ccr prune"
        )?,
    }
    Ok(())
}

fn print_help() -> anyhow::Result<()> {
    let help = "\
Available REPL commands:
  help                        Show this help message
  status                      Show live SpiderMonkey bridge status
  doctor                      Run installation & environment diagnostics
  song list [query]           List discovered .song files
  song read [path]            Summarize a .song file (defaults to active_song)
  audit verify-chain          Verify SHA-256 forensic audit hash chain
  ccr list                    List stored CCR Dual payloads
  ccr get <handle>            Retrieve a stored CCR payload
  ccr prune                   Remove all stored CCR payloads
  use song <path>             Set active_song context
  use track <name>            Set selected_track context
  clear song|track            Clear active context field
  context                     Show current REPL context
  format <human|json|toon>    Switch output format
  exit | quit                 Exit the REPL";
    writeln!(io::stdout(), "{help}")?;
    Ok(())
}
