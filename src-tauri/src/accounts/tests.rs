use super::*;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn request(provider: Provider) -> LoginRequest {
    LoginRequest {
        provider,
        method: Method::DeviceCode,
        region: Region::Cn,
        target_id: None,
        github_domain: None,
    }
}

fn jwt(value: Value) -> String {
    format!("e30.{}.test", URL_SAFE_NO_PAD.encode(value.to_string()))
}

fn codex(user: &str, workspace: &str) -> Entry {
    let id = jwt(json!({"email":"person@example.com", "sub":user,
        "https://api.openai.com/auth":{"chatgpt_account_id":workspace}}));
    device::codex_entry(&request(Provider::CodexOauth),
        &json!({"id_token":id,"access_token":"secret-access-value","refresh_token":"secret-refresh-value"}),false).unwrap().0
}

#[test]
fn public_snapshot_excludes_secrets_and_roundtrips_accounts() {
    let dir = tempfile::tempdir().unwrap();
    let state = Accounts::new(dir.path());
    let mut inner = state.lock().unwrap();
    inner
        .store
        .update(|book| {
            book.connect(codex("user", "workspace"), None)?;
            book.preferences.auto_refresh = false;
            Ok(())
        })
        .unwrap();
    let public = serde_json::to_string(&inner.status(true).unwrap()).unwrap();
    assert!(public.contains("person@example.com"));
    for secret in [
        "secret-refresh-value",
        "secret-access-value",
        "workspace",
        "credential",
        "identity",
        "accessToken",
    ] {
        assert!(!public.contains(secret));
    }
    let file = dir.path().join("accounts-v1.dat");
    #[cfg(windows)]
    assert!(!String::from_utf8_lossy(&std::fs::read(&file).unwrap()).contains("secret-"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o077,
            0
        );
    }
    let reload = Store::load(dir.path());
    let book = reload.read().unwrap();
    assert!(!book.preferences.auto_refresh);
    assert_eq!(book.accounts.len(), 1);
    assert!(book.accounts[0].same_user(&codex("user", "workspace")));
    assert!(!codex("a:b", "c").same_user(&codex("a", "b:c")));
    assert!(
        matches!(&book.accounts[0].credential, Credential::Owned(t) if t.refresh.as_deref()==Some("secret-refresh-value"))
    );
}

#[test]
fn damaged_store_is_never_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts-v1.dat");
    std::fs::write(&path, b"not a valid account store").unwrap();
    let mut store = Store::load(dir.path());
    assert_eq!(store.update(|_| Ok(())), Err(AuthError::Storage));
    assert_eq!(std::fs::read(path).unwrap(), b"not a valid account store");
}

#[test]
fn shared_email_different_users_and_workspaces_are_distinct() {
    let mut book = store::Book::default();
    book.connect(codex("a", "team"), None).unwrap();
    book.connect(codex("b", "team"), None).unwrap();
    book.connect(codex("b", "personal"), None).unwrap();
    assert_eq!(
        book.selected_id.as_ref(),
        Some(&book.accounts[0].profile.id)
    );
    book.select(&book.accounts[2].profile.id.clone()).unwrap();
    let selected = book.selected_id.clone().unwrap();
    assert_eq!(
        book.connect(codex("a", "team"), Some(&selected)),
        Err(AuthError::DifferentAccount)
    );
    book.connect(codex("b", "personal"), Some(&selected))
        .unwrap();
    assert_eq!(book.accounts.len(), 3);
    assert_eq!(book.get(&selected).unwrap().generation, 1);
    book.remove(&selected).unwrap();
    assert_eq!(
        book.selected_id.as_ref(),
        Some(&book.accounts[0].profile.id)
    );
    assert_eq!(book.remove(&selected), Err(AuthError::InvalidRequest));
}

#[test]
fn island_keeps_the_chosen_account_and_skips_clients_with_only_plan_information() {
    let mut book = store::Book::default();
    let profile = Entry::new(
        &request(Provider::GrokbuildDesktopAccount),
        "user".into(),
        "desktop".into(),
        None,
        Credential::Current,
    )
    .unwrap();
    let desktop = profile.profile.id.clone();
    book.connect(profile, None).unwrap();
    assert_eq!(book.selected_id, None);
    assert_eq!(book.select(&desktop), Err(AuthError::InvalidRequest));
    book.connect(codex("a", "team"), None).unwrap();
    let first = book.selected_id.clone().unwrap();
    book.connect(codex("b", "personal"), None).unwrap();
    assert_eq!(book.selected_id, Some(first.clone()));
    book.remove(&first).unwrap();
    let second = book.selected_id.clone().unwrap();
    assert_eq!(second, book.accounts[1].profile.id);
    book.remove(&second).unwrap();
    assert_eq!(book.selected_id, None);
}

#[test]
fn a_refresh_cannot_overwrite_a_new_login_or_restore_a_removed_account() {
    let dir = tempfile::tempdir().unwrap();
    let state = Accounts::new(dir.path());
    let mut inner = state.lock().unwrap();
    let old = codex("a", "team");
    inner
        .store
        .update(|b| b.connect(old.clone(), None))
        .unwrap();
    inner
        .store
        .update(|b| b.connect(codex("a", "team"), None))
        .unwrap();
    assert_eq!(inner.commit_refresh(old.clone()), Err(AuthError::Cancelled));
    let fresh = inner
        .store
        .read()
        .unwrap()
        .get(&old.profile.id)
        .unwrap()
        .clone();
    inner.store.update(|b| b.remove(&old.profile.id)).unwrap();
    assert_eq!(inner.commit_refresh(fresh), Err(AuthError::Cancelled));
    assert!(inner.status(false).unwrap().accounts.is_empty());
}

#[test]
fn manual_only_and_fresh_cache_skip_automatic_queries() {
    let mut profile = codex("a", "team").profile;
    let mut prefs = Preferences::default();
    assert!(should_query(&profile, prefs, false, 1000));
    profile.attempted_at = Some(1000);
    assert!(!should_query(&profile, prefs, false, 300_999));
    assert!(should_query(&profile, prefs, false, 301_000));
    prefs.auto_refresh = false;
    assert!(!should_query(&profile, prefs, false, 401_000));
    assert!(should_query(&profile, prefs, true, 401_000));
    profile.error = Some(AuthError::Reauthorize);
    assert!(!should_query(
        &profile,
        Preferences::default(),
        false,
        501_000
    ));
}

#[test]
fn callback_requires_the_right_method_path_state_and_single_code() {
    let parse = |head| browser::callback(head, "/auth/callback", "xyz");
    for bad in [
        "POST /auth/callback?state=xyz&code=x HTTP/1.1",
        "GET /auth/callback?state=other&code=x HTTP/1.1",
        "GET /other?state=xyz&code=x HTTP/1.1",
        "GET /auth/callback?state=xyz&code=x&code=y HTTP/1.1",
        "GET /auth/callback?state=xyz&state=xyz&code=x HTTP/1.1",
        "GET /auth/callback?state=xyz&code=x&error=no HTTP/1.1",
    ] {
        assert!(parse(bad).is_none());
    }
    assert_eq!(
        parse("GET /auth/callback?state=xyz&code=a%2Bb HTTP/1.1"),
        Some(Ok("a+b".to_string()))
    );
    assert_eq!(
        parse("GET /auth/callback?state=xyz&error=denied HTTP/1.1"),
        Some(Err(AuthError::Denied))
    );
}

#[tokio::test]
async fn unrelated_requests_do_not_consume_loopback_login() {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(browser::wait_callback(listener, "/oauth/callback", "flow"));
    for (state, expected) in [("wrong", "400"), ("flow", "200")] {
        let mut socket = tokio::net::TcpStream::connect(addr).await.unwrap();
        socket.write_all(format!("GET /oauth/callback?state={state}&code=test-code HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes()).await.unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).await.unwrap();
        assert!(response.starts_with(&format!("HTTP/1.1 {expected}")));
        assert!(!response.contains("test-code"));
    }
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
        "test-code"
    );
    assert!(tokio::net::TcpListener::bind(addr).await.is_ok());
}

#[test]
fn pasted_cli_responses_are_bound_to_the_login_and_cannot_inject_lines() {
    const CLAUDE: &str = "https://claude.com/cai/oauth/authorize?state=abc&redirect_uri=http%3A%2F%2Flocalhost%3A1234%2Fcallback";
    const GOOGLE: &str = "https://accounts.google.com/o/oauth2/auth?redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&state=abc&response_type=code";
    let claude = Provider::ClaudeOfficial;
    let agy = Provider::AgyOauth;
    assert_eq!(
        cli::login_input(claude, CLAUDE, "abc123#abc").as_deref(),
        Some("abc123#abc")
    );
    assert_eq!(
        cli::login_input(
            claude,
            CLAUDE,
            "http://localhost:1234/callback?code=X&state=abc"
        )
        .as_deref(),
        Some("X#abc")
    );
    for bad in [
        "code#abc\nmore",
        "x#wrong",
        "http://localhost:8888/callback?code=X&state=abc",
        "http://other.test:1234/callback?state=abc&code=X",
        "http://localhost:1234/callback?code=X&state=abc&state=abc",
    ] {
        assert!(cli::login_input(claude, CLAUDE, bad).is_none());
    }
    assert!(cli::login_url(&request(agy), GOOGLE).is_some());
    for url in [
        GOOGLE.replace("accounts.google.com", "test.invalid"),
        GOOGLE.replace("antigravity.google", "test.invalid"),
        format!("{GOOGLE}&state=abc"),
    ] {
        assert!(cli::login_url(&request(agy), &url).is_none());
    }
    let reply = "https://antigravity.google/oauth-callback?state=abc&code=4%2Ftest";
    assert_eq!(cli::login_input(agy, GOOGLE, reply).as_deref(), Some(reply));
    assert!(cli::login_input(agy, GOOGLE, &reply.replace("abc", "other")).is_none());
    assert_eq!(
        cli::login_input(agy, GOOGLE, "4/code").as_deref(),
        Some("4/code")
    );
    assert!(cli::login_input(Provider::QoderOauth, CLAUDE, "fake").is_none());
    assert!(cli::login_url(&request(Provider::QoderOauth), "https://login.qoder.cn/x").is_some());
}

#[test]
fn synthetic_cli_process() {
    if std::env::var_os("CC_SWITCH_LITE_SYNTHETIC_CLI").is_none() {
        return;
    }
    use std::io::Write;
    eprint!("visit https://claude.com/cai/oauth/au");
    std::io::stderr().flush().unwrap();
    std::thread::sleep(Duration::from_millis(30));
    eprintln!("thorize?state=example");
    let mut code = String::new();
    std::io::stdin().read_line(&mut code).unwrap();
    assert_eq!(code.trim(), "fixture#example");
}

#[tokio::test]
async fn cli_signin_reads_a_split_url_and_delivers_the_response_on_stdin() {
    let mut cmd = tokio::process::Command::new(std::env::current_exe().unwrap());
    cmd.args([
        "--exact",
        "accounts::tests::synthetic_cli_process",
        "--nocapture",
    ])
    .env("CC_SWITCH_LITE_SYNTHETIC_CLI", "1")
    .kill_on_drop(true);
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    let (seen, mut done) = tokio::sync::mpsc::channel(1);
    let publish = |message: Instructions| {
        let input =
            cli::login_input(Provider::ClaudeOfficial, &message.url, "fixture#example").unwrap();
        seen.try_send(message.url).unwrap();
        tx.try_send(input).unwrap();
        Ok(())
    };
    let req = request(Provider::ClaudeOfficial);
    let result = tokio::time::timeout(
        Duration::from_secs(8),
        cli::run_login(&req, cmd, &publish, rx),
    )
    .await
    .unwrap();
    assert_eq!(result, Ok(()));
    assert_eq!(
        done.try_recv().unwrap(),
        "https://claude.com/cai/oauth/authorize?state=example"
    );
}

// Run a complete device exchange against an in-process server. The production
// transport stays HTTPS-only and no URLs or credentials are read from disk.
async fn serve_fixture(listener: tokio::net::TcpListener) {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let mut polls = 0;
    for _ in 0..6 {
        let (socket, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(socket);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let route = line.split_whitespace().nth(1).unwrap().to_string();
        let mut length = 0;
        let mut headers = std::collections::HashMap::new();
        loop {
            line.clear();
            assert!(reader.read_line(&mut line).await.unwrap() > 0);
            if line == "\r\n" {
                break;
            }
            let (key, value) = line.trim().split_once(':').unwrap();
            let key = key.to_ascii_lowercase();
            if key == "content-length" {
                length = value.trim().parse::<usize>().unwrap();
            }
            headers.insert(key, value.trim().to_owned());
        }
        let mut content = vec![0u8; length];
        reader.read_exact(&mut content).await.unwrap();
        let mut status = "200 OK";
        let result = match route.as_str() {
            "/grant" => json!({"device_auth_id":"private-id","user_code":"TEST-1234","expires_in":20,"interval":"1"}),
            "/poll" => {
                let request: Value = serde_json::from_slice(&content).unwrap();
                assert_eq!(request, json!({"device_auth_id":"private-id","user_code":"TEST-1234"}));
                polls += 1;
                if polls == 1 {
                    status="404 Not Found";
                    json!({})
                } else {
                    json!({"authorization_code":"approved","code_verifier":"verifier-123"})
                }
            }
            "/token" => {
                let form: std::collections::HashMap<_,_>=url::form_urlencoded::parse(&content).collect();
                assert_eq!(form["code_verifier"],"verifier-123");
                assert_eq!(form["grant_type"],"authorization_code");
                assert_eq!(form["code"],"approved");
                assert_eq!(form["client_id"],device::CODEX_ID);
                let id = jwt(json!({"sub":"person","chatgpt_account_id":"group:west","email":"synthetic@example.com"}));
                json!({"access_token":"test-access","refresh_token":"test-refresh","id_token":id,"expires_in":3600})
            }
            "/usage" | "/rate-limit-reset-credits" => {
                assert_eq!(headers["authorization"],"Bearer test-access");
                assert_eq!(headers["chatgpt-account-id"],"group:west");
                if route == "/usage" {
                    json!({"plan_type":"plus","rate_limit":{"primary_window":{"used_percent":72,"limit_window_seconds":18000,"reset_after_seconds":1200}}})
                } else {
                    // Some plans do not support the optional credits endpoint.
                    status="403 Forbidden";
                    json!({"message":"not available"})
                }
            }
            _ => panic!("unexpected fixture route"),
        }.to_string();
        reader.get_mut().write_all(format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{result}",result.len()).as_bytes()).await.unwrap();
    }
    assert_eq!(polls, 2);
}

#[tokio::test]
async fn device_flow_exchanges_tokens_and_reads_the_correct_workspaces_quota() {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let mock = tokio::spawn(serve_fixture(listener));
    let http = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(4))
        .build()
        .unwrap();
    let req = request(Provider::CodexOauth);
    let flow = device::DeviceGrant {
        start: http.post(format!("{base}/grant")),
        token: http.post(format!("{base}/poll")),
        client_id: device::CODEX_ID,
        hosts: vec!["auth.openai.com"],
    };
    let data = device::poll_grant(req.provider, "device", flow, &|ui| {
        assert_eq!(ui.url, "https://auth.openai.com/codex/device");
        assert_eq!(ui.code.as_deref(), Some("TEST-1234"));
        Ok(())
    })
    .await
    .unwrap();
    let entry = device::exchange_at(
        &req,
        http.post(format!("{base}/token")),
        data["authorization_code"].as_str().unwrap(),
        data["code_verifier"].as_str().unwrap(),
        "https://auth.openai.com/deviceauth/callback",
    )
    .await
    .unwrap();
    assert_eq!(entry.profile.login, "synthetic@example.com");
    let Credential::Owned(token) = &entry.credential else {
        panic!("expected independent login")
    };
    let (remaining, plan) =
        quota::codex_at(&http, &base, &token.access, token.workspace.as_deref())
            .await
            .unwrap();
    assert_eq!(remaining.limits.len(), 1);
    assert_eq!(remaining.limits[0].remaining_percent, Some(28.0));
    assert_eq!(remaining.limits[0].name, "five_hour");
    assert_eq!(plan.as_deref(), Some("Plus"));
    tokio::time::timeout(Duration::from_secs(3), mock)
        .await
        .unwrap()
        .unwrap();
}

#[test]
fn refresh_respects_the_user_workspace_and_rotated_credential() {
    let mut entry = codex("u", "team:west");
    for claims in [
        json!({"sub":"u","chatgpt_account_id":"team:east"}),
        json!({"sub":"other","chatgpt_account_id":"team:west"}),
    ] {
        let result = device::accept_refresh(
            &mut entry,
            &json!({"access_token":"other","id_token":jwt(claims)}),
        );
        assert_eq!(result, Err(AuthError::DifferentAccount));
    }
    assert!(
        matches!(&entry.credential,Credential::Owned(tokens) if tokens.access == "secret-access-value")
    );
    let id = jwt(json!({"sub":"u","chatgpt_account_id":"team:west"}));
    device::accept_refresh(
        &mut entry,
        &json!({"id_token":id,"access_token":"new","refresh_token":"rotated"}),
    )
    .unwrap();
    device::accept_refresh(&mut entry, &json!({"access_token":"newer"})).unwrap();
    let Credential::Owned(token) = entry.credential else {
        panic!("lost grant")
    };
    assert_eq!(token.access, "newer");
    assert_eq!(token.workspace.as_deref(), Some("team:west"));
    assert_eq!(token.refresh.as_deref(), Some("rotated"));
}

#[test]
fn pending_login_instructions_are_private_to_the_main_window() {
    let dir = tempfile::tempdir().unwrap();
    let state = Accounts::new(dir.path());
    let mut inner = state.lock().unwrap();
    let (cancel, mut receiver) = oneshot::channel();
    let (input, _) = tokio::sync::mpsc::channel(1);
    inner.login = Some(Login {
        info: LoginInfo {
            id: "flow".into(),
            provider: Provider::CodexOauth,
            url: Some("https://auth.openai.com/codex/device".into()),
            user_code: Some("TEST-CODE".into()),
            expires_at: now() + 60000,
        },
        cancel,
        input,
        target: None,
    });
    assert!(inner.status(true).unwrap().login.is_some());
    let island = serde_json::to_string(&inner.status(false).unwrap()).unwrap();
    assert!(!island.contains("TEST-CODE") && !island.contains("auth.openai.com"));
    inner.cancel();
    assert!(receiver.try_recv().is_ok());
    assert!(inner.status(true).unwrap().login.is_none());
}

#[test]
fn reconnect_keeps_new_quota_and_does_not_replace_an_independent_login_with_a_link() {
    let mut book = store::Book::default();
    let first = codex("u", "w");
    let id = first.profile.id.clone();
    assert_eq!(book.connect(first, None).unwrap(), id);
    let mut second = codex("u", "w");
    second.profile.quota = Some(Quota::new(vec![Limit::used("five_hour", 20.0, None)]).unwrap());
    assert_eq!(book.connect(second, Some(&id)).unwrap(), id);
    assert_eq!(
        book.get(&id)
            .unwrap()
            .profile
            .quota
            .as_ref()
            .unwrap()
            .limits[0]
            .remaining_percent,
        Some(80.0)
    );
    let mut linked = codex("u", "w");
    linked.credential = Credential::Current;
    linked.profile.linked = true;
    assert_eq!(book.connect(linked, None), Err(AuthError::InvalidRequest));
    assert!(!book.get(&id).unwrap().profile.linked);
}

#[test]
fn authorization_origins_are_limited() {
    for raw in [
        "http://auth.x.ai/path",
        "https://auth.x.ai.evil.test/",
        "https://user@auth.x.ai",
        "https://auth.x.ai:8443",
    ] {
        assert!(http::trusted_url(raw, &["auth.x.ai"]).is_err());
    }
    let mut req = request(Provider::GithubCopilot);
    for domain in [
        "github.com/users",
        "github.com@evil.test",
        "127.0.0.1",
        "github.com?x",
        "http://github.com",
        "host:8000",
    ] {
        req.github_domain = Some(domain.into());
        assert_eq!(device::normalize(&mut req), Err(AuthError::InvalidRequest));
    }
    req.github_domain = Some("https://Git.Example.com/".into());
    device::normalize(&mut req).unwrap();
    assert_eq!(req.github_domain.as_deref(), Some("git.example.com"));
    assert!(client::codebuddy_domain(&json!({"auth":{"domain":"evilcodebuddy.cn"}})).is_err());
    assert!(cli::login_url(
        &request(Provider::ClaudeOfficial),
        "https://claude.com/oauth/authorize?q=1"
    )
    .is_some());
    assert!(cli::login_url(
        &request(Provider::ClaudeOfficial),
        "https://other.test/?url=https://claude.com/oauth/authorize"
    )
    .is_none());
}

#[test]
fn codex_limits_use_actual_duration_and_suppress_unstarted_resets() {
    let at = 1_790_000_000_000;
    let body = json!({"plan_type":"plus","rate_limit":{
        "primary_window":{"limit_window_seconds":18000,"used_percent":0,"reset_at":1790018000,"reset_after_seconds":18000},
        "secondary_window":{"limit_window_seconds":604800,"used_percent":100,"reset_after_seconds":200}},
        "credits":{"has_credits":true,"balance":"12.5"}});
    let resets = json!({"credits":[{"status":"available","expires_at":"2030-01-01T00:00:00Z"},{"status":"used"},{"status":"available","expires_at":"2021-01-01T00:00:00Z"}]});
    let (q, plan) = quota::codex_limits(&body, Some(&resets), at).unwrap();
    assert_eq!(plan.as_deref(), Some("Plus"));
    assert_eq!(q.limits.len(), 4);
    assert_eq!(q.limits[0].resets_at, None);
    assert_eq!(q.limits[0].remaining_percent, Some(100.0));
    assert_eq!(q.limits[1].name, "seven_day");
    assert_eq!(q.limits[1].resets_at, Some(at + 200_000));
    assert_eq!(q.limits[1].remaining_percent, Some(0.0));
    assert_eq!(q.limits[2].remaining, Some(12.5));
    assert_eq!(q.limits[3].remaining, Some(1.0));
    assert!(matches!(
        quota::codex_limits(&json!({}), None, at),
        Err(AuthError::NoQuota)
    ));
}

#[test]
fn claude_scoped_windows_override_legacy_and_copilot_unlimited_is_distinct() {
    let q = quota::claude_limits(&json!({"five_hour":{"utilization":20},"seven_day_opus":{"utilization":45},"limits":[
        {"kind":"weekly_scoped","group":"weekly","scope":{"model":{"display_name":"Opus"}},"percent":70}
    ]})).unwrap();
    assert_eq!(q.limits.len(), 2);
    assert_eq!(q.limits[1].remaining_percent, Some(30.0));
    let (q, _) = quota::copilot_limits(&json!({"quota_snapshots":{
        "chat":{"unlimited":true},
        "premium_interactions":{"has_quota":false,"remaining":0,"entitlement":0},
        "completions":{"remaining":0,"entitlement":50}
    }}))
    .unwrap();
    assert!(q.limits[0].unlimited);
    assert_eq!(q.limits[1].remaining_percent, Some(0.0));
}

#[test]
fn region_specific_quota_fixtures_cover_ratios_wallets_and_package_balances() {
    let q = quota::kimi_limits(&json!({"usage":{"limit":100,"remaining":100},"usages":{
        "limit_5h":{"used_ratio":"0.25"},"limit_month_code":{"used_ratio":0}
    }}))
    .unwrap();
    assert_eq!(q.limits.len(), 2);
    assert_eq!(q.limits[0].remaining_percent, Some(75.0));
    assert_eq!(q.limits[1].name, "monthly_code");
    let q = quota::wallets(&json!({"normal_wallets":[{"currency":"CNY","balance":"0"}],"bonus_wallets":[{"currency":"CNY","balance":"1.2"}]})).unwrap();
    assert_eq!(q.limits[0].remaining, Some(0.0));
    assert_eq!(q.limits[1].remaining, Some(1.2));
    let (q,_) = quota::step_limits(&json!({"quota":{"credit_buckets":[
        {"type":"subscription","total":100,"remaining":10},{"type":"subscription","total":"50","remaining":5}
    ]}})).unwrap();
    assert_eq!(q.limits[0].remaining_percent, Some(10.0));
    let (q, _) = client::buddy_limits(
        &json!({"code":0,"data":{"Packages":[
            {"CycleTotalCapacity":"120","CycleRemainCapacity":60}
        ]}}),
        false,
    )
    .unwrap();
    assert_eq!(q.limits[0].remaining_percent, Some(50.0));
    let (q, _) = client::buddy_limits(&json!({"data":{"limitNum":-1}}), true).unwrap();
    assert!(q.limits[0].unlimited);
    let q = cli::agy_limits(
        &json!({"status":"SUCCESS","command":{"data":{"groups":[{"buckets":[
            {"id":"3p-weekly","remaining_fraction":0},{"id":"gemini-5h","remaining_fraction":0.75}
        ]}]}}}),
    )
    .unwrap();
    assert_eq!(q.limits[0].remaining_percent, Some(75.0));
    assert_eq!(q.limits[1].remaining_percent, Some(0.0));
}
