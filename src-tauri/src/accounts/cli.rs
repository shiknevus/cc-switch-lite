//! Use the official clients' own login / status commands. Claude Code and
//! Qoder use isolated profiles. Antigravity owns its system login.
use super::{client::read_json, http::*, model::*, quota, Instructions};
use crate::config;
use serde_json::{json, Value};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::mpsc::Receiver,
    time::timeout,
};
use url::Url;

fn executable(name: &str) -> Result<std::path::PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<_> = std::env::split_paths(&path)
        .filter(|p| p.is_absolute())
        .collect();
    dirs.push(config::get_home_dir().join(".local/bin"));
    if name == "agy" {
        dirs.push(config::get_home_dir().join(".gemini/bin"));
    }
    dirs.into_iter()
        .find_map(|dir| {
            let extensions: &[&str] = if cfg!(windows) {
                &[".exe", ".cmd", ".bat"]
            } else {
                &[""]
            };
            extensions
                .iter()
                .map(|ext| dir.join(format!("{name}{ext}")))
                .find(|path| path.is_file())
        })
        .ok_or(AuthError::ClientMissing)
}

fn command(name: &str, args: &[&str], cwd: &Path) -> Result<Command> {
    let mut cmd = Command::new(executable(name)?);
    cmd.args(args)
        .current_dir(cwd)
        .kill_on_drop(true)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    Ok(cmd)
}

fn temporary() -> Result<tempfile::TempDir> {
    tempfile::Builder::new()
        .prefix("cc-switch-lite-login-")
        .tempdir()
        .map_err(|_| AuthError::Storage)
}

// On Windows an npm .cmd launcher spawns the actual CLI. Cancelling only the
// launcher could leave a listener (and temporary credentials) active.
#[cfg(windows)]
fn child_job(child: &tokio::process::Child) -> Option<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    let process = child.raw_handle()?;
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: the child owns its live process handle. The unnamed job is owned
    // exclusively by this function and is closed on every exit path.
    unsafe {
        let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if raw.is_null() {
            return None;
        }
        let job = OwnedHandle::from_raw_handle(raw);
        if SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            std::ptr::from_ref(&info).cast(),
            std::mem::size_of_val(&info) as u32,
        ) == 0
            || AssignProcessToJobObject(job.as_raw_handle(), process) == 0
        {
            return None;
        }
        Some(job)
    }
}

async fn output(mut cmd: Command) -> Result<Vec<u8>> {
    timeout(Duration::from_secs(40), async move {
        let mut child = cmd.spawn().map_err(|_| AuthError::ClientMissing)?;
        #[cfg(windows)]
        let _job = child_job(&child);
        let mut bytes = Vec::new();
        child
            .stdout
            .take()
            .ok_or(AuthError::Unavailable)?
            .take(2_097_153)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| AuthError::Unavailable)?;
        if bytes.len() > 2_097_152 {
            return Err(AuthError::InvalidResponse);
        }
        let status = child.wait().await.map_err(|_| AuthError::Unavailable)?;
        if !status.success() {
            return Err(AuthError::NotSignedIn);
        }
        Ok(bytes)
    })
    .await
    .map_err(|_| AuthError::Network)?
}

fn claude_command(root: &Path, args: &[&str]) -> Result<Command> {
    let mut cmd = command("claude", args, root)?;
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy().to_ascii_uppercase();
        if name.starts_with("ANTHROPIC_")
            || name.starts_with("CLAUDE_CODE_")
            || matches!(
                name.as_str(),
                "CLAUDE_SECURESTORAGE_CONFIG_DIR" | "CLAUDECODE"
            )
        {
            cmd.env_remove(key);
        }
    }
    cmd.env("CLAUDE_CONFIG_DIR", root)
        .env("BROWSER", root.join(".no-browser"));
    Ok(cmd)
}

fn qoder_command(root: &Path, region: Region, args: &[&str]) -> Result<Command> {
    let (bin, var) = if region == Region::Cn {
        ("qodercn", "QODERCN_CONFIG_DIR")
    } else {
        ("qoder", "QODER_CONFIG_DIR")
    };
    let mut cmd = command(bin, args, root)?;
    for prefix in ["QODER", "QODERCN"] {
        for name in [
            "PERSONAL_ACCESS_TOKEN",
            "JOB_TOKEN",
            "SERVICE_ACCOUNT_KEY",
            "SDK_ACCESS_TOKEN",
            "SDK_AUTH_PAYLOAD_FILE",
            "SDK_AUTH_CONFIG_DIR",
        ] {
            cmd.env_remove(format!("{prefix}_{name}"));
        }
    }
    cmd.env(var, root).env("BROWSER", "www-browser");
    Ok(cmd)
}

const AGY_CALLBACK: &str = "https://antigravity.google/oauth-callback";

fn unique_param(url: &Url, name: &str) -> Option<String> {
    let mut values = url.query_pairs().filter(|(key, _)| key == name);
    let value = values.next()?.1;
    (!value.is_empty() && values.next().is_none()).then(|| value.into_owned())
}

fn agy_login_link(url: &Url) -> bool {
    url.host_str() == Some("accounts.google.com")
        && url.path() == "/o/oauth2/auth"
        && url.fragment().is_none()
        && unique_param(url, "response_type").as_deref() == Some("code")
        && unique_param(url, "redirect_uri").as_deref() == Some(AGY_CALLBACK)
        && unique_param(url, "state")
            .is_some_and(|s| s.len() <= 512 && !s.chars().any(char::is_whitespace))
}

// Only forward the current CLI's response on stdin. A pasted address is never
// fetched and cannot direct a local HTTP request to another port.
pub(super) fn login_input(provider: Provider, login: &str, raw: &str) -> Option<String> {
    let value = raw.trim();
    let valid_code = |s: &str| {
        !s.is_empty()
            && s.len() <= 2048
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_./~".contains(&b))
    };
    if value.is_empty()
        || value.len() > 16384
        || value.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    let auth = Url::parse(login).ok()?;
    let state = unique_param(&auth, "state")?;
    if state.len() > 512
        || state.contains('#')
        || state.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    match provider {
        Provider::AgyOauth if agy_login_link(&auth) => {
            if valid_code(value) {
                return Some(value.to_owned());
            }
            let callback = Url::parse(value).ok()?;
            if callback.fragment().is_some()
                || callback.as_str().split('?').next()? != AGY_CALLBACK
                || unique_param(&callback, "state")? != state
                || !valid_code(&unique_param(&callback, "code")?)
            {
                return None;
            }
            Some(value.to_owned())
        }
        Provider::ClaudeOfficial => {
            let code = if let Some((code, nonce)) = value.split_once('#') {
                if nonce != state {
                    return None;
                }
                code.to_owned()
            } else if valid_code(value) {
                value.to_owned()
            } else {
                let redirect = Url::parse(&unique_param(&auth, "redirect_uri")?).ok()?;
                let callback = Url::parse(value).ok()?;
                if redirect.scheme() != "http"
                    || redirect.port().is_none()
                    || !matches!(
                        redirect.host_str(),
                        Some("localhost" | "127.0.0.1" | "[::1]")
                    )
                    || callback.as_str().split('?').next()?
                        != redirect.as_str().split('?').next()?
                    || unique_param(&callback, "state")? != state
                {
                    return None;
                }
                unique_param(&callback, "code")?
            };
            valid_code(&code).then(|| format!("{code}#{state}"))
        }
        _ => None,
    }
}

pub(super) fn login_url(req: &LoginRequest, text: &str) -> Option<String> {
    text.split_whitespace()
        .filter_map(|word| {
            let start = word.find("https://")?;
            let link = word[start..]
                .split('\x1b')
                .next()?
                .trim_end_matches(['"', '\'', ')']);
            if link.len() > 16384 {
                return None;
            }
            let url = Url::parse(link).ok()?;
            let host = url.host_str()?;
            let valid = match req.provider {
                Provider::ClaudeOfficial => {
                    (host == "claude.ai" || host == "claude.com" || host.ends_with(".claude.com"))
                        && url.path().ends_with("/oauth/authorize")
                }
                Provider::AgyOauth => agy_login_link(&url),
                Provider::QoderOauth => {
                    let domains = if req.region == Region::Cn {
                        ["qoder.com.cn", "qoder.cn"]
                    } else {
                        ["qoder.com", "qoder.sh"]
                    };
                    domains
                        .iter()
                        .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")))
                }
                _ => false,
            };
            if !valid {
                return None;
            }
            trusted_url(link, &[host]).ok().map(String::from)
        })
        .next()
}

// CodeBuddy only supports interactive sign-in. Launch its own terminal at
// the user's request and observe the login without creating a logout marker
// or modifying its shared credential file.
async fn codebuddy_login(req: &LoginRequest) -> Result<Entry> {
    match super::client::connect(req).await {
        Ok(_) => return Err(AuthError::AlreadySignedIn),
        Err(AuthError::NotSignedIn) => {}
        Err(err) => return Err(err),
    }
    let bin = executable("codebuddy")?;
    #[cfg(windows)]
    let mut cmd = {
        let mut cmd = Command::new(bin);
        cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NEW_CONSOLE);
        cmd
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut cmd = Command::new("open");
        cmd.args(["-a", "Terminal"]).arg(bin);
        cmd
    };
    #[cfg(not(any(windows, target_os = "macos")))]
    let mut cmd = {
        let mut cmd = Command::new("x-terminal-emulator");
        cmd.arg("-e").arg(bin);
        cmd
    };
    // A separate interactive terminal belongs to the user. Cancellation
    // stops the observation, leaving that terminal under the user's control.
    let mut terminal = cmd
        .current_dir(config::get_home_dir())
        .spawn()
        .map_err(|_| AuthError::ClientRequired)?;
    tokio::spawn(async move {
        let _ = terminal.wait().await;
    });
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        match super::client::connect(req).await {
            Ok(entry) => return Ok(entry),
            Err(AuthError::NotSignedIn | AuthError::InvalidResponse) => continue,
            Err(err) => return Err(err),
        }
    }
}

pub(super) async fn login(
    req: &LoginRequest,
    publish: &impl Fn(Instructions) -> Result<()>,
    codes: Receiver<String>,
) -> Result<Entry> {
    if req.provider == Provider::CodebuddyOauth {
        return codebuddy_login(req).await;
    }
    let temp = temporary()?;
    let root = temp.path();
    let cmd = match req.provider {
        Provider::ClaudeOfficial => claude_command(root, &["auth", "login", "--claudeai"])?,
        Provider::AgyOauth => agy_command(root, &["login", "--no-browser"])?,
        Provider::QoderOauth => {
            prepare_qoder(root)?;
            qoder_command(root, req.region, &["login"])?
        }
        _ => return Err(AuthError::InvalidRequest),
    };
    run_login(req, cmd, publish, codes).await?;
    match req.provider {
        Provider::ClaudeOfficial => {
            let account = read_json(&root.join(".claude.json"))?["oauthAccount"].clone();
            claude_entry(req, account, claude_oauth(root)?, false)
        }
        Provider::AgyOauth => super::client::connect(req).await,
        Provider::QoderOauth => {
            let data = qoder_status(root, req.region).await?;
            let credential = qoder_credential(root)?;
            qoder_entry(req, &data, credential)
        }
        _ => Err(AuthError::InvalidRequest),
    }
}

pub(super) async fn run_login(
    req: &LoginRequest,
    mut cmd: Command,
    publish: &impl Fn(Instructions) -> Result<()>,
    mut codes: Receiver<String>,
) -> Result<()> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| AuthError::ClientMissing)?;
    #[cfg(windows)]
    let _job = child_job(&child);
    let mut out = child.stdout.take().ok_or(AuthError::Unavailable)?;
    let mut err = child.stderr.take().ok_or(AuthError::Unavailable)?;
    let mut stdin = child.stdin.take().ok_or(AuthError::Unavailable)?;
    let mut out_buf = [0u8; 4096];
    let mut err_buf = [0u8; 4096];
    let mut logs = [Vec::new(), Vec::new()];
    let mut eof = [false, false];
    let mut published = false;
    let link_timeout = tokio::time::sleep(Duration::from_secs(60));
    tokio::pin!(link_timeout);
    loop {
        let (index, chunk) = tokio::select! {
            _ = &mut link_timeout, if !published => return Err(AuthError::ClientRequired),
            read = out.read(&mut out_buf), if !eof[0] => (0,&out_buf[..read.map_err(|_| AuthError::Unavailable)?]),
            read = err.read(&mut err_buf), if !eof[1] => (1,&err_buf[..read.map_err(|_| AuthError::Unavailable)?]),
            Some(code) = codes.recv() => {
                stdin.write_all(format!("{code}\n").as_bytes()).await.map_err(|_| AuthError::Expired)?;
                stdin.flush().await.map_err(|_| AuthError::Expired)?;
                continue;
            }
            status = child.wait() => {
                if !status.map_err(|_| AuthError::Unavailable)?.success() { return Err(AuthError::Denied); }
                return Ok(());
            }
        };
        if chunk.is_empty() {
            eof[index] = true;
        }
        logs[index].extend_from_slice(chunk);
        if logs[index].len() > 128 * 1024 {
            return Err(AuthError::InvalidResponse);
        }
        if req.provider == Provider::AgyOauth
            && String::from_utf8_lossy(&logs[index]).contains("Enter plan number (")
        {
            return Err(AuthError::ClientRequired);
        }
        if !published {
            let text = String::from_utf8_lossy(&logs[index]);
            let complete = if eof[index] {
                text.len()
            } else {
                text.rfind(char::is_whitespace).unwrap_or_default()
            };
            if let Some(url) = login_url(req, &text[..complete]) {
                publish(Instructions {
                    url,
                    code: None,
                    lifetime: 900,
                })?;
                published = true;
            }
        }
    }
}

pub(super) fn claude_oauth(root: &Path) -> Result<Value> {
    let data = read_json(&root.join(".credentials.json"))?;
    let oauth = data
        .get("claudeAiOauth")
        .or_else(|| data.get("claude.ai_oauth"))
        .ok_or(AuthError::NotSignedIn)?;
    required(&oauth["accessToken"])?;
    Ok(oauth.clone())
}

pub(super) fn claude_entry(
    req: &LoginRequest,
    account: Value,
    oauth: Value,
    linked: bool,
) -> Result<Entry> {
    let id = required(&account["accountUuid"])?;
    let org = field(&account["organizationUuid"]).unwrap_or_default();
    let login = field(&account["emailAddress"]).unwrap_or_else(|| id.clone());
    let plan = field(&account["planDisplayName"]).or_else(|| field(&oauth["subscriptionType"]));
    let credential = if linked {
        Credential::Current
    } else {
        Credential::Claude { account, oauth }
    };
    Entry::new(req, format!("{id}:{org}"), login, plan, credential)
}

fn prepare_qoder(root: &Path) -> Result<()> {
    config::atomic_write(
        root.join("settings.json"),
        br#"{"privacy":{"usageStatisticsEnabled":false}}"#,
    )
    .map_err(|_| AuthError::Storage)
}

fn qoder_credential(root: &Path) -> Result<Credential> {
    let read = |name: &str| {
        std::fs::read_to_string(root.join(".auth").join(name))
            .ok()
            .filter(|v| !v.trim().is_empty() && v.len() < 1024 * 1024)
            .ok_or(AuthError::NotSignedIn)
    };
    Ok(Credential::Qoder {
        machine: read("machine_id")?,
        encrypted_user: read("user")?,
    })
}

async fn qoder_status(root: &Path, region: Region) -> Result<Value> {
    let cmd = qoder_command(root, region, &["status", "--output", "json"])?;
    let data: Value =
        serde_json::from_slice(&output(cmd).await?).map_err(|_| AuthError::InvalidResponse)?;
    if data["logged_in"] != true || data["auth_source"] == "external" {
        return Err(AuthError::NotSignedIn);
    }
    Ok(data)
}

fn qoder_identity(data: &Value) -> Result<(String, String)> {
    let label = field(&data["email"])
        .or_else(|| field(&data["username"]))
        .ok_or(AuthError::NotSignedIn)?;
    let org = field(&data["org_id"]).unwrap_or_default();
    Ok((json!([label, org]).to_string(), label))
}

fn qoder_entry(req: &LoginRequest, data: &Value, credential: Credential) -> Result<Entry> {
    let (identity, label) = qoder_identity(data)?;
    Entry::new(req, identity, label, field(&data["plan"]), credential)
}

pub(super) async fn current_qoder(req: &LoginRequest) -> Result<Entry> {
    let root = if req.region == Region::Cn {
        config::client_dir("QODERCN_CONFIG_DIR", ".qoder-cn")
    } else {
        config::client_dir("QODER_CONFIG_DIR", ".qoder")
    };
    if !root.is_dir() {
        return Err(AuthError::NotSignedIn);
    }
    let data = qoder_status(&root, req.region).await?;
    qoder_entry(req, &data, Credential::Current)
}

fn write(root: &Path, file: &str, data: &[u8]) -> Result<()> {
    config::atomic_write(root.join(file), data).map_err(|_| AuthError::Storage)
}

pub(super) async fn query(
    entry: &mut Entry,
    persist: impl Fn(&Entry) -> Result<()>,
) -> Result<Quota> {
    match &entry.credential {
        Credential::Claude { account, oauth } => {
            let expiring = timestamp(&oauth["expiresAt"]).is_some_and(|at| at <= now() + 60_000);
            if !expiring {
                match quota::claude(&required(&oauth["accessToken"])?).await {
                    Ok((quota, _)) => return Ok(quota),
                    Err(AuthError::Reauthorize) => {}
                    Err(e) => return Err(e),
                }
            }
            let temp = temporary()?;
            let root = temp.path();
            write(
                root,
                ".claude.json",
                json!({"oauthAccount":account}).to_string().as_bytes(),
            )?;
            write(
                root,
                ".credentials.json",
                json!({"claudeAiOauth":oauth}).to_string().as_bytes(),
            )?;
            let args = [
                "-p",
                "/usage",
                "--output-format",
                "json",
                "--tools",
                "",
                "--strict-mcp-config",
                "--setting-sources",
                "",
                "--no-session-persistence",
            ];
            let result = output(claude_command(root, &args)?).await;
            let fresh = claude_oauth(root)?;
            let profile = read_json(&root.join(".claude.json"))?;
            let id = required(&account["accountUuid"])?;
            if profile["oauthAccount"]["accountUuid"] != id
                || field(&profile["oauthAccount"]["organizationUuid"])
                    != field(&account["organizationUuid"])
            {
                return Err(AuthError::DifferentAccount);
            }
            if *oauth != fresh {
                entry.credential = Credential::Claude {
                    account: account.clone(),
                    oauth: fresh.clone(),
                };
                persist(entry)?;
            }
            let cache = &profile["cachedUsageUtilization"];
            if cache["accountUuid"] == id
                && timestamp(&cache["fetchedAtMs"]).is_some_and(|t| t >= now() - 90_000)
            {
                return quota::claude_limits(&cache["utilization"]);
            }
            result.map_err(|_| AuthError::Reauthorize)?;
            quota::claude(&required(&fresh["accessToken"])?)
                .await
                .map(|(q, _)| q)
        }
        Credential::Qoder {
            machine,
            encrypted_user,
        } => {
            let temp = temporary()?;
            let root = temp.path();
            prepare_qoder(root)?;
            write(root, ".auth/machine_id", machine.as_bytes())?;
            write(root, ".auth/user", encrypted_user.as_bytes())?;
            let data = qoder_status(root, entry.profile.region).await?;
            if qoder_identity(&data)?.0 != entry.identity {
                return Err(AuthError::DifferentAccount);
            }
            entry.profile.plan = field(&data["plan"]);
            entry.credential = qoder_credential(root)?;
            persist(entry)?;
            Err(AuthError::NoQuota)
        }
        _ => Err(AuthError::InvalidRequest),
    }
}

fn agy_command(root: &Path, args: &[&str]) -> Result<Command> {
    let mut cmd = command("agy", args, root)?;
    cmd.env_remove("GEMINI_API_KEY")
        .env_remove("GOOGLE_GEMINI_BASE_URL")
        .env("BROWSER", root.join(".no-browser"));
    Ok(cmd)
}

pub(super) async fn agy() -> Result<Quota> {
    let temp = temporary()?;
    let cmd = agy_command(
        temp.path(),
        &["--print", "/usage", "--output-format", "json"],
    )?;
    let raw = output(cmd).await?;
    let data: Value = serde_json::from_slice(&raw).or_else(|_| {
        raw.split(|b| *b == b'\n')
            .find_map(|line| {
                serde_json::from_slice::<Value>(line)
                    .ok()
                    .filter(|v| v["status"] == "SUCCESS")
            })
            .ok_or(AuthError::NotSignedIn)
    })?;
    agy_limits(&data)
}

pub(super) fn agy_limits(data: &Value) -> Result<Quota> {
    if data["status"] != "SUCCESS" {
        return Err(AuthError::NotSignedIn);
    }
    let mut limits = Vec::new();
    let order = [
        "gemini-5h",
        "gemini-weekly",
        "gemini-argon-wtu-weekly",
        "3p-5h",
        "3p-weekly",
    ];
    for group in data["command"]["data"]["groups"]
        .as_array()
        .into_iter()
        .flatten()
    {
        for bucket in group["buckets"].as_array().into_iter().flatten() {
            let Some(id) = bucket["id"].as_str().filter(|id| order.contains(id)) else {
                continue;
            };
            let Some(rem) = number(&bucket["remaining_fraction"]) else {
                continue;
            };
            limits.push(Limit::used(
                id,
                100.0 * (1.0 - rem),
                timestamp(&bucket["reset_time"]),
            ));
        }
    }
    limits.sort_by_key(|l| order.iter().position(|name| *name == l.name));
    Quota::new(limits)
}
