//! Quota windows follow CC Switch's subscription.rs, coding_plan.rs and
//! stepcode_account/quota.rs. Unknown or absent data is never treated as zero.
use super::{browser, client as native, device, http::*, model::*, xai};
use serde_json::Value;
use std::time::Duration;

pub(super) async fn fetch(
    entry: &mut Entry,
    persist: impl Fn(&Entry) -> Result<()>,
) -> Result<Quota> {
    let (quota, plan) = match &entry.credential {
        Credential::Current => native::query(entry).await?,
        Credential::Claude { .. } | Credential::Qoder { .. } => {
            return super::cli::query(entry, persist).await;
        }
        Credential::Owned(token) => {
            let expiring =
                token.expires_at.is_some_and(|at| at <= now() + 60_000) && token.refresh.is_some();
            if expiring {
                device::refresh(entry).await?;
                persist(entry)?;
            }
            match owned(entry).await {
                Err(AuthError::Reauthorize) if !expiring => {
                    device::refresh(entry).await?;
                    persist(entry)?;
                    owned(entry).await?
                }
                outcome => outcome?,
            }
        }
    };
    if plan.is_some() {
        entry.profile.plan = plan;
    }
    Ok(quota)
}

async fn owned(entry: &Entry) -> Result<(Quota, Option<String>)> {
    let Credential::Owned(token) = &entry.credential else {
        return Err(AuthError::InvalidRequest);
    };
    let http = client()?;
    let access = &token.access;
    let account = &entry.profile;
    match account.provider {
        Provider::CodexOauth => codex(access, token.workspace.as_deref()).await,
        Provider::ClaudeOfficial => claude(access).await,
        Provider::GithubCopilot => {
            let api =
                device::github_api(account.domain.as_deref().ok_or(AuthError::InvalidRequest)?);
            let body = json(device::github(
                http.get(format!("{api}/copilot_internal/user")),
                access,
            ))
            .await?;
            copilot_limits(&body)
        }
        Provider::KimiOauth => {
            let api = device::kimi_hosts(account.region).1;
            let request = device::kimi(
                http.get(format!("{api}/usages")),
                token.device.as_deref().unwrap_or_default(),
            );
            let body = json(request.bearer_auth(access)).await?;
            Ok((kimi_limits(&body)?, None))
        }
        Provider::XaiOauth => xai::fetch(access).await,
        Provider::DshAccount => {
            let body = browser::platform(
                http.get(format!(
                    "{}/api/v0/users/get_user_summary",
                    browser::DEEPSEEK
                ))
                .header("x-dsh-auth-token", access),
            )
            .await?;
            Ok((wallets(&body)?, None))
        }
        Provider::StepcodeOauth => step(access, account.region).await,
        _ => Err(AuthError::InvalidRequest),
    }
}

pub(super) async fn codex(
    access: &str,
    workspace: Option<&str>,
) -> Result<(Quota, Option<String>)> {
    codex_at(
        client()?,
        "https://chatgpt.com/backend-api/wham",
        access,
        workspace,
    )
    .await
}

pub(super) async fn codex_at(
    http: &reqwest::Client,
    base: &str,
    access: &str,
    workspace: Option<&str>,
) -> Result<(Quota, Option<String>)> {
    let request = |method: &str| {
        let mut req = http
            .get(format!("{base}/{method}"))
            .bearer_auth(access)
            .header("User-Agent", "codex-cli")
            .header("Accept", "application/json")
            .timeout(Duration::from_secs(15));
        if let Some(id) = workspace {
            req = req.header("ChatGPT-Account-Id", id);
        }
        req
    };
    let (usage, resets) = tokio::join!(
        json(request("usage")),
        json(
            request("rate-limit-reset-credits")
                .header("OpenAI-Beta", "codex-1")
                .timeout(Duration::from_secs(8))
        )
    );
    codex_limits(&usage?, resets.ok().as_ref(), now())
}

fn window_name(seconds: i64) -> String {
    match seconds {
        18_000 => "five_hour".into(),
        604_800 => "seven_day".into(),
        2_592_000 => "thirty_day".into(),
        s if s >= 86400 && s % 86400 == 0 => format!("{}d", s / 86400),
        s if s >= 3600 && s % 3600 == 0 => format!("{}h", s / 3600),
        s if s > 0 => format!("{}min", (s / 60).max(1)),
        _ => "quota".into(),
    }
}

pub(super) fn codex_limits(
    body: &Value,
    resets: Option<&Value>,
    at: i64,
) -> Result<(Quota, Option<String>)> {
    let mut limits = Vec::new();
    let mut add = |rate: &Value, model: Option<&str>| {
        for key in ["primary_window", "secondary_window"] {
            let win = &rate[key];
            let Some(used) = number(&win["used_percent"]).filter(|v| *v >= 0.0) else {
                continue;
            };
            let seconds = win["limit_window_seconds"].as_i64().unwrap_or_default();
            let after = win["reset_after_seconds"].as_i64();
            // An unused window reports "now + duration" on every call.
            let started =
                used > 0.0 || after.is_some_and(|s| s > 0 && seconds.saturating_sub(s) >= 60);
            let reset = if started {
                timestamp(&win["reset_at"]).or_else(|| {
                    after
                        .filter(|s| *s > 0)
                        .and_then(|s| at.checked_add(s.checked_mul(1000)?))
                })
            } else {
                None
            };
            let mut name = window_name(seconds);
            if let Some(model) = model {
                name = format!("{model} · {name}");
            }
            limits.push(Limit::used(&name, used, reset));
        }
    };
    add(&body["rate_limit"], None);
    for item in body["additional_rate_limits"]
        .as_array()
        .into_iter()
        .flatten()
    {
        add(
            &item["rate_limit"],
            item["limit_name"]
                .as_str()
                .or_else(|| item["metered_feature"].as_str()),
        );
    }
    let credits = &body["credits"];
    if credits["unlimited"] == true {
        limits.push(Limit {
            name: "credits".into(),
            unlimited: true,
            ..Default::default()
        });
    } else if credits["has_credits"] == true {
        if let Some(balance) = number(&credits["balance"]) {
            limits.push(Limit::balance("credits", balance, None, "credits"));
        }
    }
    if let Some(list) = resets.and_then(|v| v["credits"].as_array()) {
        let available: Vec<_> = list
            .iter()
            .filter(|item| item["status"] == "available")
            .map(|item| timestamp(&item["expires_at"]))
            .filter(|expiry| expiry.is_none_or(|date| date > at))
            .collect();
        if !available.is_empty() {
            let mut limit = Limit::balance("resets", available.len() as f64, None, "");
            limit.resets_at = available.into_iter().flatten().min();
            limits.push(limit);
        }
    }
    let plan = field(&body["plan_type"]).map(|s| match s.as_str() {
        "prolite" => "Pro 100".into(),
        "pro" => "Pro 200".into(),
        "promax" => "Pro 500".into(),
        "team" | "self_serve_business_usage_based" => "Business".into(),
        "self_serve_business_prolite" => "Business Premium".into(),
        "business" | "ent26" => "Enterprise".into(),
        _ => s
            .split('_')
            .map(|part| {
                let mut chars = part.chars();
                chars
                    .next()
                    .map(|c| c.to_uppercase().chain(chars).collect::<String>())
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join(" "),
    });
    Ok((Quota::new(limits)?, plan))
}

pub(super) async fn claude(access: &str) -> Result<(Quota, Option<String>)> {
    let data = json(
        client()?
            .get("https://api.anthropic.com/api/oauth/usage")
            .bearer_auth(access)
            .header("anthropic-beta", "oauth-2025-04-20")
            .header("Accept", "application/json"),
    )
    .await?;
    Ok((claude_limits(&data)?, None))
}

pub(super) fn claude_limits(body: &Value) -> Result<Quota> {
    let mut limits = Vec::new();
    for (name, window) in body.as_object().ok_or(AuthError::InvalidResponse)? {
        if matches!(name.as_str(), "extra_usage" | "limits") {
            continue;
        }
        if let Some(used) = number(&window["utilization"]).filter(|v| *v >= 0.0) {
            limits.push(Limit::used(name, used, timestamp(&window["resets_at"])));
        }
    }
    for item in body["limits"].as_array().into_iter().flatten() {
        if item["kind"] != "weekly_scoped"
            || item["group"] != "weekly"
            || !item["scope"]["surface"].is_null()
        {
            continue;
        }
        let Some(model) = field(&item["scope"]["model"]["display_name"]) else {
            continue;
        };
        let Some(used) = number(&item["percent"]).filter(|v| *v >= 0.0) else {
            continue;
        };
        let name = format!("seven_day_{}", model.to_lowercase());
        let limit = Limit::used(&name, used, timestamp(&item["resets_at"]));
        if let Some(old) = limits.iter_mut().find(|l| l.name == name) {
            *old = limit;
        } else {
            limits.push(limit);
        }
    }
    limits.sort_by_key(|l| match l.name.as_str() {
        "five_hour" => 0,
        "seven_day" => 1,
        _ => 2,
    });
    let extra = &body["extra_usage"];
    if extra["is_enabled"] == true {
        if let Some(used) = number(&extra["utilization"]) {
            limits.push(Limit::used("extra_usage", used, None));
        }
    }
    Quota::new(limits)
}

pub(super) fn copilot_limits(body: &Value) -> Result<(Quota, Option<String>)> {
    let mut limits = Vec::new();
    for name in ["premium_interactions", "chat", "completions"] {
        let snap = &body["quota_snapshots"][name];
        let total = number(&snap["entitlement"]);
        let unlimited = snap["unlimited"] == true;
        if !snap.is_object()
            || snap["has_quota"] == false
            || (!unlimited && total == Some(0.0) && snap["has_quota"].is_null())
        {
            continue;
        }
        let remaining = number(&snap["remaining"]);
        let pct = number(&snap["percent_remaining"])
            .or_else(|| Some(remaining? / total.filter(|v| *v > 0.0)? * 100.0));
        if !unlimited && pct.is_none() && remaining.is_none() {
            continue;
        }
        limits.push(Limit {
            name: name.into(),
            unlimited,
            remaining_percent: if unlimited {
                None
            } else {
                pct.map(|p| p.clamp(0.0, 100.0))
            },
            remaining,
            total,
            unit: None,
            resets_at: timestamp(&body["quota_reset_date"]),
        });
    }
    let plan = match body["access_type_sku"].as_str() {
        Some("free_limited_copilot") => Some("Free".to_owned()),
        Some(sku) if sku.starts_with("max_") => Some("Max".to_owned()),
        _ => field(&body["copilot_plan"]),
    };
    Ok((Quota::new(limits)?, plan))
}

pub(super) fn kimi_limits(body: &Value) -> Result<Quota> {
    let mut limits = Vec::new();
    let usages = &body["usages"];
    let legacy_five = body["limits"]
        .as_array()
        .and_then(|l| l.first())
        .map(|item| &item["detail"]);
    let weekly_removed = !usages["limit_7d"].is_object()
        && ["limit_5h", "limit_month_total", "limit_month_code"]
            .iter()
            .any(|k| usages[*k].is_object());
    for (key, name, legacy) in [
        ("limit_5h", "five_hour", legacy_five),
        (
            "limit_7d",
            "seven_day",
            (!weekly_removed).then_some(&body["usage"]),
        ),
        ("limit_month_total", "monthly", None),
        ("limit_month_code", "monthly_code", None),
    ] {
        if let Some(item) = legacy {
            if let (Some(total), Some(rem)) = (
                number(&item["limit"]).filter(|v| *v > 0.0),
                number(&item["remaining"]),
            ) {
                let mut limit = Limit::balance(name, rem, Some(total), "");
                limit.resets_at = timestamp(&item["resetTime"]);
                limits.push(limit);
                continue;
            }
        }
        let window = &usages[key];
        if let Some(ratio) = number(&window["used_ratio"]).filter(|v| *v >= 0.0) {
            limits.push(Limit::used(
                name,
                ratio * 100.0,
                timestamp(&window["reset_time"]),
            ));
        }
    }
    Quota::new(limits)
}

pub(super) fn wallets(body: &Value) -> Result<Quota> {
    let mut limits = Vec::new();
    for (key, name) in [("normal_wallets", "balance"), ("bonus_wallets", "bonus")] {
        for item in body[key].as_array().into_iter().flatten() {
            if let (Some(unit), Some(balance)) =
                (item["currency"].as_str(), number(&item["balance"]))
            {
                if key == "bonus_wallets" && balance <= 0.0 {
                    continue;
                }
                limits.push(Limit::balance(name, balance, None, unit));
            }
        }
    }
    Quota::new(limits)
}

pub(super) async fn step(access: &str, region: Region) -> Result<(Quota, Option<String>)> {
    let url = match region {
        Region::Cn => "https://api.stepfun.com/step_plan/v1/usage",
        Region::Global => "https://api.stepfun.ai/step_plan/v1/usage",
    };
    let data = json(client()?.get(url).bearer_auth(access)).await?;
    step_limits(&data)
}

pub(super) fn step_limits(body: &Value) -> Result<(Quota, Option<String>)> {
    let quota = &body["quota"];
    let mut limits = Vec::new();
    for win in quota["windows"].as_array().into_iter().flatten() {
        if win["limited"] != true {
            continue;
        }
        if let (Some(id), Some(used)) = (win["id"].as_str(), number(&win["used_percent"])) {
            let name = if id == "weekly" { "seven_day" } else { id };
            limits.push(Limit::used(name, used, timestamp(&win["resets_at_ms"])));
        }
    }
    for kind in ["subscription", "topup"] {
        let mut total = 0.0;
        let mut remaining = 0.0;
        let mut expires = None;
        let mut found = false;
        for b in quota["credit_buckets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|b| b["type"] == kind)
        {
            if let (Some(t), Some(r)) = (number(&b["total"]), number(&b["remaining"])) {
                total += t;
                remaining += r;
                found = true;
                let reset =
                    timestamp(&b["resets_at_ms"]).or_else(|| timestamp(&b["expires_at_ms"]));
                expires = expires.into_iter().chain(reset).min();
            }
        }
        if found {
            let mut limit = Limit::balance(kind, remaining, Some(total), "credits");
            limit.resets_at = expires;
            limits.push(limit);
        }
    }
    Ok((Quota::new(limits)?, field(&body["plan"]["name"])))
}
