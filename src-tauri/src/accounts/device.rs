//! Device grants used by CC Switch's Copilot, Codex, xAI, Kimi and Step
//! integrations. Polling and refresh credentials stay on the Rust side.
use super::{http::*, model::*, Instructions};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use reqwest::RequestBuilder;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::time::{sleep, timeout};

pub(super) const CODEX_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const CODEX_TOKEN: &str = "https://auth.openai.com/oauth/token";
const XAI_ID: &str = "b1a00492-073a-47ea-816f-4c329264a828";
const XAI_SCOPE: &str = "openid profile email offline_access grok-cli:access api:access";
const KIMI_ID: &str = "17e5f671-d194-4dfb-9706-5516cb48c098";
const GITHUB_USER_AGENT: &str = "GitHubCopilotChat/0.38.2";

pub(super) fn normalize(req: &mut LoginRequest) -> Result<()> {
    if req.provider == Provider::GithubCopilot {
        let raw = req
            .github_domain
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let domain = raw
            .strip_prefix("https://")
            .unwrap_or(&raw)
            .trim_end_matches('/');
        let domain = if domain.is_empty() {
            "github.com"
        } else {
            domain
        };
        if domain.len() > 253
            || !domain.contains('.')
            || domain.parse::<std::net::IpAddr>().is_ok()
            || domain.split('.').any(|part| {
                part.is_empty()
                    || part.len() > 63
                    || part.starts_with('-')
                    || part.ends_with('-')
                    || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
            || trusted_url(&format!("https://{domain}"), &[domain]).is_err()
        {
            return Err(AuthError::InvalidRequest);
        }
        req.github_domain = Some(domain.to_owned());
    } else {
        req.github_domain = None;
    }
    if !matches!(
        req.provider,
        Provider::KimiOauth
            | Provider::StepcodeOauth
            | Provider::QoderOauth
            | Provider::WorkbuddyAccount
    ) {
        req.region = Region::Cn;
    }
    Ok(())
}

pub(super) fn github_api(domain: &str) -> String {
    if domain == "github.com" {
        "https://api.github.com".into()
    } else {
        format!("https://{domain}/api/v3")
    }
}

pub(super) fn github(req: RequestBuilder, token: &str) -> RequestBuilder {
    req.header("Authorization", format!("token {token}"))
        .header("User-Agent", GITHUB_USER_AGENT)
        .header("Accept", "application/json")
        .header("editor-version", "vscode/1.110.1")
        .header("editor-plugin-version", "copilot-chat/0.38.2")
        .header("x-github-api-version", "2025-10-01")
}

pub(super) fn kimi_hosts(region: Region) -> (&'static str, &'static str) {
    match region {
        Region::Cn => ("https://auth.kimi.com", "https://api.kimi.com/coding/v1"),
        Region::Global => ("https://auth.kimi.ai", "https://api.kimi.ai/coding/v1"),
    }
}

pub(super) fn kimi(req: RequestBuilder, device: &str) -> RequestBuilder {
    req.header("X-Msh-Platform", "kimi_code_cli")
        .header("X-Msh-Version", env!("CARGO_PKG_VERSION"))
        .header("X-Msh-Device-Id", device)
        .header("X-Msh-Device-Name", "CC Switch Lite")
        .header(
            "X-Msh-Device-Model",
            format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        )
        .header("X-Msh-Os-Version", std::env::consts::OS)
}

async fn xai_endpoints() -> Result<(String, String)> {
    let doc = json(client()?.get("https://auth.x.ai/.well-known/openid-configuration")).await?;
    if doc["issuer"] != "https://auth.x.ai" {
        return Err(AuthError::InvalidResponse);
    }
    let parse = |key: &str| {
        Ok::<String, AuthError>(trusted_url(&required(&doc[key])?, &["auth.x.ai"])?.into())
    };
    Ok((
        parse("device_authorization_endpoint")?,
        parse("token_endpoint")?,
    ))
}

// Only use claims to label and partition sessions received directly from
// the provider. Actual quota access is checked by the provider on every request.
pub(super) fn claims(jwt: &str) -> Option<Value> {
    let encoded = jwt.split('.').nth(1)?.trim_end_matches('=');
    let body = URL_SAFE_NO_PAD.decode(encoded).ok()?;
    serde_json::from_slice(&body).ok()
}

fn tokens(data: &Value) -> Result<Tokens> {
    let access = required(&data["access_token"])?;
    let declared = number(&data["expires_in"])
        .filter(|n| (1.0..=31_536_000.0).contains(n))
        .map(|n| now() + (n * 1000.0) as i64);
    let exp = claims(&access).and_then(|jwt| timestamp(&jwt["exp"]));
    Ok(Tokens {
        access,
        refresh: field(&data["refresh_token"]),
        expires_at: exp.or(declared),
        ..Default::default()
    })
}

fn workspace(claims: &Value) -> Option<String> {
    field(&claims["https://api.openai.com/auth"]["chatgpt_account_id"])
        .or_else(|| field(&claims["chatgpt_account_id"]))
}

pub(super) fn codex_entry(
    req: &LoginRequest,
    data: &Value,
    linked: bool,
) -> Result<(Entry, String)> {
    let mut token = tokens(data)?;
    let access = claims(&token.access).unwrap_or_default();
    let id = data["id_token"]
        .as_str()
        .and_then(claims)
        .unwrap_or_default();
    let user = field(&id["sub"])
        .or_else(|| field(&access["sub"]))
        .ok_or(AuthError::InvalidResponse)?;
    let account = workspace(&id)
        .or_else(|| workspace(&access))
        .or_else(|| field(&data["account_id"]))
        .ok_or(AuthError::InvalidResponse)?;
    if workspace(&access).is_some_and(|other| other != account)
        || field(&data["account_id"]).is_some_and(|other| other != account)
    {
        return Err(AuthError::DifferentAccount);
    }
    let login = field(&id["email"])
        .or_else(|| field(&access["https://api.openai.com/profile"]["email"]))
        .unwrap_or_else(|| user.clone());
    let plan = field(&id["https://api.openai.com/auth"]["chatgpt_plan_type"]);
    token.workspace = Some(account.clone());
    let credential = if linked {
        Credential::Current
    } else {
        if token.refresh.is_none() || id["sub"].as_str().is_none() {
            return Err(AuthError::InvalidResponse);
        }
        Credential::Owned(token)
    };
    // Preserve the workspace as a separate value for the API header. The
    // internal deduplication key must not be parsed to build a request.
    let identity = json!([user, account]).to_string();
    Ok((Entry::new(req, identity, login, plan, credential)?, account))
}

pub(super) async fn exchange_codex(
    req: &LoginRequest,
    code: &str,
    verifier: &str,
    redirect: &str,
) -> Result<Entry> {
    exchange_at(req, client()?.post(CODEX_TOKEN), code, verifier, redirect).await
}

pub(super) async fn exchange_at(
    req: &LoginRequest,
    request: RequestBuilder,
    code: &str,
    verifier: &str,
    redirect: &str,
) -> Result<Entry> {
    let data = json(form(
        request.header("User-Agent", "cc-switch-codex-oauth"),
        &[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect),
            ("client_id", CODEX_ID),
            ("code_verifier", verifier),
        ],
    ))
    .await?;
    codex_entry(req, &data, false).map(|(entry, _)| entry)
}

async fn identify(req: &LoginRequest, data: &Value, device_id: &str) -> Result<Entry> {
    let mut token = tokens(data)?;
    let (identity, name, plan) = match req.provider {
        Provider::GithubCopilot => {
            let api = github_api(
                req.github_domain
                    .as_deref()
                    .ok_or(AuthError::InvalidRequest)?,
            );
            let user = json(github(client()?.get(format!("{api}/user")), &token.access)).await?;
            (required(&user["id"])?, required(&user["login"])?, None)
        }
        Provider::KimiOauth => {
            let api = kimi_hosts(req.region).1;
            token.device = Some(device_id.to_owned());
            let user = json(
                kimi(client()?.get(format!("{api}/me")), device_id).bearer_auth(&token.access),
            )
            .await?;
            let id = field(&user["user_id"])
                .or_else(|| field(&user["id"]))
                .ok_or(AuthError::InvalidResponse)?;
            let label = field(&user["nickname"]).unwrap_or_else(|| id.clone());
            (id, label, field(&user["user_level_name"]))
        }
        Provider::XaiOauth => {
            let jwt = data["id_token"]
                .as_str()
                .and_then(claims)
                .or_else(|| claims(&token.access))
                .ok_or(AuthError::InvalidResponse)?;
            let id = required(&jwt["sub"])?;
            let name = ["email", "preferred_username", "name"]
                .iter()
                .find_map(|k| field(&jwt[*k]))
                .unwrap_or_else(|| id.clone());
            (id, name, None)
        }
        _ => return Err(AuthError::InvalidRequest),
    };
    Entry::new(req, identity, name, plan, Credential::Owned(token))
}

pub(super) struct DeviceGrant<'a> {
    pub start: RequestBuilder,
    pub token: RequestBuilder,
    pub client_id: &'a str,
    pub hosts: Vec<&'a str>,
}

pub(super) async fn authorize(
    req: &LoginRequest,
    publish: &impl Fn(Instructions) -> Result<()>,
) -> Result<Entry> {
    let http = client()?;
    let device_id = uuid::Uuid::new_v4().to_string();
    let domain = req.github_domain.as_deref().unwrap_or("github.com");
    let (start, token_url, client_id, hosts) = match req.provider {
        Provider::CodexOauth => (
            http.post("https://auth.openai.com/api/accounts/deviceauth/usercode")
                .header("User-Agent", "cc-switch-codex-oauth")
                .json(&json!({"client_id": CODEX_ID})),
            "https://auth.openai.com/api/accounts/deviceauth/token".into(),
            CODEX_ID,
            vec!["auth.openai.com"],
        ),
        Provider::GithubCopilot => {
            let id = if domain == "github.com" {
                "Iv1.b507a08c87ecfe98"
            } else {
                "Ov23li8tweQw6odWQebz"
            };
            (
                form(
                    http.post(format!("https://{domain}/login/device/code"))
                        .header("User-Agent", GITHUB_USER_AGENT),
                    &[("client_id", id), ("scope", "read:user")],
                ),
                format!("https://{domain}/login/oauth/access_token"),
                id,
                vec![domain],
            )
        }
        Provider::KimiOauth => {
            let (auth, _) = kimi_hosts(req.region);
            (
                form(
                    kimi(
                        http.post(format!("{auth}/api/oauth/device_authorization")),
                        &device_id,
                    ),
                    &[("client_id", KIMI_ID)],
                ),
                format!("{auth}/api/oauth/token"),
                KIMI_ID,
                vec![
                    "auth.kimi.com",
                    "auth.kimi.ai",
                    "kimi.com",
                    "kimi.ai",
                    "www.kimi.com",
                    "www.kimi.ai",
                ],
            )
        }
        Provider::XaiOauth => {
            let (device, token) = xai_endpoints().await?;
            (
                form(
                    http.post(device),
                    &[("client_id", XAI_ID), ("scope", XAI_SCOPE)],
                ),
                token,
                XAI_ID,
                vec!["auth.x.ai", "accounts.x.ai", "x.ai", "grok.com"],
            )
        }
        Provider::StepcodeOauth => return step(req, publish).await,
        _ => return Err(AuthError::InvalidRequest),
    };
    let endpoints = DeviceGrant {
        start,
        token: http.post(token_url),
        client_id,
        hosts,
    };
    let data = poll_grant(req.provider, &device_id, endpoints, publish).await?;
    if req.provider == Provider::CodexOauth {
        exchange_codex(
            req,
            &required(&data["authorization_code"])?,
            &required(&data["code_verifier"])?,
            "https://auth.openai.com/deviceauth/callback",
        )
        .await
    } else {
        identify(req, &data, &device_id).await
    }
}

pub(super) async fn poll_grant(
    provider: Provider,
    device_id: &str,
    endpoints: DeviceGrant<'_>,
    publish: &impl Fn(Instructions) -> Result<()>,
) -> Result<Value> {
    let DeviceGrant {
        start,
        token,
        client_id,
        hosts,
    } = endpoints;
    let initial = json(start).await?;
    let codex = provider == Provider::CodexOauth;
    let id = required(
        &initial[if codex {
            "device_auth_id"
        } else {
            "device_code"
        }],
    )?;
    let code = required(&initial["user_code"])?;
    if id.len() > 8192 || code.len() > 128 || code.chars().any(char::is_control) {
        return Err(AuthError::InvalidResponse);
    }
    let lifetime = number(&initial["expires_in"])
        .unwrap_or(900.0)
        .clamp(1.0, 900.0) as u64;
    let mut interval = number(&initial["interval"])
        .unwrap_or(5.0)
        .ceil()
        .clamp(1.0, 60.0) as u64;
    let url = if codex {
        "https://auth.openai.com/codex/device".into()
    } else {
        field(&initial["verification_uri_complete"])
            .or_else(|| field(&initial["verification_uri"]))
            .ok_or(AuthError::InvalidResponse)?
    };
    let url = trusted_url(&url, &hosts)?;
    publish(Instructions {
        url: url.into(),
        code: Some(code.clone()),
        lifetime,
    })?;
    let poll = async {
        loop {
            sleep(Duration::from_secs(interval)).await;
            let mut post = token.try_clone().ok_or(AuthError::InvalidRequest)?;
            let request = if codex {
                post.header("User-Agent", "cc-switch-codex-oauth")
                    .json(&json!({"device_auth_id": id, "user_code": code}))
            } else {
                if provider == Provider::KimiOauth {
                    post = kimi(post, device_id);
                }
                if provider == Provider::GithubCopilot {
                    post = post.header("User-Agent", GITHUB_USER_AGENT);
                }
                form(
                    post,
                    &[
                        ("client_id", client_id),
                        ("device_code", &id),
                        ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                    ],
                )
            };
            let (status, data) = match response(request).await {
                Err(AuthError::Network) => {
                    interval = (interval + 3).min(60);
                    continue;
                }
                res => res?,
            };
            match data["error"].as_str() {
                Some("authorization_pending") => continue,
                Some("slow_down") => {
                    interval = (interval + 5).min(60);
                    continue;
                }
                Some("expired_token" | "invalid_grant") => return Err(AuthError::Expired),
                Some("access_denied") => return Err(AuthError::Denied),
                _ if codex && matches!(status, 403 | 404) => continue,
                Some(_) => return Err(AuthError::Unavailable),
                None => check(status)?,
            }
            return Ok(data);
        }
    };
    timeout(Duration::from_secs(lifetime), poll)
        .await
        .map_err(|_| AuthError::Expired)?
}

async fn step(req: &LoginRequest, publish: &impl Fn(Instructions) -> Result<()>) -> Result<Entry> {
    let (base, profile) = match req.region {
        Region::Cn => ("https://platform.stepfun.com", "step_plan"),
        Region::Global => ("https://platform.stepfun.ai", "step_plan_oversea"),
    };
    let poll_token = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let api = format!("{base}/api/stdhttp/v1/cli-login");
    let http = client()?;
    let body = json!({"origin":base, "profile":profile, "client":{
        "name":"stepcode","version":"0.1.9","platform":format!("{}-{}", std::env::consts::OS,std::env::consts::ARCH)
    }});
    let init = json(
        http.post(format!("{api}/init"))
            .bearer_auth(&poll_token)
            .json(&body),
    )
    .await?;
    let id = required(&init["flow_id"])?;
    if id.len() > 128
        || id == "."
        || id == ".."
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err(AuthError::InvalidResponse);
    }
    let interval = number(&init["poll_interval_sec"])
        .unwrap_or(5.0)
        .ceil()
        .clamp(1.0, 60.0) as u64;
    let lifetime = ((timestamp(&init["expires_at"]).ok_or(AuthError::InvalidResponse)? - now())
        / 1000)
        .clamp(1, 900) as u64;
    publish(Instructions {
        url: format!("{base}/cli-login-remote?flow_id={id}"),
        code: None,
        lifetime,
    })?;
    timeout(Duration::from_secs(lifetime), async {
        loop {
            sleep(Duration::from_secs(interval)).await;
            let body = json(
                http.get(format!("{api}/poll/{id}"))
                    .bearer_auth(&poll_token),
            )
            .await?;
            match body["state"].as_str() {
                Some("pending") => continue,
                Some("failed") => return Err(AuthError::Denied),
                Some("ready") => {
                    let access = required(&body["credential"]["api_key"])?;
                    let uid = field(&body["uid"]);
                    let identity = uid
                        .clone()
                        .unwrap_or_else(|| format!("{:x}", Sha256::digest(access.as_bytes())));
                    return Entry::new(
                        req,
                        identity,
                        uid.unwrap_or_else(|| "Step Code".into()),
                        None,
                        Credential::Owned(Tokens {
                            access,
                            ..Default::default()
                        }),
                    );
                }
                _ => return Err(AuthError::InvalidResponse),
            }
        }
    })
    .await
    .map_err(|_| AuthError::Expired)?
}

pub(super) async fn refresh(entry: &mut Entry) -> Result<()> {
    let Credential::Owned(old) = &entry.credential else {
        return Err(AuthError::Reauthorize);
    };
    let refresh = old.refresh.as_deref().ok_or(AuthError::Reauthorize)?;
    let http = client()?;
    let (request, id, scope) = match entry.profile.provider {
        Provider::CodexOauth => (
            http.post(CODEX_TOKEN)
                .header("User-Agent", "cc-switch-codex-oauth"),
            CODEX_ID,
            Some("openid profile email"),
        ),
        Provider::XaiOauth => (http.post(xai_endpoints().await?.1), XAI_ID, Some(XAI_SCOPE)),
        Provider::KimiOauth => {
            let url = format!("{}/api/oauth/token", kimi_hosts(entry.profile.region).0);
            (
                kimi(
                    http.post(url),
                    old.device.as_deref().ok_or(AuthError::Reauthorize)?,
                ),
                KIMI_ID,
                None,
            )
        }
        _ => return Err(AuthError::Reauthorize),
    };
    let mut params = vec![
        ("grant_type", "refresh_token"),
        ("client_id", id),
        ("refresh_token", refresh),
    ];
    if let Some(scope) = scope {
        params.push(("scope", scope));
    }
    let (status, data) = response(form(request, &params)).await?;
    if matches!(
        data["error"].as_str(),
        Some(
            "invalid_grant"
                | "invalid_token"
                | "refresh_token_reused"
                | "refresh_token_expired"
                | "refresh_token_invalid"
        )
    ) {
        return Err(AuthError::Reauthorize);
    }
    check(status)?;
    accept_refresh(entry, &data)
}

pub(super) fn accept_refresh(entry: &mut Entry, data: &Value) -> Result<()> {
    let Credential::Owned(old) = &entry.credential else {
        return Err(AuthError::Reauthorize);
    };
    let mut updated = tokens(data)?;
    if let Some(subject) = data["id_token"]
        .as_str()
        .and_then(claims)
        .and_then(|v| field(&v["sub"]))
    {
        let identity = match &old.workspace {
            Some(workspace) => json!([subject, workspace]).to_string(),
            None => subject,
        };
        if matches!(
            entry.profile.provider,
            Provider::CodexOauth | Provider::XaiOauth
        ) && identity != entry.identity
        {
            return Err(AuthError::DifferentAccount);
        }
    }
    if let Some(expected) = &old.workspace {
        for jwt in [data["id_token"].as_str(), Some(&updated.access)]
            .into_iter()
            .flatten()
            .filter_map(claims)
        {
            if workspace(&jwt).is_some_and(|account| account != *expected) {
                return Err(AuthError::DifferentAccount);
            }
        }
    }
    if updated.refresh.is_none() {
        updated.refresh.clone_from(&old.refresh);
    }
    updated.workspace.clone_from(&old.workspace);
    updated.device.clone_from(&old.device);
    entry.credential = Credential::Owned(updated);
    Ok(())
}
