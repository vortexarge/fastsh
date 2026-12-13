//! Project-scoped installer (Vortex Arge fork).
//!
//! "fastsh install --project <dir> --agent <id>" registers the executable that is running
//! right now as an MCP server inside ONE project folder and writes a short usage rule for
//! that agent. It never copies the binary, never edits user-level agent configuration,
//! never installs hooks or shortcuts, and never touches the network.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

pub(crate) fn env_flag_str_enabled(v: &str) -> bool {
    let t = v.trim().to_ascii_lowercase();
    !t.is_empty() && !matches!(t.as_str(), "0" | "false" | "no" | "off")
}

pub(crate) fn env_flag_enabled(name: &str) -> bool {
    std::env::var(name)
        .ok()
        .is_some_and(|v| env_flag_str_enabled(&v))
}

fn atomic_write_text(path: &Path, content: &str) -> Result<(), String> {
    crate::atomic_fs::write_atomic_durable(path, content.as_bytes(), None, false)
        .map(|_| ())
        .map_err(|e| format!("write error: {e}"))
}

fn strip_bom(s: &str) -> &str {
    s.strip_prefix('\u{FEFF}').unwrap_or(s)
}

// ============================================================================
// Supported agents (project-level configuration only)
// ============================================================================

const MCP_ARGS: &[&str] = &["mcp"];
const RULE_BLOCK_START: &str = "<!-- fastsh:start -->";
const RULE_BLOCK_END: &str = "<!-- fastsh:end -->";

/// How a host shows the three fastsh tools to its model; used only to word the rule file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolNaming {
    /// Claude Code: mcp__fastsh__run
    DoubleUnderscore,
    /// Gemini CLI: mcp_fastsh_run
    SingleUnderscore,
    /// Antigravity: call_mcp_tool(ServerName, ToolName)
    CallMcpTool,
    /// Bare tool names of the fastsh server.
    Plain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JsonShape {
    /// { "command": "<exe>", "args": ["mcp"] }
    Standard,
    /// { "type": "stdio", "command": "<exe>", "args": ["mcp"] }
    TypedStdio,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum McpFormat {
    Json {
        servers_path: &'static [&'static str],
        shape: JsonShape,
    },
    /// Codex "[mcp_servers.fastsh]" table.
    CodexToml,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuleFormat {
    /// A file fastsh owns as a whole (written, overwritten and deleted in one piece).
    OwnedFile { frontmatter: &'static str },
    /// A marked block inside an instructions file the project also uses for other things.
    MarkedBlock,
}

#[derive(Debug, Clone, Copy)]
struct ProjectAgent {
    id: &'static str,
    name: &'static str,
    aliases: &'static [&'static str],
    /// Folder or file whose presence shows the agent is used in a project.
    marker: &'static str,
    mcp_path: &'static [&'static str],
    mcp: McpFormat,
    rule_path: &'static [&'static str],
    rule: RuleFormat,
    naming: ToolNaming,
    /// Local (untracked) settings file that records the user's approval of project servers.
    approval_path: Option<&'static [&'static str]>,
    next_step: &'static str,
}

const PROJECT_AGENTS: &[ProjectAgent] = &[
    ProjectAgent {
        id: "claude-code",
        name: "Claude Code",
        aliases: &["claude", "claudecode"],
        marker: ".claude",
        mcp_path: &[".mcp.json"],
        mcp: McpFormat::Json {
            servers_path: &["mcpServers"],
            shape: JsonShape::TypedStdio,
        },
        rule_path: &[".claude", "rules", "fastsh.md"],
        rule: RuleFormat::OwnedFile { frontmatter: "" },
        naming: ToolNaming::DoubleUnderscore,
        approval_path: Some(&[".claude", "settings.local.json"]),
        next_step: "Restart the Claude Code session in this project (or run /mcp) so the fastsh server loads. Keep .claude/settings.local.json out of git.",
    },
    ProjectAgent {
        id: "cursor",
        name: "Cursor",
        aliases: &["cursor-agent"],
        marker: ".cursor",
        mcp_path: &[".cursor", "mcp.json"],
        mcp: McpFormat::Json {
            servers_path: &["mcpServers"],
            shape: JsonShape::TypedStdio,
        },
        rule_path: &[".cursor", "rules", "fastsh.mdc"],
        rule: RuleFormat::OwnedFile {
            frontmatter: "---\nalwaysApply: true\n---\n\n",
        },
        naming: ToolNaming::Plain,
        approval_path: None,
        next_step: "Restart Cursor and approve the fastsh MCP connection when it asks.",
    },
    ProjectAgent {
        id: "vscode",
        name: "VS Code (GitHub Copilot)",
        aliases: &["copilot", "github-copilot", "vscode-copilot", "copilot-cli", "vs-code"],
        marker: ".vscode",
        mcp_path: &[".mcp.json"],
        mcp: McpFormat::Json {
            servers_path: &["mcpServers"],
            shape: JsonShape::TypedStdio,
        },
        rule_path: &[".github", "instructions", "fastsh.instructions.md"],
        rule: RuleFormat::OwnedFile {
            frontmatter: "---\napplyTo: \"**\"\n---\n\n",
        },
        naming: ToolNaming::Plain,
        approval_path: None,
        next_step: "Reload the VS Code window; the workspace must be trusted for the fastsh server to start.",
    },
    ProjectAgent {
        id: "codex",
        name: "Codex CLI",
        aliases: &["codex-cli", "openai-codex"],
        marker: ".codex",
        mcp_path: &[".codex", "config.toml"],
        mcp: McpFormat::CodexToml,
        rule_path: &["AGENTS.md"],
        rule: RuleFormat::MarkedBlock,
        naming: ToolNaming::Plain,
        approval_path: None,
        next_step: "Restart Codex in this project; project configuration loads only when the project is trusted.",
    },
    ProjectAgent {
        id: "gemini-cli",
        name: "Gemini CLI",
        aliases: &["gemini"],
        marker: ".gemini",
        mcp_path: &[".gemini", "settings.json"],
        mcp: McpFormat::Json {
            servers_path: &["mcpServers"],
            shape: JsonShape::Standard,
        },
        rule_path: &["GEMINI.md"],
        rule: RuleFormat::MarkedBlock,
        naming: ToolNaming::SingleUnderscore,
        approval_path: None,
        next_step: "Restart Gemini CLI in this project; the folder must be trusted, then /mcp lists fastsh.",
    },
    ProjectAgent {
        id: "antigravity",
        name: "Antigravity",
        aliases: &["agy"],
        marker: ".agents",
        mcp_path: &[".agents", "mcp_config.json"],
        mcp: McpFormat::Json {
            servers_path: &["mcpServers"],
            shape: JsonShape::Standard,
        },
        rule_path: &[".agents", "rules", "fastsh.md"],
        rule: RuleFormat::OwnedFile {
            frontmatter: "---\ntrigger: always_on\ndescription: \"Route Windows commands, searches and file reads through the fastsh MCP server.\"\n---\n\n",
        },
        naming: ToolNaming::CallMcpTool,
        approval_path: None,
        next_step: "Restart Antigravity in this workspace so it reads .agents/mcp_config.json.",
    },
];

fn supported_ids() -> String {
    PROJECT_AGENTS
        .iter()
        .map(|a| a.id)
        .collect::<Vec<_>>()
        .join(", ")
}

fn find_project_agent(raw: &str) -> Option<&'static ProjectAgent> {
    let low = raw.trim().to_ascii_lowercase().replace(['_', ' '], "-");
    PROJECT_AGENTS
        .iter()
        .find(|a| a.id == low || a.aliases.contains(&low.as_str()))
}

/// Best-effort guess of the calling agent from its runtime environment markers.
fn detect_agent_from_env(vars: &[(String, String)]) -> Option<&'static ProjectAgent> {
    let truthy = |name: &str| {
        vars.iter()
            .any(|(k, v)| k.eq_ignore_ascii_case(name) && !matches!(v.trim(), "" | "0"))
    };
    if truthy("GEMINI_CLI") {
        return find_project_agent("gemini-cli");
    }
    let id = crate::agents::resolve_mcp_client_with_env("", vars.iter().cloned());
    find_project_agent(&id)
}

fn select_agents(
    requested: Option<&[String]>,
    vars: &[(String, String)],
) -> Result<Vec<&'static ProjectAgent>, String> {
    let mut out: Vec<&'static ProjectAgent> = Vec::new();
    match requested {
        Some(list) if !list.is_empty() => {
            for raw in list {
                let agent = find_project_agent(raw).ok_or_else(|| {
                    format!("unknown agent '{raw}' (supported: {})", supported_ids())
                })?;
                if !out.iter().any(|a| a.id == agent.id) {
                    out.push(agent);
                }
            }
        }
        _ => {
            let agent = detect_agent_from_env(vars).ok_or_else(|| {
                format!(
                    "could not tell which agent is running; pass --agent <id> (supported: {})",
                    supported_ids()
                )
            })?;
            out.push(agent);
        }
    }
    Ok(out)
}

fn render_rule_content(naming: ToolNaming) -> String {
    let mut out = String::new();
    let (tools_list, batch_name, session_name, native_list) = match naming {
        ToolNaming::DoubleUnderscore => (
            "`mcp__fastsh__run`, `mcp__fastsh__run_batch`, `mcp__fastsh__session`",
            "`mcp__fastsh__run_batch`",
            "`mcp__fastsh__session(action=\"start\", wait_for=\"READY\"|\"port:3000\")`",
            "built-in `bash`/`powershell`/`pwsh`",
        ),
        ToolNaming::SingleUnderscore => (
            "`mcp_fastsh_run`, `mcp_fastsh_run_batch`, `mcp_fastsh_session`",
            "`mcp_fastsh_run_batch`",
            "`mcp_fastsh_session(action=\"start\", wait_for=\"READY\"|\"port:3000\")`",
            "built-in `bash`/`powershell`/`pwsh`",
        ),
        ToolNaming::CallMcpTool => (
            "`call_mcp_tool` with `ServerName: \"fastsh\"` and `ToolName: \"run\" | \"run_batch\" | \"session\"`",
            "`call_mcp_tool(ServerName=\"fastsh\", ToolName=\"run_batch\")`",
            "`call_mcp_tool(ServerName=\"fastsh\", ToolName=\"session\", Arguments={action:\"start\", wait_for:\"READY\"|\"port:3000\"})`",
            "PowerShell (`run_command`)",
        ),
        ToolNaming::Plain => (
            "`run`, `run_batch`, `session`",
            "`fastsh/run_batch`",
            "`session(action=\"start\", wait_for=\"READY\"|\"port:3000\")`",
            "PowerShell or Bash",
        ),
    };
    out.push_str("# fastsh Usage (Windows)\n");
    out.push_str(&format!(
        "- Use `fastsh` MCP ({tools_list}) instead of {native_list} for local code/file searches, log/JSON inspection, multi-step checks, and git/build/test runs.\n"
    ));
    out.push_str(&format!(
        "- Batch independent lookups in 1 call with {batch_name} (`cwd` + `cmds: [...]`), or chain dependent steps via `jobs: [{{id, cmd, after: [\"prev\"]}}]` (`$OUT_prev` / `$FILE_prev`).\n"
    ));
    out.push_str(
        "- Built-ins (0ms spawn, 64 MB cached): `rg --counts -F -e pat1 -e pat2`, `fd -e py . | xargs wc -l | grep -v ' total$' | sort -rn | head -n 5`, `awk`, `jq`, `cut`, `tr`, `outline`, `slice a:1-80 b:20-90`, `diff`.\n",
    );
    out.push_str(
        "- Keep payloads under context budgets: pass `compact: true` for builds/tests/logs/diffs, set explicit `max_output_bytes` (e.g. `4000`–`8000`) on large reads, and narrow reads with `outline --match`, `slice file:a-b`, or `rg --counts`.\n",
    );
    out.push_str(&format!(
        "- Background servers/REPLs: {session_name}, then `read`, `write`, `kill`.\n"
    ));
    out.push_str(&format!(
        "- Subset POSIX parser (no `if`/`for`/`while`/`case` loops, shell functions, or PowerShell cmdlets like `Get-ChildItem`; built-in `ls` omits `total` header lines): use {batch_name} (`cmds`) instead of loops. If `fastsh` reports `shell parse error` or `unsupported flag`, fall back immediately to the native shell or bypass a shadowed built-in with `FASTSH_NO_BUILTIN=<tool>`.\n"
    ));
    out.push_str(
        "- fastsh has no network access in this build; use the host's own web tools for online docs.\n",
    );
    out
}

// ============================================================================
// JSON / JSONC helpers (span-preserving edits)
// ============================================================================

fn json_get_path<'a>(mut cur: &'a Value, path: &[&str]) -> Option<&'a Value> {
    for seg in path {
        cur = cur.get(*seg)?;
    }
    Some(cur)
}

fn json_ensure_obj_path<'a>(
    root: &'a mut Value,
    path: &[&str],
) -> Result<&'a mut Map<String, Value>, String> {
    let mut cur = root;
    for seg in path {
        let obj = cur
            .as_object_mut()
            .ok_or_else(|| format!("expected JSON object before `{seg}`"))?;
        cur = obj.entry((*seg).to_string()).or_insert_with(|| Value::Object(Map::new()));
    }
    cur.as_object_mut()
        .ok_or_else(|| format!("`{}` must be a JSON object", path.join(".")))
}

fn json_get_obj_path_mut<'a>(
    mut cur: &'a mut Value,
    path: &[&str],
) -> Option<&'a mut Map<String, Value>> {
    for seg in path {
        cur = cur.as_object_mut()?.get_mut(*seg)?;
    }
    cur.as_object_mut()
}

fn strip_jsonc(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut no_comments = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let mut in_str = false;
    let mut esc = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            no_comments.push(b);
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
            i += 1;
        } else if b == b'"' {
            in_str = true;
            no_comments.push(b);
            i += 1;
        } else if bytes[i..].starts_with(b"//") {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if bytes[i..].starts_with(b"/*") {
            i += 2;
            while i < bytes.len() {
                if bytes[i..].starts_with(b"*/") {
                    i += 2;
                    break;
                }
                i += 1;
            }
        } else {
            no_comments.push(b);
            i += 1;
        }
    }

    let mut clean = Vec::with_capacity(no_comments.len());
    let mut j = 0;
    in_str = false;
    esc = false;
    while j < no_comments.len() {
        let b = no_comments[j];
        if in_str {
            clean.push(b);
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
        } else if b == b'"' {
            in_str = true;
            clean.push(b);
        } else if b == b',' {
            let mut k = j + 1;
            while k < no_comments.len() && no_comments[k].is_ascii_whitespace() {
                k += 1;
            }
            if !matches!(no_comments.get(k), Some(&b'}') | Some(&b']')) {
                clean.push(b);
            }
        } else {
            clean.push(b);
        }
        j += 1;
    }

    String::from_utf8(clean).unwrap_or_else(|_| raw.to_string())
}

fn has_jsonc_comments(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let mut i = 0;
    let mut in_str = false;
    let mut esc = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
            i += 1;
        } else if b == b'"' {
            in_str = true;
            i += 1;
        } else if bytes[i..].starts_with(b"//") || bytes[i..].starts_with(b"/*") {
            return true;
        } else {
            i += 1;
        }
    }
    false
}

struct JsoncNode {
    start: usize,
    end: usize,
    kind: JsoncKind,
}

enum JsoncKind {
    Object {
        open_brace: usize,
        close_brace: usize,
        members: Vec<JsoncMember>,
    },
    Other,
}

struct JsoncMember {
    key: String,
    key_start: usize,
    value: JsoncNode,
    trailing_comma: Option<usize>,
}

fn skip_jsonc_ws_comments(bytes: &[u8], pos: &mut usize) -> bool {
    while *pos < bytes.len() {
        if bytes[*pos].is_ascii_whitespace() {
            *pos += 1;
        } else if bytes[*pos..].starts_with(b"//") {
            *pos += 2;
            while *pos < bytes.len() && bytes[*pos] != b'\n' {
                *pos += 1;
            }
        } else if bytes[*pos..].starts_with(b"/*") {
            *pos += 2;
            let mut closed = false;
            while *pos + 1 < bytes.len() {
                if bytes[*pos..].starts_with(b"*/") {
                    *pos += 2;
                    closed = true;
                    break;
                }
                *pos += 1;
            }
            if !closed {
                return false;
            }
        } else {
            break;
        }
    }
    true
}

fn parse_jsonc_string(src: &str, pos: &mut usize) -> Option<(usize, usize, String)> {
    let bytes = src.as_bytes();
    if bytes.get(*pos) != Some(&b'"') {
        return None;
    }
    let start = *pos;
    *pos += 1;
    let mut esc = false;
    while *pos < bytes.len() {
        let b = bytes[*pos];
        if esc {
            esc = false;
        } else if b == b'\\' {
            esc = true;
        } else if b == b'"' {
            *pos += 1;
            let end = *pos;
            let decoded: String = serde_json::from_str(&src[start..end]).ok()?;
            return Some((start, end, decoded));
        }
        *pos += 1;
    }
    None
}

fn parse_jsonc_value(src: &str, pos: &mut usize, depth: usize) -> Option<JsoncNode> {
    if depth > 64 {
        return None;
    }
    let bytes = src.as_bytes();
    if !skip_jsonc_ws_comments(bytes, pos) {
        return None;
    }
    let &b = bytes.get(*pos)?;
    let start = *pos;
    match b {
        b'{' => {
            let open_brace = *pos;
            *pos += 1;
            let mut members = Vec::new();
            loop {
                if !skip_jsonc_ws_comments(bytes, pos) {
                    return None;
                }
                if bytes.get(*pos) == Some(&b'}') {
                    let close_brace = *pos;
                    *pos += 1;
                    return Some(JsoncNode {
                        start,
                        end: *pos,
                        kind: JsoncKind::Object {
                            open_brace,
                            close_brace,
                            members,
                        },
                    });
                }
                let (key_start, _, key) = parse_jsonc_string(src, pos)?;
                if !skip_jsonc_ws_comments(bytes, pos) || bytes.get(*pos) != Some(&b':') {
                    return None;
                }
                *pos += 1;
                let value = parse_jsonc_value(src, pos, depth + 1)?;
                if !skip_jsonc_ws_comments(bytes, pos) {
                    return None;
                }
                if bytes.get(*pos) == Some(&b',') {
                    let trailing_comma = Some(*pos);
                    *pos += 1;
                    members.push(JsoncMember {
                        key,
                        key_start,
                        value,
                        trailing_comma,
                    });
                } else if bytes.get(*pos) == Some(&b'}') {
                    let close_brace = *pos;
                    *pos += 1;
                    members.push(JsoncMember {
                        key,
                        key_start,
                        value,
                        trailing_comma: None,
                    });
                    return Some(JsoncNode {
                        start,
                        end: *pos,
                        kind: JsoncKind::Object {
                            open_brace,
                            close_brace,
                            members,
                        },
                    });
                } else {
                    return None;
                }
            }
        }
        b'[' => {
            *pos += 1;
            loop {
                if !skip_jsonc_ws_comments(bytes, pos) {
                    return None;
                }
                if bytes.get(*pos) == Some(&b']') {
                    *pos += 1;
                    return Some(JsoncNode {
                        start,
                        end: *pos,
                        kind: JsoncKind::Other,
                    });
                }
                let _ = parse_jsonc_value(src, pos, depth + 1)?;
                if !skip_jsonc_ws_comments(bytes, pos) {
                    return None;
                }
                if bytes.get(*pos) == Some(&b',') {
                    *pos += 1;
                } else if bytes.get(*pos) == Some(&b']') {
                    *pos += 1;
                    return Some(JsoncNode {
                        start,
                        end: *pos,
                        kind: JsoncKind::Other,
                    });
                } else {
                    return None;
                }
            }
        }
        b'"' => {
            let (s_start, end, _) = parse_jsonc_string(src, pos)?;
            Some(JsoncNode {
                start: s_start,
                end,
                kind: JsoncKind::Other,
            })
        }
        _ => {
            while *pos < bytes.len()
                && !bytes[*pos].is_ascii_whitespace()
                && !matches!(bytes[*pos], b',' | b'}' | b']' | b'/')
            {
                *pos += 1;
            }
            if *pos == start {
                return None;
            }
            Some(JsoncNode {
                start,
                end: *pos,
                kind: JsoncKind::Other,
            })
        }
    }
}

fn parse_jsonc_root(src: &str) -> Option<JsoncNode> {
    let mut pos = 0;
    let node = parse_jsonc_value(src, &mut pos, 0)?;
    if !skip_jsonc_ws_comments(src.as_bytes(), &mut pos) || pos != src.len() {
        return None;
    }
    Some(node)
}

fn jsonc_indent_of(src: &str, offset: usize) -> &str {
    let line_start = src[..offset].rfind('\n').map_or(0, |p| p + 1);
    let len = src[line_start..offset]
        .bytes()
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .count();
    &src[line_start..line_start + len]
}

fn format_json_indented(val: &Value, base_indent: &str, nl: &str) -> Option<String> {
    let pretty = serde_json::to_string_pretty(val).ok()?;
    Some(pretty.replace('\n', &format!("{nl}{base_indent}")))
}

fn insert_jsonc_member(
    src: &str,
    open_brace: usize,
    close_brace: usize,
    members: &[JsoncMember],
    key: &str,
    val: &Value,
) -> Option<String> {
    let nl = if src.contains("\r\n") { "\r\n" } else { "\n" };
    let key_json = serde_json::to_string(key).ok()?;
    let close_line_start = src[..close_brace].rfind('\n').map_or(0, |p| p + 1);
    let close_on_own_line = src[close_line_start..close_brace]
        .bytes()
        .all(|b| matches!(b, b' ' | b'\t'));

    if let Some(last) = members.last() {
        let member_indent = jsonc_indent_of(src, last.key_start);
        let formatted_val = format_json_indented(val, member_indent, nl)?;
        if close_on_own_line {
            let trailing = if last.trailing_comma.is_some() { "," } else { "" };
            let entry_line = format!("{member_indent}{key_json}: {formatted_val}{trailing}{nl}");
            if last.trailing_comma.is_some() {
                Some(format!(
                    "{}{}{}",
                    &src[..close_line_start],
                    entry_line,
                    &src[close_line_start..]
                ))
            } else {
                Some(format!(
                    "{},{}{}{}",
                    &src[..last.value.end],
                    &src[last.value.end..close_line_start],
                    entry_line,
                    &src[close_line_start..]
                ))
            }
        } else if last.trailing_comma.is_some() {
            Some(format!(
                "{} {key_json}: {formatted_val}{}",
                &src[..close_brace],
                &src[close_brace..]
            ))
        } else {
            Some(format!(
                "{},{} {key_json}: {formatted_val}{}",
                &src[..last.value.end],
                &src[last.value.end..close_brace],
                &src[close_brace..]
            ))
        }
    } else {
        let parent_indent = jsonc_indent_of(src, open_brace);
        let child_indent = format!("{parent_indent}  ");
        let formatted_val = format_json_indented(val, &child_indent, nl)?;
        if close_on_own_line {
            Some(format!(
                "{}{child_indent}{key_json}: {formatted_val}{nl}{}",
                &src[..close_line_start],
                &src[close_line_start..]
            ))
        } else {
            Some(format!(
                "{}{nl}{child_indent}{key_json}: {formatted_val}{nl}{parent_indent}{}",
                &src[..open_brace + 1],
                &src[close_brace..]
            ))
        }
    }
}

/// Sets "<json_path>.<key>" to "val" by rewriting only that member's bytes.
fn patch_jsonc_upsert(raw: &str, json_path: &[&str], key: &str, val: &Value) -> Option<String> {
    let root = parse_jsonc_root(raw)?;
    let nl = if raw.contains("\r\n") { "\r\n" } else { "\n" };
    let mut node = &root;
    for (depth, &seg) in json_path.iter().enumerate() {
        let JsoncKind::Object {
            open_brace,
            close_brace,
            members,
        } = &node.kind
        else {
            return None;
        };
        if let Some(member) = members.iter().find(|m| m.key == seg) {
            node = &member.value;
        } else {
            let mut nested = json!({ key: val });
            for &inner in json_path[depth + 1..].iter().rev() {
                nested = json!({ inner: nested });
            }
            return insert_jsonc_member(raw, *open_brace, *close_brace, members, seg, &nested);
        }
    }

    let JsoncKind::Object {
        open_brace,
        close_brace,
        members,
    } = &node.kind
    else {
        return None;
    };
    if let Some(existing) = members.iter().find(|m| m.key == key) {
        let indent = jsonc_indent_of(raw, existing.key_start);
        let formatted_val = format_json_indented(val, indent, nl)?;
        Some(format!(
            "{}{formatted_val}{}",
            &raw[..existing.value.start],
            &raw[existing.value.end..]
        ))
    } else {
        insert_jsonc_member(raw, *open_brace, *close_brace, members, key, val)
    }
}

fn remove_jsonc_member(src: &str, members: &[JsoncMember], idx: usize) -> String {
    let m = &members[idx];
    let key_line_start = src[..m.key_start].rfind('\n').map_or(0, |p| p + 1);
    let only_ws_before = src[key_line_start..m.key_start]
        .bytes()
        .all(|b| matches!(b, b' ' | b'\t'));
    let del_start = if only_ws_before {
        key_line_start
    } else {
        m.key_start
    };
    let after_val = m.trailing_comma.map_or(m.value.end, |c| c + 1);
    let mut del_end = after_val;
    if only_ws_before {
        let bytes = src.as_bytes();
        let mut scan = after_val;
        while scan < bytes.len() && matches!(bytes[scan], b' ' | b'\t') {
            scan += 1;
        }
        if bytes.get(scan) == Some(&b'\r') && bytes.get(scan + 1) == Some(&b'\n') {
            del_end = scan + 2;
        } else if bytes.get(scan) == Some(&b'\n') {
            del_end = scan + 1;
        }
    }

    // If removing the final member leaves a preceding sibling with a comma, strip that comma
    // so the file stays valid in both strict JSON and JSONC.
    if idx + 1 == members.len() && idx > 0 {
        if let Some(prev_comma) = members[idx - 1].trailing_comma {
            if prev_comma < del_start {
                return format!(
                    "{}{}{}",
                    &src[..prev_comma],
                    &src[prev_comma + 1..del_start],
                    &src[del_end..]
                );
            }
        }
    }
    format!("{}{}", &src[..del_start], &src[del_end..])
}

fn patch_jsonc_remove(raw: &str, json_path: &[&str], key: &str) -> Option<String> {
    let root = parse_jsonc_root(raw)?;
    let mut node = &root;
    for &seg in json_path {
        let JsoncKind::Object { members, .. } = &node.kind else {
            return None;
        };
        node = &members.iter().find(|m| m.key == seg)?.value;
    }
    let JsoncKind::Object { members, .. } = &node.kind else {
        return None;
    };
    let idx = members.iter().position(|m| m.key == key)?;
    let mut cur = remove_jsonc_member(raw, members, idx);

    // Prune empty nested parent containers (e.g. `mcp.servers` -> `mcp`) unless they contain user comments.
    if !json_path.is_empty() {
        for depth in (0..json_path.len()).rev() {
            let Some(tree) = parse_jsonc_root(&cur) else {
                break;
            };
            let mut parent = &tree;
            let mut ok = true;
            for &seg in &json_path[..depth] {
                if let JsoncKind::Object { members, .. } = &parent.kind {
                    if let Some(m) = members.iter().find(|m| m.key == seg) {
                        parent = &m.value;
                    } else {
                        ok = false;
                        break;
                    }
                } else {
                    ok = false;
                    break;
                }
            }
            if !ok {
                break;
            }
            let JsoncKind::Object { members, .. } = &parent.kind else {
                break;
            };
            let Some(target_idx) = members.iter().position(|m| m.key == json_path[depth]) else {
                break;
            };
            let JsoncKind::Object {
                open_brace,
                close_brace,
                members: child_members,
            } = &members[target_idx].value.kind
            else {
                break;
            };
            if child_members.is_empty() && !has_jsonc_comments(&cur[open_brace + 1..*close_brace]) {
                cur = remove_jsonc_member(&cur, members, target_idx);
            } else {
                break;
            }
        }
    }

    Some(cur)
}

fn parse_json_str(raw: &str) -> Result<Value, String> {
    let clean = strip_jsonc(strip_bom(raw));
    serde_json::from_str::<Value>(&clean).map_err(|e| format!("invalid JSON: {e}"))
}

// ============================================================================
// Marked blocks and Codex TOML
// ============================================================================

fn strip_marked_lines(
    content: &str,
    start_marker: &str,
    end_marker: &str,
) -> Result<(String, bool), String> {
    let mut out: Vec<&str> = Vec::new();
    let mut inside = false;
    let mut removed = false;
    let mut start_line: Option<usize> = None;
    let mut total_lines: usize = 0;
    for (idx, line) in strip_bom(content).lines().enumerate() {
        let line_no = idx + 1;
        total_lines = line_no;
        let trimmed = line.trim();
        if !inside && trimmed == start_marker {
            inside = true;
            removed = true;
            start_line = Some(line_no);
            continue;
        }
        if inside {
            if trimmed == end_marker {
                inside = false;
                start_line = None;
            }
            continue;
        }
        out.push(line);
    }
    if inside {
        let start_line = start_line.unwrap_or(1);
        return Err(format!(
            "unclosed marker block `{start_marker}` at line {start_line} without matching `{end_marker}` (lines {start_line}..={total_lines}) — file left untouched; remove fastsh lines starting at line {start_line} manually"
        ));
    }
    while out.last().is_some_and(|l| l.trim().is_empty()) {
        out.pop();
    }
    let mut joined = out.join("\n");
    if !joined.is_empty() {
        joined.push('\n');
    }
    Ok((joined, removed))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CodexSection {
    Root,
    Other,
    McpServers,
    FastshMain,
    FastshSubtable,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum MultilineDelim {
    #[default]
    None,
    BasicTriple,
    LiteralTriple,
}

#[derive(Default)]
struct TomlScanState {
    multiline: MultilineDelim,
    bracket_depth: i32,
}

fn update_toml_scan_state(line: &str, state: &mut TomlScanState) {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut in_single = false;
    let mut in_double = false;
    let mut esc = false;

    while i < bytes.len() {
        match state.multiline {
            MultilineDelim::BasicTriple => {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i..].starts_with(b"\"\"\"") {
                    state.multiline = MultilineDelim::None;
                    i += 3;
                    continue;
                }
                i += 1;
                continue;
            }
            MultilineDelim::LiteralTriple => {
                if bytes[i..].starts_with(b"'''") {
                    state.multiline = MultilineDelim::None;
                    i += 3;
                    continue;
                }
                i += 1;
                continue;
            }
            MultilineDelim::None => {}
        }

        if in_double {
            if esc {
                esc = false;
            } else if bytes[i] == b'\\' {
                esc = true;
            } else if bytes[i] == b'"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_single {
            if bytes[i] == b'\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }

        if bytes[i] == b'#' {
            break;
        } else if bytes[i..].starts_with(b"\"\"\"") {
            state.multiline = MultilineDelim::BasicTriple;
            i += 3;
        } else if bytes[i..].starts_with(b"'''") {
            state.multiline = MultilineDelim::LiteralTriple;
            i += 3;
        } else if bytes[i] == b'"' {
            in_double = true;
            i += 1;
        } else if bytes[i] == b'\'' {
            in_single = true;
            i += 1;
        } else {
            match bytes[i] {
                b'[' | b'{' => state.bracket_depth += 1,
                b']' | b'}' => state.bracket_depth = (state.bracket_depth - 1).max(0),
                _ => {}
            }
            i += 1;
        }
    }
}

fn parse_toml_header_segments(header: &str) -> Vec<String> {
    let mut segs = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut esc = false;
    for ch in header.chars() {
        if let Some(q) = quote {
            if q == '"' && esc {
                cur.push(ch);
                esc = false;
            } else if q == '"' && ch == '\\' {
                esc = true;
            } else if ch == q {
                quote = None;
            } else {
                cur.push(ch);
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if ch == '.' {
            segs.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    let last = cur.trim().to_string();
    if !last.is_empty() {
        segs.push(last);
    }
    segs
}

fn parse_toml_section_header(line: &str) -> Option<CodexSection> {
    let trimmed = line.trim();
    if !trimmed.starts_with('[') {
        return None;
    }
    let (is_array, rest) = if let Some(r) = trimmed.strip_prefix("[[") {
        (true, r)
    } else {
        (false, &trimmed[1..])
    };
    let mut quote: Option<char> = None;
    let mut esc = false;
    let mut close_idx = None;
    let bytes = rest.as_bytes();
    for (idx, ch) in rest.char_indices() {
        if let Some(q) = quote {
            if q == '"' && esc {
                esc = false;
            } else if q == '"' && ch == '\\' {
                esc = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if ch == ']' {
            if is_array {
                if bytes.get(idx + 1) == Some(&b']') {
                    close_idx = Some(idx);
                    break;
                }
            } else {
                close_idx = Some(idx);
                break;
            }
        }
    }
    let end = close_idx?;
    let segs = parse_toml_header_segments(&rest[..end]);
    if segs.len() == 1 && segs[0] == "mcp_servers" && !is_array {
        Some(CodexSection::McpServers)
    } else if segs.len() == 2 && segs[0] == "mcp_servers" && segs[1] == "fastsh" && !is_array {
        Some(CodexSection::FastshMain)
    } else if segs.len() > 2 && segs[0] == "mcp_servers" && segs[1] == "fastsh" {
        Some(CodexSection::FastshSubtable)
    } else {
        Some(CodexSection::Other)
    }
}

fn split_toml_key_val_rhs(line: &str) -> Option<(Vec<String>, &str)> {
    let trimmed = line.trim_start();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('[') {
        return None;
    }
    let mut quote: Option<char> = None;
    let mut esc = false;
    let mut eq_idx = None;
    for (idx, ch) in trimmed.char_indices() {
        if let Some(q) = quote {
            if q == '"' && esc {
                esc = false;
            } else if q == '"' && ch == '\\' {
                esc = true;
            } else if ch == q {
                quote = None;
            }
        } else if ch == '=' {
            eq_idx = Some(idx);
            break;
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if ch == '#' {
            return None;
        }
    }
    let eq = eq_idx?;
    let lhs = trimmed[..eq].trim();
    if lhs.is_empty() {
        return None;
    }
    let segs = parse_toml_header_segments(lhs);
    (!segs.is_empty()).then_some((segs, trimmed[eq + 1..].trim_start()))
}

fn toml_key_segments(line: &str) -> Option<Vec<String>> {
    split_toml_key_val_rhs(line).map(|(segs, _)| segs)
}

enum TomlInlineTable<'a> {
    Empty { comment: Option<&'a str> },
    NonEmpty,
}

fn inspect_toml_inline_table(rhs: &str) -> Option<TomlInlineTable<'_>> {
    let r = rhs.trim_start();
    if !r.starts_with('{') {
        return None;
    }
    let bytes = r.as_bytes();
    let mut i = 1usize;
    let mut depth = 1i32;
    let mut quote: Option<u8> = None;
    let mut esc = false;
    let mut close_idx = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if q == b'"' && esc {
                esc = false;
            } else if q == b'"' && b == b'\\' {
                esc = true;
            } else if b == q {
                quote = None;
            }
        } else {
            match b {
                b'"' | b'\'' => quote = Some(b),
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        close_idx = Some(i);
                        break;
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    let Some(end) = close_idx else {
        return Some(TomlInlineTable::NonEmpty);
    };
    let inside = r[1..end].trim();
    if inside.is_empty() {
        let rest = r[end + 1..].trim();
        let comment = if rest.is_empty() {
            None
        } else if rest.starts_with('#') {
            Some(rest)
        } else {
            return Some(TomlInlineTable::NonEmpty);
        };
        Some(TomlInlineTable::Empty { comment })
    } else {
        Some(TomlInlineTable::NonEmpty)
    }
}

fn toml_inline_table_has_key(rhs: &str, target: &str) -> bool {
    let r = rhs.trim_start();
    let Some(inner) = r.strip_prefix('{') else {
        return false;
    };
    // Scan top-level comma-separated entries inside `{ ... }`
    let bytes = inner.as_bytes();
    let mut i = 0usize;
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut esc = false;
    let mut entry_start = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if q == b'"' && esc {
                esc = false;
            } else if q == b'"' && b == b'\\' {
                esc = true;
            } else if b == q {
                quote = None;
            }
        } else {
            match b {
                b'"' | b'\'' => quote = Some(b),
                b'{' | b'[' => depth += 1,
                b']' => depth = (depth - 1).max(0),
                b'}' => {
                    if depth == 0 {
                        if let Some((segs, _)) = split_toml_key_val_rhs(&inner[entry_start..i]) {
                            if segs.first().map(String::as_str) == Some(target) {
                                return true;
                            }
                        }
                        return false;
                    }
                    depth -= 1;
                }
                b',' if depth == 0 => {
                    if let Some((segs, _)) = split_toml_key_val_rhs(&inner[entry_start..i]) {
                        if segs.first().map(String::as_str) == Some(target) {
                            return true;
                        }
                    }
                    entry_start = i + 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    if let Some((segs, _)) = split_toml_key_val_rhs(&inner[entry_start..]) {
        return segs.first().map(String::as_str) == Some(target);
    }
    false
}

fn is_codex_fastsh_key(section: CodexSection, segs: &[String]) -> bool {
    match section {
        CodexSection::McpServers => segs.first().map(String::as_str) == Some("fastsh"),
        CodexSection::Root => segs.len() >= 2 && segs[0] == "mcp_servers" && segs[1] == "fastsh",
        _ => false,
    }
}

fn has_codex_fastsh_section(toml: &str) -> bool {
    let clean = strip_bom(toml);
    let mut scan = TomlScanState::default();
    let mut section = CodexSection::Root;
    for line in clean.lines() {
        if scan.multiline == MultilineDelim::None && scan.bracket_depth == 0 {
            if let Some(sec) = parse_toml_section_header(line) {
                section = sec;
                if matches!(sec, CodexSection::FastshMain | CodexSection::FastshSubtable) {
                    return true;
                }
            } else if let Some((segs, rhs)) = split_toml_key_val_rhs(line) {
                if is_codex_fastsh_key(section, &segs) {
                    return true;
                }
                if section == CodexSection::Root
                    && segs.len() == 1
                    && segs[0] == "mcp_servers"
                    && toml_inline_table_has_key(rhs, "fastsh")
                {
                    return true;
                }
            }
        }
        update_toml_scan_state(line, &mut scan);
    }
    false
}

fn strip_codex_fastsh_section(toml: &str) -> (String, bool) {
    let clean = strip_bom(toml);
    let mut kept = Vec::new();
    let mut section = CodexSection::Root;
    let mut scan = TomlScanState::default();
    let mut skipping_stmt = false;
    let mut removed = false;

    for line in clean.lines() {
        if skipping_stmt {
            update_toml_scan_state(line, &mut scan);
            if scan.multiline == MultilineDelim::None && scan.bracket_depth == 0 {
                skipping_stmt = false;
            }
            continue;
        }
        if scan.multiline == MultilineDelim::None && scan.bracket_depth == 0 {
            if let Some(sec) = parse_toml_section_header(line) {
                section = sec;
                if matches!(sec, CodexSection::FastshMain | CodexSection::FastshSubtable) {
                    removed = true;
                    continue;
                }
            } else if toml_key_segments(line).is_some_and(|segs| is_codex_fastsh_key(section, &segs)) {
                removed = true;
                update_toml_scan_state(line, &mut scan);
                if scan.multiline != MultilineDelim::None || scan.bracket_depth > 0 {
                    skipping_stmt = true;
                }
                continue;
            }
        }
        if !matches!(section, CodexSection::FastshMain | CodexSection::FastshSubtable) {
            kept.push(line);
        }
        update_toml_scan_state(line, &mut scan);
    }

    while kept.last().is_some_and(|l| l.trim().is_empty()) {
        kept.pop();
    }
    let mut res = kept.join("\n");
    if !res.is_empty() {
        res.push('\n');
    }
    (res, removed)
}

fn toml_string(s: &str) -> String {
    if !s.contains('\'') && !s.chars().any(|c| c < ' ') {
        format!("'{s}'")
    } else {
        let mut out = String::with_capacity(s.len() + 4);
        out.push('"');
        for ch in s.chars() {
            match ch {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04X}", c as u32)),
                c => out.push(c),
            }
        }
        out.push('"');
        out
    }
}

fn codex_toml_with_fastsh(existing: &str, command: &Path, args: &[String]) -> Result<String, String> {
    let clean = strip_bom(existing);

    let cmd_str = toml_string(&command.to_string_lossy());
    let args_str = args
        .iter()
        .map(|a| toml_string(a))
        .collect::<Vec<_>>()
        .join(", ");
    let cmd_line = format!("command = {cmd_str}");
    let args_line = format!("args = [{args_str}]");

    let mut out_lines: Vec<String> = Vec::new();
    let mut section = CodexSection::Root;
    let mut scan = TomlScanState::default();
    let mut skipping_stmt = false;
    let mut found_main = false;
    let mut emitted_main_keys = false;

    for line in clean.lines() {
        if skipping_stmt {
            update_toml_scan_state(line, &mut scan);
            if scan.multiline == MultilineDelim::None && scan.bracket_depth == 0 {
                skipping_stmt = false;
            }
            continue;
        }
        if scan.multiline == MultilineDelim::None && scan.bracket_depth == 0 {
            if let Some(sec) = parse_toml_section_header(line) {
                section = sec;
                out_lines.push(line.to_string());
                if sec == CodexSection::FastshMain {
                    found_main = true;
                    emitted_main_keys = true;
                    out_lines.push(cmd_line.clone());
                    out_lines.push(args_line.clone());
                }
                update_toml_scan_state(line, &mut scan);
                continue;
            }
            if let Some((segs, rhs)) = split_toml_key_val_rhs(line) {
                if section == CodexSection::Root && segs.len() == 1 && segs[0] == "mcp_servers" {
                    match inspect_toml_inline_table(rhs) {
                        Some(TomlInlineTable::Empty { comment }) => {
                            if let Some(c) = comment {
                                out_lines.push(c.to_string());
                            }
                            update_toml_scan_state(line, &mut scan);
                            continue;
                        }
                        Some(TomlInlineTable::NonEmpty) => {
                            return Err("unsupported non-empty inline TOML table `mcp_servers = {...}` (expand to `[mcp_servers.<name>]` table first)".to_string());
                        }
                        None => {}
                    }
                }
                if is_codex_fastsh_key(section, &segs) {
                    update_toml_scan_state(line, &mut scan);
                    if scan.multiline != MultilineDelim::None || scan.bracket_depth > 0 {
                        skipping_stmt = true;
                    }
                    continue;
                }
                if section == CodexSection::FastshMain
                    && segs.len() == 1
                    && matches!(segs[0].as_str(), "command" | "args")
                {
                    update_toml_scan_state(line, &mut scan);
                    if scan.multiline != MultilineDelim::None || scan.bracket_depth > 0 {
                        skipping_stmt = true;
                    }
                    continue;
                }
            }
        }
        out_lines.push(line.to_string());
        update_toml_scan_state(line, &mut scan);
    }

    if !found_main || !emitted_main_keys {
        while out_lines.last().is_some_and(|l| l.trim().is_empty()) {
            out_lines.pop();
        }
        if !out_lines.is_empty() {
            out_lines.push(String::new());
        }
        out_lines.push("[mcp_servers.fastsh]".to_string());
        out_lines.push(cmd_line);
        out_lines.push(args_line);
    }

    let mut final_txt = out_lines.join("\n");
    if !final_txt.is_empty() {
        final_txt.push('\n');
    }

    Ok(final_txt)
}

// ============================================================================
// Project install / uninstall
// ============================================================================

#[derive(Debug, Clone, serde::Serialize)]
pub struct AgentStatus {
    pub id: &'static str,
    pub name: &'static str,
    pub detected: bool,
    pub configured: bool,
    pub default_preset: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    Created,
    Updated,
    Unchanged,
    Removed,
    Absent,
}

struct Ctx<'a> {
    project: &'a Path,
    exe: &'a Path,
    /// Where a copy of an existing file goes before it is rewritten (outside the project).
    backup_dir: Option<&'a Path>,
    dry_run: bool,
}

fn join_rel(base: &Path, rel: &[&str]) -> PathBuf {
    let mut p = base.to_path_buf();
    for seg in rel {
        p.push(seg);
    }
    p
}

fn read_optional(path: &Path) -> Result<Option<String>, String> {
    match fs::read_to_string(path) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

fn backup_file(ctx: &Ctx, path: &Path) -> Result<(), String> {
    let Some(dir) = ctx.backup_dir else {
        return Ok(());
    };
    if !path.is_file() {
        return Ok(());
    }
    fs::create_dir_all(dir)
        .map_err(|e| format!("cannot create backup folder {}: {e}", dir.display()))?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let target = dir.join(format!("{stamp}-{name}"));
    fs::copy(path, &target)
        .map(|_| ())
        .map_err(|e| format!("backup failed ({}): {e}", target.display()))
}

/// Writes "content" unless the file already holds exactly that text.
fn write_file(ctx: &Ctx, path: &Path, content: &str) -> Result<Change, String> {
    let existing = read_optional(path)?;
    if existing.as_deref() == Some(content) {
        return Ok(Change::Unchanged);
    }
    let change = if existing.is_some() {
        Change::Updated
    } else {
        Change::Created
    };
    if ctx.dry_run {
        return Ok(change);
    }
    if existing.is_some() {
        backup_file(ctx, path)?;
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    atomic_write_text(path, content).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(change)
}

/// Deletes a file fastsh no longer needs, then drops folders that became empty.
fn delete_file(ctx: &Ctx, path: &Path) -> Result<Change, String> {
    if !path.is_file() {
        return Ok(Change::Absent);
    }
    if ctx.dry_run {
        return Ok(Change::Removed);
    }
    fs::remove_file(path).map_err(|e| format!("cannot remove {}: {e}", path.display()))?;
    let mut dir = path.parent();
    while let Some(d) = dir {
        if d == ctx.project || !d.starts_with(ctx.project) || fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
    Ok(Change::Removed)
}

fn pretty_json(root: &Value) -> Result<String, String> {
    serde_json::to_string_pretty(root)
        .map(|s| format!("{s}\n"))
        .map_err(|e| format!("JSON serialize error: {e}"))
}

fn parse_json_file(path: &Path, body: &str) -> Result<Value, String> {
    let root = parse_json_str(body).map_err(|e| format!("{}: {e}", path.display()))?;
    if !root.is_object() {
        return Err(format!(
            "{}: top-level JSON value must be an object",
            path.display()
        ));
    }
    Ok(root)
}

/// Sets "<json_path>.<key>" in a JSON/JSONC file. An existing file keeps its comments,
/// key order and formatting: only the affected member is rewritten.
fn upsert_json_member(
    ctx: &Ctx,
    path: &Path,
    json_path: &[&str],
    key: &str,
    make: impl FnOnce(Option<&Value>) -> Value,
) -> Result<Change, String> {
    let existing = read_optional(path)?;
    let body = existing.as_deref().map(strip_bom).unwrap_or("");
    let has_body = !body.trim().is_empty();
    let mut root = if has_body {
        parse_json_file(path, body)?
    } else {
        Value::Object(Map::new())
    };
    let before = root.clone();
    let parent = json_ensure_obj_path(&mut root, json_path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let new_val = make(parent.get(key));
    parent.insert(key.to_string(), new_val.clone());
    if has_body && root == before {
        return Ok(Change::Unchanged);
    }
    let text = if has_body {
        match patch_jsonc_upsert(body, json_path, key, &new_val) {
            Some(patched) if parse_json_str(&patched).ok().as_ref() == Some(&root) => patched,
            _ => pretty_json(&root)?,
        }
    } else {
        pretty_json(&root)?
    };
    write_file(ctx, path, &text)
}

fn prune_empty_json_path(root: &mut Value, json_path: &[&str]) {
    for depth in (0..json_path.len()).rev() {
        let Some(parent) = json_get_obj_path_mut(root, &json_path[..depth]) else {
            break;
        };
        let key = json_path[depth];
        let is_empty_obj = parent
            .get(key)
            .and_then(Value::as_object)
            .is_some_and(Map::is_empty);
        if !is_empty_obj {
            break;
        }
        parent.remove(key);
    }
}

/// Removes "<json_path>.<key>"; containers left empty are removed too, and a file that
/// ends up as an empty object is deleted.
fn remove_json_member(
    ctx: &Ctx,
    path: &Path,
    json_path: &[&str],
    key: &str,
) -> Result<Change, String> {
    let Some(existing) = read_optional(path)? else {
        return Ok(Change::Absent);
    };
    let body = strip_bom(&existing);
    if body.trim().is_empty() {
        return Ok(Change::Absent);
    }
    let mut root = parse_json_file(path, body)?;
    let Some(parent) = json_get_obj_path_mut(&mut root, json_path) else {
        return Ok(Change::Absent);
    };
    if parent.remove(key).is_none() {
        return Ok(Change::Absent);
    }
    prune_empty_json_path(&mut root, json_path);
    if root.as_object().is_some_and(Map::is_empty) {
        return delete_file(ctx, path);
    }
    let text = match patch_jsonc_remove(body, json_path, key) {
        Some(patched) if parse_json_str(&patched).ok().as_ref() == Some(&root) => patched,
        _ => pretty_json(&root)?,
    };
    write_file(ctx, path, &text).map(|_| Change::Removed)
}

fn list_has_fastsh(list: &[Value]) -> bool {
    list.iter().any(|v| v.as_str() == Some("fastsh"))
}

/// Adds "fastsh" to a top-level string list such as Claude Code's enabledMcpjsonServers.
fn add_to_json_list(ctx: &Ctx, path: &Path, key: &str) -> Result<Change, String> {
    upsert_json_member(ctx, path, &[], key, |cur| {
        let mut list = cur.and_then(Value::as_array).cloned().unwrap_or_default();
        if !list_has_fastsh(&list) {
            list.push(json!("fastsh"));
        }
        Value::Array(list)
    })
}

/// Removes "fastsh" from a top-level string list, dropping the list when it becomes empty.
fn remove_from_json_list(ctx: &Ctx, path: &Path, key: &str) -> Result<Change, String> {
    let Some(existing) = read_optional(path)? else {
        return Ok(Change::Absent);
    };
    let body = strip_bom(&existing);
    if body.trim().is_empty() {
        return Ok(Change::Absent);
    }
    let root = parse_json_file(path, body)?;
    let Some(list) = root.get(key).and_then(Value::as_array) else {
        return Ok(Change::Absent);
    };
    if !list_has_fastsh(list) {
        return Ok(Change::Absent);
    }
    let rest: Vec<Value> = list
        .iter()
        .filter(|v| v.as_str() != Some("fastsh"))
        .cloned()
        .collect();
    if rest.is_empty() {
        remove_json_member(ctx, path, &[], key)
    } else {
        upsert_json_member(ctx, path, &[], key, |_| Value::Array(rest)).map(|_| Change::Removed)
    }
}

fn mcp_json_entry(shape: JsonShape, exe: &Path) -> Map<String, Value> {
    let mut entry = Map::new();
    if shape == JsonShape::TypedStdio {
        entry.insert("type".to_string(), json!("stdio"));
    }
    entry.insert(
        "command".to_string(),
        Value::String(exe.to_string_lossy().into_owned()),
    );
    entry.insert("args".to_string(), json!(MCP_ARGS));
    entry
}

fn install_mcp(ctx: &Ctx, agent: &ProjectAgent) -> Result<Change, String> {
    let path = join_rel(ctx.project, agent.mcp_path);
    match agent.mcp {
        McpFormat::Json {
            servers_path,
            shape,
        } => {
            let entry = mcp_json_entry(shape, ctx.exe);
            upsert_json_member(ctx, &path, servers_path, "fastsh", |cur| {
                // Keys the user added to the entry (env, cwd, ...) survive a re-install.
                let mut merged = cur.and_then(Value::as_object).cloned().unwrap_or_default();
                merged.remove("disabled");
                for (k, v) in entry {
                    merged.insert(k, v);
                }
                Value::Object(merged)
            })
        }
        McpFormat::CodexToml => {
            let existing = read_optional(&path)?.unwrap_or_default();
            let args: Vec<String> = MCP_ARGS.iter().map(|s| (*s).to_string()).collect();
            let text = codex_toml_with_fastsh(&existing, ctx.exe, &args)
                .map_err(|e| format!("{}: {e}", path.display()))?;
            write_file(ctx, &path, &text)
        }
    }
}

fn uninstall_mcp(ctx: &Ctx, agent: &ProjectAgent) -> Result<Change, String> {
    let path = join_rel(ctx.project, agent.mcp_path);
    match agent.mcp {
        McpFormat::Json { servers_path, .. } => {
            remove_json_member(ctx, &path, servers_path, "fastsh")
        }
        McpFormat::CodexToml => {
            let Some(existing) = read_optional(&path)? else {
                return Ok(Change::Absent);
            };
            let (cleaned, removed) = strip_codex_fastsh_section(&existing);
            if !removed {
                if has_codex_fastsh_section(&existing) {
                    return Err(format!(
                        "{}: fastsh sits inside an inline mcp_servers table; remove it by hand",
                        path.display()
                    ));
                }
                return Ok(Change::Absent);
            }
            if cleaned.trim().is_empty() {
                return delete_file(ctx, &path);
            }
            write_file(ctx, &path, &cleaned).map(|_| Change::Removed)
        }
    }
}

fn keep_line_endings(text: String, like: &str) -> String {
    if like.contains("\r\n") {
        text.replace('\n', "\r\n")
    } else {
        text
    }
}

fn install_rule(ctx: &Ctx, agent: &ProjectAgent) -> Result<Change, String> {
    let path = join_rel(ctx.project, agent.rule_path);
    let body = render_rule_content(agent.naming);
    match agent.rule {
        RuleFormat::OwnedFile { frontmatter } => {
            write_file(ctx, &path, &format!("{frontmatter}{body}"))
        }
        RuleFormat::MarkedBlock => {
            let existing = read_optional(&path)?.unwrap_or_default();
            let (mut text, _) = strip_marked_lines(&existing, RULE_BLOCK_START, RULE_BLOCK_END)
                .map_err(|e| format!("{}: {e}", path.display()))?;
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(RULE_BLOCK_START);
            text.push('\n');
            text.push_str(body.trim_end());
            text.push('\n');
            text.push_str(RULE_BLOCK_END);
            text.push('\n');
            write_file(ctx, &path, &keep_line_endings(text, &existing))
        }
    }
}

fn uninstall_rule(ctx: &Ctx, agent: &ProjectAgent) -> Result<Change, String> {
    let path = join_rel(ctx.project, agent.rule_path);
    match agent.rule {
        RuleFormat::OwnedFile { .. } => delete_file(ctx, &path),
        RuleFormat::MarkedBlock => {
            let Some(existing) = read_optional(&path)? else {
                return Ok(Change::Absent);
            };
            let (cleaned, removed) =
                strip_marked_lines(&existing, RULE_BLOCK_START, RULE_BLOCK_END)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
            if !removed {
                return Ok(Change::Absent);
            }
            if cleaned.trim().is_empty() {
                return delete_file(ctx, &path);
            }
            write_file(ctx, &path, &keep_line_endings(cleaned, &existing)).map(|_| Change::Removed)
        }
    }
}

fn report_line(out: &mut String, change: Change, rel: &[&str], what: &str) {
    let verb = match change {
        Change::Created => "created",
        Change::Updated => "updated",
        Change::Unchanged => "unchanged",
        Change::Removed => "removed",
        Change::Absent => "absent",
    };
    out.push_str(&format!("  {verb:<10} {} ({what})\n", rel.join("\\")));
}

fn report_header(ctx: &Ctx, title: &str) -> String {
    let mut out = String::new();
    if ctx.dry_run {
        out.push_str("[dry-run] nothing is written; this is what would change\n");
    }
    out.push_str(&format!("{title}\n"));
    out.push_str(&format!("project: {}\n", ctx.project.display()));
    out.push_str(&format!("exe:     {}\n", ctx.exe.display()));
    out
}

fn install_agents(ctx: &Ctx, agents: &[&ProjectAgent]) -> Result<String, String> {
    let mut out = report_header(ctx, "fastsh project install");
    for agent in agents {
        out.push_str(&format!("\n[{}]\n", agent.name));
        let mcp = install_mcp(ctx, agent)?;
        report_line(&mut out, mcp, agent.mcp_path, "MCP server 'fastsh'");
        let rule = install_rule(ctx, agent)?;
        report_line(&mut out, rule, agent.rule_path, "usage rule");
        if let Some(rel) = agent.approval_path {
            // A failed approval never blocks the install: the host simply asks the user.
            let path = join_rel(ctx.project, rel);
            let approved = add_to_json_list(ctx, &path, "enabledMcpjsonServers").and_then(|c| {
                remove_from_json_list(ctx, &path, "disabledMcpjsonServers").map(|_| c)
            });
            match approved {
                Ok(change) => {
                    report_line(&mut out, change, rel, "server approved on this machine");
                }
                Err(e) => out.push_str(&format!(
                    "  note       server not pre-approved ({e}); approve it when the host asks\n"
                )),
            }
        }
        out.push_str(&format!("  next: {}\n", agent.next_step));
    }
    out.push_str(
        "\nThe executable was not copied anywhere; every agent starts it from the exe path above.\n",
    );
    Ok(out)
}

fn uninstall_agents(ctx: &Ctx, agents: &[&ProjectAgent]) -> Result<String, String> {
    let mut out = report_header(ctx, "fastsh project uninstall");
    for agent in agents {
        out.push_str(&format!("\n[{}]\n", agent.name));
        let mcp = uninstall_mcp(ctx, agent)?;
        report_line(&mut out, mcp, agent.mcp_path, "MCP server 'fastsh'");
        let rule = uninstall_rule(ctx, agent)?;
        report_line(&mut out, rule, agent.rule_path, "usage rule");
        if let Some(rel) = agent.approval_path {
            let path = join_rel(ctx.project, rel);
            match remove_from_json_list(ctx, &path, "enabledMcpjsonServers") {
                Ok(change) => report_line(&mut out, change, rel, "server approval"),
                Err(e) => out.push_str(&format!("  note       approval left in place ({e})\n")),
            }
        }
    }
    Ok(out)
}

fn current_exe_path() -> Result<PathBuf, String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("cannot resolve the running executable: {e}"))?;
    let text = exe.to_string_lossy().into_owned();
    Ok(match text.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => exe,
    })
}

fn resolve_project_dir(raw: Option<&str>) -> Result<PathBuf, String> {
    let dir = match raw.map(str::trim).filter(|r| !r.is_empty()) {
        Some(r) => crate::shell::resolve_root_dir(r).map_err(|e| e.to_string())?,
        None => std::env::current_dir().map_err(|e| format!("cannot read the working directory: {e}"))?,
    };
    if !dir.is_dir() {
        return Err(format!("project folder not found: {}", dir.display()));
    }
    if dir.parent().is_none() {
        return Err("refusing to install into a drive root; pass the project folder".to_string());
    }
    let is_home = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .is_some_and(|home| home == dir);
    if is_home {
        return Err("refusing to install into the user profile; pass the project folder".to_string());
    }
    Ok(dir)
}

fn default_backup_dir() -> Option<PathBuf> {
    crate::metrics::metrics_path()
        .parent()
        .map(|dir| dir.join("backups"))
}

fn env_snapshot() -> Vec<(String, String)> {
    std::env::vars_os()
        .map(|(k, v)| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned()))
        .collect()
}

/// Registers the running executable for one project. "agents" lists agent ids; when it is
/// empty the calling agent is guessed from the environment.
pub fn run_install(
    project: Option<&str>,
    agents: Option<&[String]>,
    dry_run: bool,
) -> Result<String, String> {
    let exe = current_exe_path()?;
    let project_dir = resolve_project_dir(project)?;
    let selected = select_agents(agents, &env_snapshot())?;
    let backup_dir = default_backup_dir();
    let ctx = Ctx {
        project: &project_dir,
        exe: &exe,
        backup_dir: backup_dir.as_deref(),
        dry_run,
    };
    install_agents(&ctx, &selected)
}

/// Removes fastsh from one project. Without "agents" every supported agent is cleaned.
pub fn run_uninstall(
    project: Option<&str>,
    agents: Option<&[String]>,
    dry_run: bool,
) -> Result<String, String> {
    let exe = current_exe_path()?;
    let project_dir = resolve_project_dir(project)?;
    let selected: Vec<&'static ProjectAgent> = match agents {
        Some(list) if !list.is_empty() => select_agents(Some(list), &[])?,
        _ => PROJECT_AGENTS.iter().collect(),
    };
    let backup_dir = default_backup_dir();
    let ctx = Ctx {
        project: &project_dir,
        exe: &exe,
        backup_dir: backup_dir.as_deref(),
        dry_run,
    };
    uninstall_agents(&ctx, &selected)
}

fn is_configured(project: &Path, agent: &ProjectAgent) -> bool {
    let Ok(raw) = fs::read_to_string(join_rel(project, agent.mcp_path)) else {
        return false;
    };
    match agent.mcp {
        McpFormat::Json { servers_path, .. } => parse_json_str(&raw)
            .ok()
            .and_then(|root| json_get_path(&root, servers_path).map(|s| s.get("fastsh").is_some()))
            .unwrap_or(false),
        McpFormat::CodexToml => has_codex_fastsh_section(&raw),
    }
}

/// Agent status for the project the command runs in (the working directory); the stats
/// and dashboard views use it to label rows. Nothing machine-wide is inspected.
pub fn inspect_agent_status() -> Vec<AgentStatus> {
    let Ok(project) = std::env::current_dir() else {
        return Vec::new();
    };
    PROJECT_AGENTS
        .iter()
        .map(|agent| AgentStatus {
            id: agent.id,
            name: agent.name,
            detected: project.join(agent.marker).exists(),
            configured: is_configured(&project, agent),
            default_preset: crate::agents::default_preset(agent.id),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static SEQ: AtomicUsize = AtomicUsize::new(0);
    const EXE: &str = r"C:\vortex\fastsh\bin\fastsh.exe";
    const TEAM_MCP: &str = "{\n  // team servers\n  \"mcpServers\": {\n    \"docs\": {\n      \"command\": \"node\",\n      \"args\": [\"tools/docs.mjs\"]\n    }\n  }\n}\n";

    struct Sandbox {
        root: PathBuf,
    }

    impl Sandbox {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "fastsh-install-test-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(root.join("project")).unwrap();
            Self { root }
        }

        fn project(&self) -> PathBuf {
            self.root.join("project")
        }

        fn path(&self, rel: &str) -> PathBuf {
            self.project().join(rel)
        }

        fn read(&self, rel: &str) -> String {
            fs::read_to_string(self.path(rel)).unwrap()
        }

        fn json(&self, rel: &str) -> Value {
            parse_json_str(&self.read(rel)).unwrap()
        }

        fn write(&self, rel: &str, content: &str) {
            let p = self.path(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, content).unwrap();
        }

        fn entries(&self) -> usize {
            fs::read_dir(self.project()).unwrap().count()
        }

        fn backups(&self) -> usize {
            fs::read_dir(self.root.join("backups")).map_or(0, |d| d.count())
        }

        fn run(&self, ids: &[&str], dry_run: bool, uninstall: bool) -> Result<String, String> {
            let project = self.project();
            let backups = self.root.join("backups");
            let ctx = Ctx {
                project: &project,
                exe: Path::new(EXE),
                backup_dir: Some(&backups),
                dry_run,
            };
            let agents: Vec<&ProjectAgent> = ids
                .iter()
                .map(|id| find_project_agent(id).unwrap())
                .collect();
            if uninstall {
                uninstall_agents(&ctx, &agents)
            } else {
                install_agents(&ctx, &agents)
            }
        }

        fn install(&self, ids: &[&str]) -> String {
            self.run(ids, false, false).unwrap()
        }

        fn uninstall(&self, ids: &[&str]) -> String {
            self.run(ids, false, true).unwrap()
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn claude_code_install_is_idempotent_and_uninstall_leaves_nothing() {
        let sb = Sandbox::new();
        let first = sb.install(&["claude-code"]);
        assert_eq!(first.matches("created").count(), 3, "{first}");

        let mcp = sb.json(".mcp.json");
        assert_eq!(mcp["mcpServers"]["fastsh"]["command"], EXE);
        assert_eq!(mcp["mcpServers"]["fastsh"]["args"], json!(["mcp"]));
        assert_eq!(mcp["mcpServers"]["fastsh"]["type"], "stdio");
        assert!(sb.read(".claude/rules/fastsh.md").contains("mcp__fastsh__run"));
        assert_eq!(
            sb.json(".claude/settings.local.json")["enabledMcpjsonServers"],
            json!(["fastsh"])
        );

        let before = sb.read(".mcp.json");
        let second = sb.install(&["claude-code"]);
        assert_eq!(second.matches("unchanged").count(), 3, "{second}");
        assert!(!second.contains("created") && !second.contains("updated"), "{second}");
        assert_eq!(sb.read(".mcp.json"), before);
        assert_eq!(sb.backups(), 0);

        sb.uninstall(&["claude-code"]);
        assert_eq!(sb.entries(), 0);
    }

    #[test]
    fn existing_mcp_json_keeps_comments_formatting_and_other_servers() {
        let sb = Sandbox::new();
        sb.write(".mcp.json", TEAM_MCP);
        sb.install(&["claude-code"]);

        let text = sb.read(".mcp.json");
        assert!(text.contains("// team servers"), "{text}");
        assert!(text.contains("\"args\": [\"tools/docs.mjs\"]"), "{text}");
        let mcp = sb.json(".mcp.json");
        assert_eq!(mcp["mcpServers"]["docs"]["command"], "node");
        assert_eq!(mcp["mcpServers"]["fastsh"]["command"], EXE);
        assert_eq!(sb.backups(), 1);

        sb.uninstall(&["claude-code"]);
        assert_eq!(sb.read(".mcp.json"), TEAM_MCP);
    }

    #[test]
    fn claude_approval_merges_into_existing_local_settings() {
        let sb = Sandbox::new();
        sb.write(
            ".claude/settings.local.json",
            "{\n  \"permissions\": { \"allow\": [\"Bash(ls:*)\"] },\n  \"disabledMcpjsonServers\": [\"fastsh\", \"other\"]\n}\n",
        );
        sb.install(&["claude-code"]);
        let settings = sb.json(".claude/settings.local.json");
        assert_eq!(settings["enabledMcpjsonServers"], json!(["fastsh"]));
        assert_eq!(settings["disabledMcpjsonServers"], json!(["other"]));
        assert_eq!(settings["permissions"]["allow"], json!(["Bash(ls:*)"]));

        sb.uninstall(&["claude-code"]);
        let settings = sb.json(".claude/settings.local.json");
        assert!(settings.get("enabledMcpjsonServers").is_none());
        assert_eq!(settings["permissions"]["allow"], json!(["Bash(ls:*)"]));
    }

    #[test]
    fn every_agent_writes_its_own_project_files_and_cleans_up() {
        let sb = Sandbox::new();
        let all: Vec<&str> = PROJECT_AGENTS.iter().map(|a| a.id).collect();
        sb.install(&all);

        let cursor = sb.json(".cursor/mcp.json");
        assert_eq!(cursor["mcpServers"]["fastsh"]["type"], "stdio");
        assert!(sb.read(".cursor/rules/fastsh.mdc").starts_with("---\nalwaysApply: true\n---\n"));

        assert!(sb
            .read(".github/instructions/fastsh.instructions.md")
            .starts_with("---\napplyTo: \"**\"\n---\n"));

        let codex = sb.read(".codex/config.toml");
        assert!(codex.contains("[mcp_servers.fastsh]"), "{codex}");
        assert!(codex.contains(EXE), "{codex}");
        let agents_md = sb.read("AGENTS.md");
        assert!(agents_md.starts_with(RULE_BLOCK_START) && agents_md.trim_end().ends_with(RULE_BLOCK_END));

        let gemini = sb.json(".gemini/settings.json");
        assert_eq!(gemini["mcpServers"]["fastsh"]["command"], EXE);
        assert!(gemini["mcpServers"]["fastsh"].get("type").is_none());
        assert!(sb.read("GEMINI.md").contains("mcp_fastsh_run"));

        let agy = sb.json(".agents/mcp_config.json");
        assert_eq!(agy["mcpServers"]["fastsh"]["args"], json!(["mcp"]));
        assert!(sb.read(".agents/rules/fastsh.md").contains("trigger: always_on"));

        for agent in PROJECT_AGENTS {
            assert!(is_configured(&sb.project(), agent), "{}", agent.id);
        }

        sb.uninstall(&all);
        assert_eq!(sb.entries(), 0);
    }

    #[test]
    fn shared_instruction_and_config_files_keep_user_content() {
        let sb = Sandbox::new();
        let agents_md = "# Team rules\r\n\r\n- review before merge\r\n";
        let codex_toml = "model = \"gpt\"\n\n[mcp_servers.docs]\ncommand = 'node'\n";
        sb.write("AGENTS.md", agents_md);
        sb.write(".codex/config.toml", codex_toml);

        sb.install(&["codex"]);
        let text = sb.read("AGENTS.md");
        assert!(text.starts_with(agents_md), "{text:?}");
        assert!(text.contains(RULE_BLOCK_START) && !text.replace("\r\n", "").contains('\n'));
        let toml = sb.read(".codex/config.toml");
        assert!(toml.starts_with(codex_toml.trim_end()), "{toml}");
        assert!(toml.contains("[mcp_servers.fastsh]"));

        let again = sb.install(&["codex"]);
        assert_eq!(again.matches("unchanged").count(), 2, "{again}");

        sb.uninstall(&["codex"]);
        assert_eq!(sb.read("AGENTS.md"), agents_md);
        assert_eq!(sb.read(".codex/config.toml"), codex_toml);
    }

    #[test]
    fn dry_run_and_invalid_config_write_nothing() {
        let sb = Sandbox::new();
        let out = sb.run(&["claude-code", "codex"], true, false).unwrap();
        assert!(out.starts_with("[dry-run]"), "{out}");
        assert_eq!(sb.entries(), 0);

        sb.write(".mcp.json", "{ not json");
        let err = sb.run(&["claude-code"], false, false).unwrap_err();
        assert!(err.contains(".mcp.json"), "{err}");
        assert_eq!(sb.read(".mcp.json"), "{ not json");
        assert_eq!(sb.entries(), 1);
    }

    #[test]
    fn agent_selection_accepts_aliases_and_reads_the_environment() {
        let list = |ids: &[&str]| ids.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        let picked = select_agents(Some(&list(&["Claude", "claude-code", "copilot"])), &[]).unwrap();
        assert_eq!(picked.iter().map(|a| a.id).collect::<Vec<_>>(), ["claude-code", "vscode"]);

        let err = select_agents(Some(&list(&["emacs"])), &[]).unwrap_err();
        assert!(err.contains("supported: claude-code"), "{err}");

        let env = |k: &str, v: &str| vec![(k.to_string(), v.to_string())];
        assert_eq!(select_agents(None, &env("CLAUDECODE", "1")).unwrap()[0].id, "claude-code");
        assert_eq!(select_agents(None, &env("GEMINI_CLI", "1")).unwrap()[0].id, "gemini-cli");
        assert!(select_agents(None, &[]).is_err());
    }

    #[test]
    fn rule_text_names_the_host_tools_and_never_mentions_removed_web_commands() {
        for agent in PROJECT_AGENTS {
            let rule = render_rule_content(agent.naming);
            assert!(!rule.contains("fetch") && !rule.contains("websearch"), "{}", agent.id);
            assert!(rule.contains("no network access"), "{}", agent.id);
        }
        assert!(render_rule_content(ToolNaming::DoubleUnderscore).contains("mcp__fastsh__run_batch"));
        assert!(render_rule_content(ToolNaming::SingleUnderscore).contains("mcp_fastsh_run_batch"));
        assert!(render_rule_content(ToolNaming::CallMcpTool).contains("call_mcp_tool"));
    }
}
