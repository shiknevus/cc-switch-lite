//! Shared transport for the sign-in and quota endpoints. Never follow a
//! redirect with a provider token, including non-standard authentication headers.
use super::model::*;
use reqwest::{Client, RequestBuilder};
use serde_json::Value;
use std::{sync::OnceLock, time::Duration};
use url::Url;

pub(super) fn client() -> Result<&'static Client> {
    static HTTP: OnceLock<Result<Client>> = OnceLock::new();
    HTTP.get_or_init(|| {
        Client::builder()
            .user_agent(concat!("CC-Switch-Lite/", env!("CARGO_PKG_VERSION")))
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(25))
            .build()
            .map_err(|_| AuthError::Network)
    })
    .as_ref()
    .map_err(|e| *e)
}

pub(super) fn trusted_url(raw: &str, hosts: &[&str]) -> Result<Url> {
    let url = Url::parse(raw).map_err(|_| AuthError::InvalidResponse)?;
    if url.scheme() != "https"
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
        || !url.host_str().is_some_and(|h| hosts.contains(&h))
    {
        return Err(AuthError::InvalidResponse);
    }
    Ok(url)
}

pub(super) fn form(request: RequestBuilder, pairs: &[(&str, &str)]) -> RequestBuilder {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish();
    request
        .header("Accept", "application/json")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body)
}

pub(super) async fn bytes(request: RequestBuilder) -> Result<(u16, Vec<u8>)> {
    let mut res = request.send().await.map_err(|_| AuthError::Network)?;
    // gRPC-web can send a status in the response headers instead of a trailer.
    if let Some(status) = res.headers().get("grpc-status") {
        match status.as_bytes() {
            b"0" => {}
            b"16" => return Err(AuthError::Reauthorize),
            b"8" => return Err(AuthError::RateLimited),
            _ => return Err(AuthError::Unavailable),
        }
    }
    let mut data = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|_| AuthError::Network)? {
        if data.len() + chunk.len() > 2 * 1024 * 1024 {
            return Err(AuthError::InvalidResponse);
        }
        data.extend_from_slice(&chunk);
    }
    Ok((res.status().as_u16(), data))
}

pub(super) fn check(status: u16) -> Result<()> {
    match status {
        200..=299 => Ok(()),
        401 => Err(AuthError::Reauthorize),
        403 => Err(AuthError::Denied),
        410 => Err(AuthError::Expired),
        429 => Err(AuthError::RateLimited),
        500..=599 => Err(AuthError::Network),
        _ => Err(AuthError::Unavailable),
    }
}

pub(super) async fn response(request: RequestBuilder) -> Result<(u16, Value)> {
    let (status, data) = bytes(request).await?;
    match serde_json::from_slice(&data) {
        Ok(json) => Ok((status, json)),
        Err(_) if !(200..300).contains(&status) => Ok((status, Value::Null)),
        Err(_) => Err(AuthError::InvalidResponse),
    }
}

pub(super) async fn json(request: RequestBuilder) -> Result<Value> {
    let (status, data) = response(request).await?;
    check(status)?;
    Ok(data)
}

pub(super) fn field(value: &Value) -> Option<String> {
    match value {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

pub(super) fn required(value: &Value) -> Result<String> {
    field(value).ok_or(AuthError::InvalidResponse)
}

pub(super) fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.trim().parse().ok())
        .filter(|n| n.is_finite())
}

// Normalize Unix seconds, milliseconds and RFC 3339 reset dates to JS milliseconds.
pub(super) fn timestamp(value: &Value) -> Option<i64> {
    if let Some(n) = number(value) {
        return (n > 0.0 && n < 8.64e15).then_some(if n < 1e11 {
            (n * 1000.0) as i64
        } else {
            n as i64
        });
    }
    let raw = value.as_str()?;
    chrono::DateTime::parse_from_rfc3339(raw)
        .map(|t| t.timestamp_millis())
        .ok()
        .or_else(|| {
            chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d")
                .ok()?
                .and_hms_opt(0, 0, 0)
                .map(|t| t.and_utc().timestamp_millis())
        })
}
