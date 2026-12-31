//! Opt-in links to current client sessions. Never import from the full
//! application's store or edit a client's active configuration.
use super::{cli, device, http::*, model::*, quota, workbuddy};
use crate::config;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub(super) fn read_json(path: &Path) -> Result<Value> {
    let meta = path.metadata().map_err(|_| AuthError::NotSignedIn)?;
    if !meta.is_file() || meta.len() > 4 * 1024 * 1024 {
        return Err(AuthError::InvalidResponse);
    }
    let bytes = std::fs::read(path).map_err(|_| AuthError::NotSignedIn)?;
    serde_json::from_slice(&bytes).map_err(|_| AuthError::InvalidResponse)
}

fn request_for(entry: &Entry) -> LoginRequest {
    LoginRequest {
        provider: entry.profile.provider,
        method: Method::Current,
        region: entry.profile.region,
        target_id: None,
        github_domain: None,
    }
}

pub(super) async fn connect(req: &LoginRequest) -> Result<Entry> {
    match req.provider {
        Provider::CodexOauth => codex(req).map(|(entry, _, _)| entry),
        Provider::ClaudeOfficial => current_claude(req).map(|(entry, _)| entry),
        Provider::StepcodeOauth => step(req).map(|(entry, _)| entry),
        Provider::CodebuddyOauth | Provider::WorkbuddyAccount => buddy(req).map(|(entry, _)| entry),
        Provider::GrokbuildDesktopAccount => grok_desktop(req),
        Provider::QoderOauth => cli::current_qoder(req).await,
        Provider::AgyOauth => {
            // The official /usage command reports the current slot, not a
            // login identifier. Never read Google's keychain for a label.
            let quota = cli::agy().await?;
            let mut entry = Entry::new(
                req,
                "active".into(),
                "Antigravity CLI".into(),
                None,
                Credential::Current,
            )?;
            entry.profile.attempted_at = Some(quota.fetched_at);
            entry.profile.quota = Some(quota);
            Ok(entry)
        }
        _ => Err(AuthError::InvalidRequest),
    }
}

fn same(expected: &Entry, actual: &Entry) -> Result<()> {
    if expected.same_user(actual) {
        Ok(())
    } else {
        Err(AuthError::DifferentAccount)
    }
}

pub(super) async fn query(entry: &mut Entry) -> Result<(Quota, Option<String>)> {
    let req = request_for(entry);
    match req.provider {
        Provider::CodexOauth => {
            let (current, access, workspace) = codex(&req)?;
            same(entry, &current)?;
            quota::codex(&access, Some(&workspace)).await
        }
        Provider::ClaudeOfficial => {
            let (current, oauth) = current_claude(&req)?;
            same(entry, &current)?;
            quota::claude(&required(&oauth["accessToken"])?).await
        }
        Provider::StepcodeOauth => {
            let (current, key) = step(&req)?;
            same(entry, &current)?;
            quota::step(&key, entry.profile.region).await
        }
        Provider::AgyOauth => Ok((cli::agy().await?, None)),
        Provider::WorkbuddyAccount | Provider::CodebuddyOauth => {
            let (current, info) = buddy(&req)?;
            same(entry, &current)?;
            let enterprise = field(&info["account"]["enterpriseId"]);
            let data = if req.provider == Provider::WorkbuddyAccount {
                let path = workbuddy_root(req.region).join("wbipc/endpoint.json");
                let raw = workbuddy::fetch_summary(&path, enterprise.is_some())
                    .await
                    .map_err(|e| match e {
                        workbuddy::FetchError::NotRunning => AuthError::ClientRequired,
                        workbuddy::FetchError::NotSignedIn => AuthError::NotSignedIn,
                        workbuddy::FetchError::Failed(_) => AuthError::Unavailable,
                    })?;
                // WBIPC uses the currently signed-in identity. Discard the
                // result if the user changed accounts while it was in flight.
                same(entry, &buddy(&req)?.0)?;
                serde_json::from_slice(&raw).map_err(|_| AuthError::InvalidResponse)?
            } else {
                codebuddy_usage(&info, enterprise.as_deref()).await?
            };
            buddy_limits(&data, enterprise.is_some())
        }
        Provider::GrokbuildDesktopAccount | Provider::QoderOauth => {
            let current = connect(&req).await?;
            same(entry, &current)?;
            entry.profile.plan = current.profile.plan;
            entry.profile.login = current.profile.login;
            Err(AuthError::NoQuota)
        }
        _ => Err(AuthError::InvalidRequest),
    }
}

fn codex(req: &LoginRequest) -> Result<(Entry, String, String)> {
    let data = read_json(&config::get_codex_config_dir().join("auth.json"))?;
    let tokens = &data["tokens"];
    if tokens["access_token"].as_str().is_none() {
        return Err(AuthError::NotSignedIn);
    }
    let (entry, workspace) = device::codex_entry(req, tokens, true)?;
    Ok((entry, required(&tokens["access_token"])?, workspace))
}

fn current_claude(req: &LoginRequest) -> Result<(Entry, Value)> {
    let root = config::get_claude_config_dir();
    let profile =
        if root.join(".claude.json").is_file() || root != config::get_home_dir().join(".claude") {
            root.join(".claude.json")
        } else {
            config::get_home_dir().join(".claude.json")
        };
    let account = read_json(&profile)?["oauthAccount"].clone();
    let oauth = cli::claude_oauth(&root)?;
    let entry = cli::claude_entry(req, account, oauth.clone(), true)?;
    Ok((entry, oauth))
}

fn step(req: &LoginRequest) -> Result<(Entry, String)> {
    let path = std::env::var_os("STEPCODE_AUTH_PATH")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| config::get_home_dir().join(".stepcode/auth.json"));
    let data = read_json(&path)?;
    let step = &data["step"];
    if step["type"] != "oauth" {
        return Err(AuthError::NotSignedIn);
    }
    let oversea = step["profile"] == "step_plan_oversea";
    if oversea != (req.region == Region::Global) {
        return Err(AuthError::DifferentAccount);
    }
    let uid = required(&step["uid"])?;
    let access = required(&step["access"])?;
    Ok((
        Entry::new(req, uid.clone(), uid, None, Credential::Current)?,
        access,
    ))
}

fn grok_desktop(req: &LoginRequest) -> Result<Entry> {
    let root = std::env::var_os("CC_SWITCH_GROKBUILD_DESKTOP_USER_DATA_DIR")
        .map(PathBuf::from)
        .or_else(|| dirs::config_dir().map(|d| d.join("Cursor")))
        .ok_or(AuthError::ClientMissing)?;
    let db = Connection::open_with_flags(
        root.join("User/globalStorage/state.vscdb"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|_| AuthError::ClientMissing)?;
    let signed_in = db.query_row("SELECT EXISTS(SELECT 1 FROM ItemTable WHERE key='cursorAuth/accessToken' AND length(value)>0)", [], |row| row.get::<_,bool>(0))
        .map_err(|_| AuthError::InvalidResponse)?;
    if !signed_in {
        return Err(AuthError::NotSignedIn);
    }
    let get = |key: &str| -> Option<String> {
        db.query_row("SELECT value FROM ItemTable WHERE key=?1", [key], |row| {
            row.get::<_, String>(0)
        })
        .optional()
        .ok()
        .flatten()
        .filter(|s| !s.is_empty())
    };
    let email = get("cursorAuth/cachedEmail").ok_or(AuthError::NotSignedIn)?;
    let identity = get("adminSettings.cachedAuthId").unwrap_or_else(|| email.clone());
    Entry::new(
        req,
        identity,
        email,
        get("cursorAuth/stripeMembershipType"),
        Credential::Current,
    )
}

fn buddy_dir() -> PathBuf {
    std::env::var_os("CC_SWITCH_CODEBUDDY_AUTH_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let root = if cfg!(windows) {
                dirs::data_local_dir()
            } else {
                dirs::data_dir()
            };
            root.unwrap_or_else(config::get_home_dir)
                .join("CodeBuddyExtension/Data/Public/auth")
        })
}

fn workbuddy_root(region: Region) -> PathBuf {
    match region {
        Region::Cn => config::client_dir("WORKBUDDY_CONFIG_DIR", ".workbuddy"),
        Region::Global => config::client_dir("WORKBUDDY_AI_CONFIG_DIR", ".workbuddy-ai"),
    }
}

fn buddy(req: &LoginRequest) -> Result<(Entry, Value)> {
    let work = req.provider == Provider::WorkbuddyAccount;
    let mut dir = buddy_dir();
    let filename = if work {
        let name = if req.region == Region::Cn {
            "workbuddy-desktop.info"
        } else {
            "workbuddy-desktop-ai.info"
        };
        let local = workbuddy_root(req.region).join("auth");
        if ["", ".logged-out", ".migrated"]
            .iter()
            .any(|suffix| local.join(format!("{name}{suffix}")).exists())
        {
            dir = local;
        }
        name
    } else {
        "Tencent-Cloud.coding-copilot.info"
    };
    if dir.join(format!("{filename}.logged-out")).exists() {
        return Err(AuthError::NotSignedIn);
    }
    let info = read_json(&dir.join(filename))?;
    let account = &info["account"];
    let id = field(&account["uid"])
        .or_else(|| field(&account["uin"]))
        .ok_or(AuthError::NotSignedIn)?;
    let mut label = field(&account["nickname"]);
    let mut plan = field(&account["type"]);
    let identity = if work {
        if let Ok(snapshot) =
            read_json(&workbuddy_root(req.region).join("storage/skeleton/account-snapshot.json"))
        {
            let user = &snapshot["primary"];
            if field(&user["uid"]).as_ref() == Some(&id) {
                label = field(&user["nickname"]).or(label);
                plan = field(&user["editionType"]).or(plan);
            }
        }
        id.clone()
    } else {
        if info["auth"]["accessToken"].as_str().is_none() {
            return Err(AuthError::NotSignedIn);
        }
        format!("{}:{id}", codebuddy_domain(&info)?)
    };
    Ok((
        Entry::new(
            req,
            identity,
            label.unwrap_or(id),
            plan,
            Credential::Current,
        )?,
        info,
    ))
}

pub(super) fn codebuddy_domain(info: &Value) -> Result<String> {
    let host = required(&info["auth"]["domain"])?
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if !host
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        || ![
            "codebuddy.cn",
            "codebuddy.ai",
            "workbuddy.cn",
            "copilot.tencent.com",
            "copilot.qq.com",
        ]
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")))
    {
        return Err(AuthError::InvalidResponse);
    }
    Ok(host)
}

async fn codebuddy_usage(info: &Value, enterprise: Option<&str>) -> Result<Value> {
    let domain = codebuddy_domain(info)?;
    let path = if enterprise.is_some() {
        workbuddy::ENTERPRISE_USAGE_PATH
    } else {
        workbuddy::SUMMARY_PATH
    };
    let mut request = client()?
        .post(format!("https://{domain}{path}"))
        .bearer_auth(required(&info["auth"]["accessToken"])?)
        .header("X-Domain", domain)
        .header("X-User-Id", required(&info["account"]["uid"])?)
        .header("X-Product", "SaaS")
        .header("Accept", "application/json");
    if let Some(id) = enterprise {
        request = request
            .header("X-Enterprise-Id", id)
            .header("X-Tenant-Id", id);
    }
    json(request.json(&json!({}))).await
}

pub(super) fn buddy_limits(body: &Value, enterprise: bool) -> Result<(Quota, Option<String>)> {
    if number(&body["code"]).is_some_and(|v| v != 0.0) {
        return Err(AuthError::Unavailable);
    }
    let data = &body["data"];
    let mut limit = if enterprise {
        let total = number(&data["limitNum"])
            .or_else(|| number(&data["limit_num"]))
            .ok_or(AuthError::NoQuota)?;
        if total < 0.0 {
            Limit {
                name: "credits".into(),
                unlimited: true,
                ..Default::default()
            }
        } else {
            let used = number(&data["credit"])
                .or_else(|| number(&data["used_num"]))
                .ok_or(AuthError::InvalidResponse)?;
            Limit::balance("credits", (total - used).max(0.0), Some(total), "credits")
        }
    } else {
        let packages = data["Packages"].as_array().ok_or(AuthError::NoQuota)?;
        if packages.is_empty() {
            return Err(AuthError::NoQuota);
        }
        let mut total = 0.0;
        let mut remaining = 0.0;
        for package in packages {
            total += number(&package["CycleTotalCapacity"]).ok_or(AuthError::InvalidResponse)?;
            remaining +=
                number(&package["CycleRemainCapacity"]).ok_or(AuthError::InvalidResponse)?;
        }
        Limit::balance("credits", remaining, Some(total), "credits")
    };
    limit.resets_at =
        timestamp(&data["cycleEndTime"]).or_else(|| timestamp(&data["cycle_end_time"]));
    Ok((
        Quota::new(vec![limit])?,
        field(&data["SubscriptionPackageName"]),
    ))
}
