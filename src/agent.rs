//! Which agent is writing. Names are self-reported: `--as`, then `VECTOR_AGENT`, then MCP `clientInfo`.

use std::cell::RefCell;

use crate::db::{self, Db};

#[derive(Default)]
struct AgentCtx {
    cli_as: Option<String>,
    mcp_name: Option<String>,
    mcp_title: Option<String>,
    /// Display name snapshotted for the event written after this mutation.
    event_name: Option<String>,
}

thread_local! {
    static CTX: RefCell<AgentCtx> = RefCell::new(AgentCtx::default());
}

/// Flags whose following token is a value, so `--as` there is data and must not be stripped.
const VALUE_FLAGS: &[&str] = &[
    "--title",
    "--goal",
    "--due",
    "--priority",
    "--note",
    "--date",
    "--to",
    "--effort",
    "--high",
    "--low",
    "--stress",
    "--action",
    "--out",
    "-o",
];

/// Remove `--as` / `--as=value` from `args`. A missing value is an error.
/// Does not consume the token after a value flag, even when that token is `--as`.
pub fn take_as(args: &mut Vec<String>) -> Result<Option<String>, String> {
    let mut found = None;
    let mut kept = Vec::with_capacity(args.len());
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if VALUE_FLAGS.contains(&a) {
            kept.push(args[i].clone());
            if let Some(next) = args.get(i + 1) {
                kept.push(next.clone());
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if let Some(value) = a.strip_prefix("--as=") {
            if value.is_empty() {
                return Err("missing value for --as".into());
            }
            found = Some(value.to_string());
            i += 1;
            continue;
        }
        if a == "--as" {
            let Some(value) = args.get(i + 1) else {
                return Err("missing value for --as".into());
            };
            if value.starts_with("--") {
                return Err("missing value for --as".into());
            }
            found = Some(value.clone());
            i += 2;
            continue;
        }
        kept.push(args[i].clone());
        i += 1;
    }
    *args = kept;
    Ok(found)
}

pub fn set_cli_as(name: Option<String>) {
    CTX.with(|c| c.borrow_mut().cli_as = name);
}

pub fn set_mcp_client(name: Option<String>, title: Option<String>) {
    CTX.with(|c| {
        let mut ctx = c.borrow_mut();
        ctx.mcp_name = name;
        ctx.mcp_title = title;
    });
}

/// Raw name for this write, after precedence and empty-sanitized fallthrough.
pub fn resolved_raw() -> Option<String> {
    let ctx = CTX.with(|c| {
        let ctx = c.borrow();
        (ctx.cli_as.clone(), ctx.mcp_name.clone(), ctx.mcp_title.clone())
    });
    [ctx.0, env_agent(), ctx.1, ctx.2]
        .into_iter()
        .flatten()
        .find(|candidate| vector_core::agent::sanitize_agent_name(candidate).is_some())
}

fn env_agent() -> Option<String> {
    std::env::var("VECTOR_AGENT").ok().filter(|s| !s.is_empty())
}

/// Ensure the agent row for this write. Unnamed agent writes stay `None` (`via agent`).
pub fn stamp(db: &Db) -> Result<Option<i64>, String> {
    CTX.with(|c| c.borrow_mut().event_name = None);
    let Some(raw) = resolved_raw() else { return Ok(None) };
    let Some((key, display)) = vector_core::agent::identity(&raw) else { return Ok(None) };
    let id = db.ensure_agent(&key, &display).map_err(db::format_db_error)?;
    let shown = db.agent_display_name(id).map_err(db::format_db_error)?.unwrap_or(display);
    CTX.with(|c| c.borrow_mut().event_name = Some(shown));
    Ok(Some(id))
}

/// Display name recorded on the event for the write that just ran. `None` when unnamed.
pub fn event_name() -> Option<String> {
    if let Some(name) = CTX.with(|c| c.borrow().event_name.clone()) {
        return Some(name);
    }
    // Completions and other writes that do not create a row still name the acting agent.
    let raw = resolved_raw()?;
    vector_core::agent::identity(&raw).map(|(_, display)| display)
}

#[cfg(test)]
pub fn reset_for_test() {
    CTX.with(|c| *c.borrow_mut() = AgentCtx::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn take_as_skips_values_of_other_flags() {
        let mut args = vec!["add".into(), "--title".into(), "--as".into(), "--as".into(), "Cursor".into()];
        assert_eq!(take_as(&mut args).unwrap().as_deref(), Some("Cursor"));
        assert_eq!(args, vec!["add", "--title", "--as"]);
    }

    #[test]
    fn empty_override_falls_through() {
        // `resolved_raw` reads `VECTOR_AGENT`. Hold the env lock so a parallel test cannot set it.
        let _guard = crate::db::DATA_DIR_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev = std::env::var_os("VECTOR_AGENT");
        std::env::remove_var("VECTOR_AGENT");
        reset_for_test();
        let result = std::panic::catch_unwind(|| {
            set_cli_as(Some("***".into()));
            set_mcp_client(Some("codex-mcp-client".into()), None);
            assert_eq!(resolved_raw().as_deref(), Some("codex-mcp-client"));
        });
        match prev {
            Some(v) => std::env::set_var("VECTOR_AGENT", v),
            None => std::env::remove_var("VECTOR_AGENT"),
        }
        reset_for_test();
        if let Err(p) = result {
            std::panic::resume_unwind(p);
        }
    }

    #[test]
    fn vector_agent_loses_to_as_and_beats_the_client_name() {
        let _guard = crate::db::DATA_DIR_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev = std::env::var_os("VECTOR_AGENT");
        std::env::set_var("VECTOR_AGENT", "Desk");
        reset_for_test();
        let result = std::panic::catch_unwind(|| {
            set_mcp_client(Some("cursor-vscode".into()), None);
            assert_eq!(resolved_raw().as_deref(), Some("Desk"));
            set_cli_as(Some("Claude".into()));
            assert_eq!(resolved_raw().as_deref(), Some("Claude"));
            set_cli_as(None);
            std::env::remove_var("VECTOR_AGENT");
            assert_eq!(resolved_raw().as_deref(), Some("cursor-vscode"));
        });
        match prev {
            Some(v) => std::env::set_var("VECTOR_AGENT", v),
            None => std::env::remove_var("VECTOR_AGENT"),
        }
        reset_for_test();
        if let Err(p) = result {
            std::panic::resume_unwind(p);
        }
    }
}
