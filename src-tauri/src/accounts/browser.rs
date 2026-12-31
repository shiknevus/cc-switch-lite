//! PKCE loopback sign-in for ChatGPT and DeepSeek Harness. Adapted from
//! codex_oauth_auth/browser.rs and services/dsh_account.rs in CC Switch.
use super::{device, http::*, model::*, Instructions};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use url::Url;

const CODEX_REDIRECT: &str = "http://localhost:1455/auth/callback";
pub(super) const DEEPSEEK: &str = "https://platform.deepseek.com";

// Dropping the login future closes its listener. A pending DeepSeek grant
// additionally has a server-side cancellation endpoint.
struct PendingDeepSeek(Option<reqwest::RequestBuilder>);

impl Drop for PendingDeepSeek {
    fn drop(&mut self) {
        if let (Some(request), Ok(runtime)) = (self.0.take(), tokio::runtime::Handle::try_current())
        {
            runtime.spawn(async move {
                let _ = platform(request.timeout(Duration::from_secs(5))).await;
            });
        }
    }
}

pub(super) fn open(url: &str) -> Result<()> {
    let parsed = Url::parse(url).map_err(|_| AuthError::Browser)?;
    if parsed.scheme() != "https" || parsed.host_str().is_none() {
        return Err(AuthError::Browser);
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
        let wide: Vec<u16> = parsed.as_str().encode_utf16().chain([0]).collect();
        // SAFETY: the canonical HTTPS URL is NUL-terminated and lives until return.
        let rc = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                std::ptr::null(),
                wide.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if (rc as isize) <= 32 {
            return Err(AuthError::Browser);
        }
    }
    #[cfg(not(windows))]
    {
        let program = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        let mut child = std::process::Command::new(program)
            .arg(parsed.as_str())
            .spawn()
            .map_err(|_| AuthError::Browser)?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
    Ok(())
}

fn random() -> String {
    let mut bytes = Vec::with_capacity(32);
    bytes.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    bytes.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    URL_SAFE_NO_PAD.encode(bytes)
}

pub(super) fn callback(raw: &str, path: &str, state: &str) -> Option<Result<String>> {
    let mut request = raw.lines().next()?.split_whitespace();
    if request.next()? != "GET" {
        return None;
    }
    let (route, query) = request.next()?.split_once('?')?;
    if route != path || !request.next()?.starts_with("HTTP/1.") {
        return None;
    }
    let mut params = HashMap::new();
    for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
        if params.insert(k, v).is_some() {
            return None;
        }
    }
    if params.get("state")? != state {
        return None;
    }
    match (params.get("code"), params.get("error")) {
        (Some(code), None) if !code.is_empty() => Some(Ok(code.to_string())),
        (None, Some(_)) => Some(Err(AuthError::Denied)),
        _ => None,
    }
}

async fn read_callback(socket: &mut TcpStream, path: &str, state: &str) -> Option<Result<String>> {
    let mut head = Vec::new();
    let mut buf = [0u8; 1024];
    loop {
        let read = socket.read(&mut buf).await.ok()?;
        if read == 0 || head.len() + read > 16384 {
            return None;
        }
        head.extend_from_slice(&buf[..read]);
        if head.windows(4).any(|s| s == b"\r\n\r\n") {
            break;
        }
    }
    let result = callback(std::str::from_utf8(&head).ok()?, path, state);
    let (status, message) = match &result {
        Some(Ok(_)) => (
            "200 OK",
            "已收到授权，请返回 CC Switch Lite 查看结果。\nAuthorization received. Return to CC Switch Lite to check the result.",
        ),
        Some(Err(_)) => (
            "403 Forbidden",
            "授权已拒绝，请返回 CC Switch Lite。\nAuthorization declined. Return to CC Switch Lite.",
        ),
        None => (
            "400 Bad Request",
            "回调无效，请返回原登录页面。\nInvalid callback. Return to the original sign-in page.",
        ),
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{message}",
        message.len()
    );
    let _ = socket.write_all(response.as_bytes()).await;
    result
}

pub(super) async fn wait_callback(
    listener: TcpListener,
    path: &str,
    state: &str,
) -> Result<String> {
    loop {
        let (mut socket, _) = listener.accept().await.map_err(|_| AuthError::Network)?;
        if let Ok(Some(result)) = timeout(
            Duration::from_secs(2),
            read_callback(&mut socket, path, state),
        )
        .await
        {
            return result;
        }
    }
}

pub(super) async fn platform(request: reqwest::RequestBuilder) -> Result<Value> {
    let data = json(
        request
            .header("x-client-platform", "web")
            .header("x-client-bundle-id", "")
            .header("x-client-locale", "zh_CN")
            .header(
                "x-client-timezone-offset",
                chrono::Local::now().offset().local_minus_utc().to_string(),
            ),
    )
    .await?;
    match data["code"].as_i64() {
        Some(0) if data["data"]["biz_code"].as_i64().unwrap_or(0) == 0 => {
            Ok(data["data"]["biz_data"].clone())
        }
        Some(40003) => Err(AuthError::Reauthorize),
        _ => Err(AuthError::Unavailable),
    }
}

pub(super) async fn authorize(
    req: &LoginRequest,
    publish: &impl Fn(Instructions) -> Result<()>,
) -> Result<Entry> {
    let verifier = random();
    let state = random();
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let http = client()?;
    match req.provider {
        Provider::CodexOauth => {
            let listener = TcpListener::bind(("127.0.0.1", 1455))
                .await
                .map_err(|_| AuthError::PortBusy)?;
            let mut url = Url::parse("https://auth.openai.com/oauth/authorize").unwrap();
            url.query_pairs_mut().extend_pairs([
                ("response_type", "code"),
                ("client_id", device::CODEX_ID),
                ("redirect_uri", CODEX_REDIRECT),
                (
                    "scope",
                    "openid profile email offline_access api.connectors.read api.connectors.invoke",
                ),
                ("code_challenge", &challenge),
                ("code_challenge_method", "S256"),
                ("state", &state),
                ("id_token_add_organizations", "true"),
                ("codex_cli_simplified_flow", "true"),
                ("originator", "codex_cli_rs"),
            ]);
            publish(Instructions {
                url: url.into(),
                code: None,
                lifetime: 900,
            })?;
            let code = wait_callback(listener, "/auth/callback", &state).await?;
            device::exchange_codex(req, &code, &verifier, CODEX_REDIRECT).await
        }
        Provider::DshAccount => {
            let listener = TcpListener::bind(("127.0.0.1", 0))
                .await
                .map_err(|_| AuthError::PortBusy)?;
            let address = listener.local_addr().map_err(|_| AuthError::PortBusy)?;
            let redirect = format!("http://{address}/oauth/callback");
            let init = platform(http.post(format!("{DEEPSEEK}/auth-api/v0/dsh/auth_init")).json(&json!({
                "code_challenge": challenge, "code_challenge_method": "S256", "state": state,
                "redirect_uri": redirect, "locale": "zh_CN", "login_source": "web"
            }))).await?;
            let url = trusted_url(
                &required(&init["authorize_url"])?,
                &["platform.deepseek.com"],
            )?;
            if url.path() != "/dsh/authorize" || url.fragment().is_some() {
                return Err(AuthError::InvalidResponse);
            }
            let authorize_id = required(&init["authorize_id"])?;
            let mut pending = PendingDeepSeek(Some(
                http.post(format!("{DEEPSEEK}/auth-api/v0/dsh/auth_cancel"))
                    .json(&json!({"authorize_id": authorize_id, "code_verifier": verifier})),
            ));
            let lifetime = init["expires_in"].as_u64().unwrap_or(600).min(600);
            publish(Instructions {
                url: url.into(),
                code: None,
                lifetime,
            })?;
            let code = timeout(
                Duration::from_secs(lifetime),
                wait_callback(listener, "/oauth/callback", &state),
            )
            .await
            .map_err(|_| AuthError::Expired)??;
            let body = platform(http.post(format!("{DEEPSEEK}/auth-api/v0/dsh/auth_exchange")).json(&json!({
                "code": code, "code_verifier": verifier, "redirect_uri": redirect,
                "device_id": uuid::Uuid::new_v4().to_string(), "device_model": std::env::consts::ARCH,
                "os_version": std::env::consts::OS
            }))).await?;
            let token = required(&body["token"])?;
            pending.0 = None;
            let user = platform(
                http.get(format!("{DEEPSEEK}/auth-api/v0/users/current"))
                    .header("x-dsh-auth-token", &token),
            )
            .await?;
            let identity = required(&user["id"])?;
            let name = field(&user["id_profile"]["name"])
                .or_else(|| field(&user["email"]))
                .unwrap_or_else(|| identity.clone());
            Entry::new(
                req,
                identity,
                name,
                None,
                Credential::Owned(Tokens {
                    access: token,
                    ..Default::default()
                }),
            )
        }
        _ => Err(AuthError::InvalidRequest),
    }
}
