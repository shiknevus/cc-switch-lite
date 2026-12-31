//! Read-only Antigravity transcript and native usage discovery.
use serde_json::Value;
use std::{
    collections::HashSet,
    fs,
    io::BufReader,
    path::{Path, PathBuf},
    time::Duration,
};

fn session_roots() -> Vec<PathBuf> {
    let home = crate::config::get_home_dir();
    let base = home.join(".gemini");
    let mut roots: Vec<_> = orca_slot_roots()
        .iter()
        .flat_map(|root| sorted_subdirs(root))
        .filter(|slot| is_orca_slot(slot))
        .map(|slot| slot.join("brain"))
        .collect();
    for app in [
        "antigravity-cli",
        "antigravity",
        "antigravity-ide",
        "antigravity-acp",
        "",
    ] {
        roots.push(base.join(app).join("brain"));
    }
    for dir in sorted_subdirs(&home.join(".cc-switch/agy")) {
        roots.push(dir.join("antigravity-cli/brain"));
    }
    for t3 in t3_code_homes() {
        for state in ["userdata", "dev"] {
            for dir in sorted_subdirs(&t3.join(state).join("providers/antigravity")) {
                roots.push(dir.join("antigravity-acp/brain"));
            }
        }
    }
    roots
}

pub(crate) fn transcript_files() -> Vec<(String, PathBuf)> {
    transcript_files_in_roots(&session_roots())
}

pub(crate) fn records(path: &Path) -> Result<Vec<Value>, String> {
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut rows = Vec::new();
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    let mut line_no = 0;
    let mut retained_bytes = 0usize;
    loop {
        line.clear();
        if crate::services::session_usage::read_usage_line(&mut reader, &mut line)
            .map_err(|e| format!("{}: {e}", path.display()))?
            == 0
        {
            break;
        }
        line_no += 1;
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let mut row = serde_json::from_slice::<Value>(&line)
            .map_err(|e| format!("{}:{line_no}: {e}", path.display()))?;
        if let Some(map) = row.as_object_mut() {
            // Only the model-switch marker is needed from user input. Avoid
            // retaining full prompts, tool payloads or attachments for a file.
            let selected = if map.get("type").and_then(Value::as_str) == Some("USER_INPUT") {
                map.get("content")
                    .and_then(Value::as_str)
                    .and_then(model_from_settings_change)
            } else {
                None
            };
            map.retain(|key, value| {
                matches!(
                    key.as_str(),
                    "type"
                        | "status"
                        | "model"
                        | "step_index"
                        | "created_at"
                        | "input_tokens"
                        | "output_tokens"
                        | "cache_read_tokens"
                        | "cache_write_tokens"
                ) && !value.is_object()
                    && !value.is_array()
            });
            if let Some(selected) = selected {
                map.insert("selected_model".to_owned(), Value::String(selected));
            }
            retained_bytes = retained_bytes.saturating_add(
                map.values()
                    .filter_map(Value::as_str)
                    .map(str::len)
                    .sum::<usize>(),
            );
            if rows.len() >= 262_144 || retained_bytes > 32 * 1024 * 1024 {
                return Err(format!(
                    "{}:{line_no}: Antigravity transcript metadata is too large",
                    path.display()
                ));
            }
            rows.push(row);
        }
    }
    Ok(rows)
}

pub(crate) fn timestamp(value: &Value) -> Option<i64> {
    crate::services::session_usage::event_time_millis(&value["created_at"])
}

fn non_empty_env_path(key: &str) -> Option<PathBuf> {
    let raw = std::env::var_os(key)?;
    match raw.to_str() {
        Some(text) => {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
        }
        None => (!raw.is_empty()).then(|| PathBuf::from(raw)),
    }
}

fn t3_code_homes() -> Vec<PathBuf> {
    // Avoid leaking an ambient T3CODE_HOME into tests that isolate home via CC_SWITCH_TEST_HOME.
    let env_home = if non_empty_env_path("CC_SWITCH_TEST_HOME").is_some() {
        None
    } else {
        non_empty_env_path("T3CODE_HOME")
    };
    collect_t3_code_homes(&crate::config::get_home_dir(), env_home)
}

fn collect_t3_code_homes(home_dir: &Path, env_home: Option<PathBuf>) -> Vec<PathBuf> {
    let mut homes = Vec::new();
    let mut seen_canonical = HashSet::new();
    for candidate in env_home
        .into_iter()
        .chain(std::iter::once(home_dir.join(".t3")))
    {
        if homes.contains(&candidate) {
            continue;
        }
        if let Ok(canonical) = candidate.canonicalize() {
            if !seen_canonical.insert(canonical) {
                continue;
            }
        }
        homes.push(candidate);
    }
    homes
}

/// Where Orca keeps its per-chat slots: `agy-sessions` in its Electron user data directory,
/// `~/.orca/agy-sessions` for Linux/WSL remote daemons, or `~/.gemini/sessions` when that is
/// on another Windows drive than `~/.gemini`.
fn orca_slot_roots() -> Vec<PathBuf> {
    let home = crate::config::get_home_dir();
    // `dirs` ignores CC_SWITCH_TEST_HOME, so tests use the platform default under their own home.
    let app_data = match non_empty_env_path("CC_SWITCH_TEST_HOME") {
        Some(_) => None,
        None => dirs::config_dir(),
    }
    .unwrap_or_else(|| match std::env::consts::OS {
        "macos" => home.join("Library").join("Application Support"),
        "windows" => home.join("AppData").join("Roaming"),
        _ => home.join(".config"),
    });
    orca_slot_roots_for(&home, &app_data)
}

fn push_unique_root(roots: &mut Vec<PathBuf>, candidate: PathBuf) {
    if !roots.contains(&candidate) {
        roots.push(candidate);
    }
}

fn orca_slot_roots_for(home: &Path, app_data: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    push_unique_root(&mut roots, app_data.join("orca").join("agy-sessions"));
    push_unique_root(&mut roots, home.join(".gemini").join("sessions"));
    #[cfg(target_os = "linux")]
    push_unique_root(&mut roots, home.join(".orca").join("agy-sessions"));
    roots
}

fn is_orca_slot(dir: &Path) -> bool {
    dir.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.len() == 32 && name.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn sorted_subdirs(dir: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
        .map(|entry| entry.path())
        .collect();
    dirs.sort();
    dirs
}

pub(crate) fn native_usage_files() -> Vec<(String, PathBuf)> {
    let mut files = Vec::new();
    for root in session_roots() {
        let Some(base) = root.parent().and_then(|base| base.canonicalize().ok()) else {
            continue;
        };
        let conversations = base.join("conversations");
        for entry in fs::read_dir(&conversations).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "db") {
                continue;
            }
            let Some(id) = path
                .file_stem()
                .and_then(|id| id.to_str())
                .filter(|id| valid_session_id(id))
            else {
                continue;
            };
            if let Some(path) = db_file(&conversations, Some(&base), id) {
                files.push((id.to_owned(), path));
            }
        }
    }
    files
}

pub(crate) fn transcript_files_in_roots(roots: &[PathBuf]) -> Vec<(String, PathBuf)> {
    let mut seen = HashSet::new();
    let mut files = Vec::new();
    for root in roots {
        let canonical_root = root.canonicalize().ok();
        for (id, path) in transcript_files_in_root(root, canonical_root.as_deref()) {
            if seen.insert(id.clone()) {
                files.push((id, path));
            }
        }
    }
    files
}

fn transcript_files_in_root(root: &Path, canonical_root: Option<&Path>) -> Vec<(String, PathBuf)> {
    fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|entry| {
            let id = entry
                .file_name()
                .into_string()
                .ok()
                .filter(|id| valid_session_id(id))?;
            Some((id.clone(), valid_transcript(root, canonical_root, &id)?))
        })
        .collect()
}

fn valid_session_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn db_file(conv_dir: &Path, canonical_base: Option<&Path>, id: &str) -> Option<PathBuf> {
    let path = conv_dir.join(format!("{id}.db"));
    if !path.is_file() {
        return None;
    }
    let canonical = path.canonicalize().ok()?;
    canonical_base
        .is_none_or(|base| canonical.starts_with(base))
        .then_some(canonical)
}

pub(crate) fn model_from_settings_change(content: &str) -> Option<String> {
    if !content.contains("Model Selection") {
        return None;
    }
    let mut rest = content.trim_start();
    // 旧版导出没有标签，切换事件直接出现在行首。
    if !rest.starts_with('<') {
        return model_change_line(rest.lines().next()?);
    }

    // 只读顶层设置块，跳过提问和附加信息中引用的切换事件。
    let mut model = None;
    while let Some((tag, body)) = rest.strip_prefix('<').and_then(|s| s.split_once('>')) {
        let Some((body, tail)) = body.split_once(&format!("</{tag}>")) else {
            break;
        };
        if tag == "USER_SETTINGS_CHANGE" {
            model = body.lines().rev().find_map(model_change_line).or(model);
        }
        rest = tail.trim_start();
    }
    model
}

fn model_change_line(line: &str) -> Option<String> {
    let line = line.trim();
    let change = line
        .strip_prefix("The user ")
        .unwrap_or(line)
        .strip_prefix("changed setting `Model Selection` from ")?;
    let (_, tail) = change.split_once(" to ")?;
    // 模型名里本身有点（Gemini 3.8），只把「句号 + 空格」当成句子结束。
    let model = tail.split(". ").next()?.trim().trim_end_matches('.').trim();
    (!model.is_empty() && !model.eq_ignore_ascii_case("none")).then(|| model.to_owned())
}

fn valid_transcript(root: &Path, canonical_root: Option<&Path>, id: &str) -> Option<PathBuf> {
    let logs = root.join(id).join(".system_generated").join("logs");
    ["transcript_full.jsonl", "transcript.jsonl"]
        .into_iter()
        .map(|f| logs.join(f))
        .find(|p| {
            p.is_file()
                && p.canonicalize()
                    .ok()
                    .zip(canonical_root)
                    .is_some_and(|(path, base)| path.starts_with(base))
        })
}

pub(crate) fn open_db(path: &Path) -> Option<rusqlite::Connection> {
    let conn =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .ok()?;
    conn.busy_timeout(Duration::ZERO).ok()?;
    Some(conn)
}
