//! SuperGrok billing. Frame decoder and fixtures from CC Switch
//! services/subscription_grok.rs (MIT), based on CodexBar's Grok provider.
use super::{
    http::*,
    model::{AuthError, Limit, Quota},
};
use std::collections::HashMap;

pub(super) async fn fetch(access: &str) -> Result<(Quota, Option<String>), AuthError> {
    let http = client()?;
    let billing = http
        .post("https://grok.com/grok_api_v2.GrokBuildBilling/GetGrokCreditsConfig")
        .bearer_auth(access)
        .header("Origin", "https://grok.com")
        .header("Referer", "https://grok.com/?_s=usage")
        .header("Content-Type", "application/grpc-web+proto")
        .header("x-grpc-web", "1")
        .header("x-user-agent", "connect-es/2.1.1")
        .body(vec![0u8; 5]);
    let plan = http
        .get("https://cli-chat-proxy.grok.com/v1/settings")
        .bearer_auth(access);
    let (body, info) = tokio::join!(bytes(billing), json(plan));
    let (status, raw) = body?;
    check(status)?;
    let trailers = grpc_web_trailer_fields(&raw);
    match trailers.get("grpc-status").map(String::as_str) {
        Some("16") => return Err(AuthError::Reauthorize),
        Some("8") => return Err(AuthError::RateLimited),
        None | Some("0") => {}
        _ => return Err(AuthError::Unavailable),
    }
    let now = chrono::Utc::now().timestamp();
    let snapshot = parse_billing_payload(&raw, now).map_err(|_| AuthError::InvalidResponse)?;
    let name = match snapshot.resets_at.map(|v| (v - now) / 86400) {
        Some(4..=12) => "seven_day",
        Some(20..=45) => "monthly",
        _ => "credits",
    };
    let limit = Limit::used(
        name,
        snapshot.used_percent,
        snapshot.resets_at.map(|v| v * 1000),
    );
    let plan = info.ok().and_then(|body| {
        let settings = body.get("settings").unwrap_or(&body);
        field(&settings["subscription_tier_display"])
            .or_else(|| field(&settings["subscription_tier"]))
    });
    Ok((Quota::new(vec![limit])?, plan))
}

// ── gRPC-web 帧与 protobuf 解析 ──────────────────────────

/// protobuf 扫描收集到的字段（路径 = 从根到该字段的 field number 链）
#[derive(Default)]
struct ProtobufScan {
    /// (path, float 值, 出现顺序)
    fixed32_fields: Vec<(Vec<u64>, f32, usize)>,
    /// (path, varint 值)
    varint_fields: Vec<(Vec<u64>, u64)>,
}

fn read_varint(bytes: &[u8], index: &mut usize) -> Option<u64> {
    let mut value: u64 = 0;
    let mut shift: u32 = 0;
    while *index < bytes.len() && shift < 64 {
        let byte = bytes[*index];
        *index += 1;
        value |= u64::from(byte & 0x7F) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
        shift += 7;
    }
    None
}

/// 递归扫描 protobuf 消息，收集 varint 与 fixed32 字段。
///
/// 无 .proto 定义，length-delimited 字段一律当嵌套消息试扫（深度 ≤4）；
/// 无法解析的字节从字段起点 +1 重新同步。返回下一个 fixed32 序号。
fn scan_protobuf(
    bytes: &[u8],
    depth: usize,
    path: &[u64],
    order: usize,
    scan: &mut ProtobufScan,
) -> usize {
    let mut index = 0;
    let mut next_order = order;

    while index < bytes.len() {
        let field_start = index;
        let key = match read_varint(bytes, &mut index) {
            Some(k) if k != 0 => k,
            _ => {
                index = field_start + 1;
                continue;
            }
        };
        let field_number = key >> 3;
        let wire_type = key & 0x07;
        let mut field_path = path.to_vec();
        field_path.push(field_number);

        match wire_type {
            0 => match read_varint(bytes, &mut index) {
                Some(value) => scan.varint_fields.push((field_path, value)),
                None => index = field_start + 1,
            },
            1 => {
                if index + 8 > bytes.len() {
                    return next_order;
                }
                index += 8;
            }
            2 => {
                let length = match read_varint(bytes, &mut index) {
                    Some(l) if l <= (bytes.len() - index) as u64 => l as usize,
                    _ => {
                        index = field_start + 1;
                        continue;
                    }
                };
                let end = index + length;
                if depth < 4 {
                    next_order =
                        scan_protobuf(&bytes[index..end], depth + 1, &field_path, next_order, scan);
                }
                index = end;
            }
            5 => {
                if index + 4 > bytes.len() {
                    return next_order;
                }
                let bits = u32::from_le_bytes([
                    bytes[index],
                    bytes[index + 1],
                    bytes[index + 2],
                    bytes[index + 3],
                ]);
                scan.fixed32_fields
                    .push((field_path, f32::from_bits(bits), next_order));
                next_order += 1;
                index += 4;
            }
            _ => index = field_start + 1,
        }
    }

    next_order
}

/// 拆出 gRPC-web data 帧（flags 高位 0x80 的 trailer 帧跳过）。
/// 任一帧长度非法时返回空——调用方再按裸 protobuf 兜底。
fn grpc_web_data_frames(data: &[u8]) -> Vec<&[u8]> {
    let mut frames = Vec::new();
    let mut index = 0;
    while index < data.len() {
        if index + 5 > data.len() {
            return Vec::new();
        }
        let flags = data[index];
        let length = u32::from_be_bytes([
            data[index + 1],
            data[index + 2],
            data[index + 3],
            data[index + 4],
        ]) as usize;
        let start = index + 5;
        let end = start + length;
        if end > data.len() {
            return Vec::new();
        }
        if flags & 0x80 == 0 {
            frames.push(&data[start..end]);
        }
        index = end;
    }
    frames
}

/// 响应体没有帧头时，看首字节是否像合法 protobuf tag（某些成功请求直接返回裸 protobuf）
fn looks_like_protobuf_payload(data: &[u8]) -> bool {
    match data.first() {
        Some(&first) => {
            let field_number = first >> 3;
            let wire_type = first & 0x07;
            field_number > 0 && matches!(wire_type, 0 | 1 | 2 | 5)
        }
        None => false,
    }
}

/// 从 trailer 帧（flags & 0x80）解析 `grpc-status` / `grpc-message` 等字段
fn grpc_web_trailer_fields(data: &[u8]) -> HashMap<String, String> {
    let mut fields = HashMap::new();
    let mut index = 0;
    while index + 5 <= data.len() {
        let flags = data[index];
        let length = u32::from_be_bytes([
            data[index + 1],
            data[index + 2],
            data[index + 3],
            data[index + 4],
        ]) as usize;
        let start = index + 5;
        let end = start + length;
        if end > data.len() {
            break;
        }
        if flags & 0x80 != 0 {
            if let Ok(text) = std::str::from_utf8(&data[start..end]) {
                for line in text.lines().filter(|l| !l.is_empty()) {
                    if let Some((key, value)) = line.split_once(':') {
                        fields.insert(key.trim().to_lowercase(), percent_decode(value.trim()));
                    }
                }
            }
        }
        index = end;
    }
    fields
}

/// gRPC message 使用 percent-encoding；解码失败的序列原样保留
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            // 只切字节切片再校验 UTF-8：对 &str 按字节切片会在多字节字符
            // 边界内 panic（trailer 内容由服务端控制，可含任意 UTF-8）
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(b) = u8::from_str_radix(hex, 16) {
                    out.push(b);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 解析出的账单快照
struct GrokBillingSnapshot {
    used_percent: f64,
    /// Unix 秒
    resets_at: Option<i64>,
}

/// 从响应体提取已用百分比与重置时间（CodexBar `parseGRPCWebResponse` 的移植）。
///
/// 启发式：
/// - 百分比：wire-type 5 (float) 中路径末段为 1、值域 [0,100] 的字段，
///   取路径最浅、出现最早的那个；
/// - 重置时间：varint 中值落在合理 Unix 秒区间且晚于当前时刻的字段，
///   优先精确路径 [1,5,1]，否则取最近的未来时间；
/// - 零用量特判：proto3 会省略值为 0 的 percent 字段，此时若存在重置时间
///   和用量周期标记（路径 [1,6,*] 或 [1,8,1]=1/2），按 0% 处理。
fn parse_billing_payload(data: &[u8], now_secs: i64) -> Result<GrokBillingSnapshot, String> {
    let mut payloads = grpc_web_data_frames(data);
    if payloads.is_empty() && looks_like_protobuf_payload(data) {
        payloads = vec![data];
    }
    if payloads.is_empty() {
        return Err("Grok billing response contained no protobuf payload".to_string());
    }

    let mut scan = ProtobufScan::default();
    for payload in payloads {
        // 与 CodexBar 一致：fixed32 序号在每个顶层 data 帧内独立从 0 计数
        scan_protobuf(payload, 0, &[], 0, &mut scan);
    }

    let parsed_percent = scan
        .fixed32_fields
        .iter()
        .filter(|(path, value, _)| {
            path.last() == Some(&1) && value.is_finite() && *value >= 0.0 && *value <= 100.0
        })
        .min_by_key(|(path, _, order)| (path.len(), *order))
        .map(|(_, value, _)| f64::from(*value));

    let reset_candidates: Vec<(&[u64], i64)> = scan
        .varint_fields
        .iter()
        .filter(|(_, value)| (1_700_000_000..=2_100_000_000).contains(value))
        .map(|(path, value)| (path.as_slice(), *value as i64))
        .filter(|(_, ts)| *ts > now_secs)
        .collect();
    let reset = reset_candidates
        .iter()
        .filter(|(path, _)| *path == [1, 5, 1])
        .map(|(_, ts)| *ts)
        .min()
        .or_else(|| reset_candidates.iter().map(|(_, ts)| *ts).min());

    let has_usage_period = scan.varint_fields.iter().any(|(path, value)| {
        path.starts_with(&[1, 6]) || (path.as_slice() == [1, 8, 1] && (*value == 1 || *value == 2))
    });
    let no_usage_yet = parsed_percent.is_none()
        && scan.fixed32_fields.is_empty()
        && reset.is_some()
        && has_usage_period;

    let used_percent = match parsed_percent.or(if no_usage_yet { Some(0.0) } else { None }) {
        Some(p) => p,
        None => return Err("Could not locate usage percent in Grok billing response".to_string()),
    };

    Ok(GrokBillingSnapshot {
        used_percent,
        resets_at: reset,
    })
}
#[cfg(test)]
mod tests {
    use super::*;

    // ── protobuf 构造辅助 ──

    fn varint(mut value: u64) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let byte = (value & 0x7F) as u8;
            value >>= 7;
            if value == 0 {
                out.push(byte);
                break;
            }
            out.push(byte | 0x80);
        }
        out
    }

    fn field_varint(number: u64, value: u64) -> Vec<u8> {
        let mut out = varint(number << 3);
        out.extend(varint(value));
        out
    }

    fn field_float(number: u64, value: f32) -> Vec<u8> {
        let mut out = varint((number << 3) | 5);
        out.extend(value.to_bits().to_le_bytes());
        out
    }

    fn field_message(number: u64, payload: &[u8]) -> Vec<u8> {
        let mut out = varint((number << 3) | 2);
        out.extend(varint(payload.len() as u64));
        out.extend(payload);
        out
    }

    fn grpc_web_frame(flags: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![flags];
        out.extend((payload.len() as u32).to_be_bytes());
        out.extend(payload);
        out
    }

    const NOW: i64 = 1_750_000_000;

    #[test]
    fn parses_percent_and_reset_from_framed_payload() {
        // message { 1: { 1: 37.5f, 5: { 1: reset_ts } } }
        let reset_ts = (NOW + 30 * 86400) as u64;
        let inner = [
            field_float(1, 37.5),
            field_message(5, &field_varint(1, reset_ts)),
        ]
        .concat();
        let payload = field_message(1, &inner);
        let data = grpc_web_frame(0, &payload);

        let snapshot = parse_billing_payload(&data, NOW).expect("parse ok");
        assert_eq!(snapshot.used_percent, 37.5);
        assert_eq!(snapshot.resets_at, Some(reset_ts as i64));
    }

    #[test]
    fn parses_bare_protobuf_without_frame_header() {
        let payload = field_message(1, &field_float(1, 12.0));
        let snapshot = parse_billing_payload(&payload, NOW).expect("parse ok");
        assert_eq!(snapshot.used_percent, 12.0);
        assert_eq!(snapshot.resets_at, None);
    }

    #[test]
    fn prefers_shallowest_percent_candidate() {
        // 深层 [1,2,1]=99.0 不应盖过浅层 [1,1]=25.0
        let inner = [
            field_message(2, &field_float(1, 99.0)),
            field_float(1, 25.0),
        ]
        .concat();
        let payload = field_message(1, &inner);
        let data = grpc_web_frame(0, &payload);

        let snapshot = parse_billing_payload(&data, NOW).expect("parse ok");
        assert_eq!(snapshot.used_percent, 25.0);
    }

    #[test]
    fn zero_usage_period_without_percent_field_reads_as_zero() {
        // proto3 省略 0 值 percent：仅有 [1,5,1] 重置时间 + [1,6,1] 周期标记
        let reset_ts = (NOW + 7 * 86400) as u64;
        let inner = [
            field_message(5, &field_varint(1, reset_ts)),
            field_message(6, &field_varint(1, 3)),
        ]
        .concat();
        let payload = field_message(1, &inner);
        let data = grpc_web_frame(0, &payload);

        let snapshot = parse_billing_payload(&data, NOW).expect("parse ok");
        assert_eq!(snapshot.used_percent, 0.0);
        assert_eq!(snapshot.resets_at, Some(reset_ts as i64));
    }

    #[test]
    fn missing_percent_without_period_marker_is_parse_error() {
        let payload = field_message(1, &field_varint(7, 42));
        let data = grpc_web_frame(0, &payload);
        assert!(parse_billing_payload(&data, NOW).is_err());
    }

    #[test]
    fn trailer_frames_are_excluded_from_payload_and_expose_status() {
        let payload = field_message(1, &field_float(1, 50.0));
        let mut data = grpc_web_frame(0, &payload);
        data.extend(grpc_web_frame(0x80, b"grpc-status: 0\r\ngrpc-message: ok"));

        let snapshot = parse_billing_payload(&data, NOW).expect("parse ok");
        assert_eq!(snapshot.used_percent, 50.0);

        let trailers = grpc_web_trailer_fields(&data);
        assert_eq!(trailers.get("grpc-status").map(String::as_str), Some("0"));
        assert_eq!(trailers.get("grpc-message").map(String::as_str), Some("ok"));
    }

    #[test]
    fn percent_decode_unescapes_grpc_message() {
        assert_eq!(percent_decode("no%20personal%20team"), "no personal team");
        assert_eq!(percent_decode("plain"), "plain");
        // 非法序列原样保留
        assert_eq!(percent_decode("50%ZZ"), "50%ZZ");
        // '%' + ASCII + 多字节字符：不得在字符边界内切片 panic
        assert_eq!(percent_decode("bad%1é"), "bad%1é");
        assert_eq!(percent_decode("%1é"), "%1é");
    }
}
