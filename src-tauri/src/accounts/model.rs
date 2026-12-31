use serde::{Deserialize, Serialize};

pub type Result<T> = std::result::Result<T, AuthError>;

// Only these codes can cross the WebView boundary. HTTP bodies, callback URLs,
// command output and reqwest errors may contain credentials.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AuthError {
    Network,
    RateLimited,
    Denied,
    Expired,
    Reauthorize,
    InvalidResponse,
    NoQuota,
    Unavailable,
    DifferentAccount,
    NotSignedIn,
    AlreadySignedIn,
    ClientMissing,
    ClientRequired,
    Browser,
    PortBusy,
    Storage,
    Busy,
    Cancelled,
    InvalidRequest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    CodexOauth,
    GithubCopilot,
    XaiOauth,
    ClaudeOfficial,
    KimiOauth,
    DshAccount,
    StepcodeOauth,
    AgyOauth,
    WorkbuddyAccount,
    CodebuddyOauth,
    GrokbuildDesktopAccount,
    QoderOauth,
}

impl Provider {
    pub fn supports_quota(self) -> bool {
        !matches!(self, Self::GrokbuildDesktopAccount | Self::QoderOauth)
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Region {
    #[default]
    Cn,
    Global,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    Browser,
    DeviceCode,
    Current,
    Cli,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginRequest {
    pub provider: Provider,
    pub method: Method,
    #[serde(default)]
    pub region: Region,
    pub target_id: Option<String>,
    pub github_domain: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Tokens {
    pub access: String,
    pub refresh: Option<String>,
    pub expires_at: Option<i64>,
    pub workspace: Option<String>,
    pub device: Option<String>,
}

// This type is used only in the protected store. A current-client link never
// copies or rotates the client's refresh token.
#[derive(Clone, Serialize, Deserialize)]
pub enum Credential {
    Owned(Tokens),
    Current,
    // Created in an isolated CLI directory during an explicit sign-in. Native
    // clients handle renewal. Their files are staged only for that invocation.
    Claude {
        account: serde_json::Value,
        oauth: serde_json::Value,
    },
    Qoder {
        machine: String,
        encrypted_user: String,
    },
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Entry {
    pub profile: Profile,
    pub identity: String,
    pub credential: Credential,
    pub generation: u64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub id: String,
    pub provider: Provider,
    pub login: String,
    pub region: Region,
    pub domain: Option<String>,
    pub linked: bool,
    pub plan: Option<String>,
    pub quota: Option<Quota>,
    pub error: Option<AuthError>,
    pub attempted_at: Option<i64>,
}

impl Entry {
    pub fn new(
        request: &LoginRequest,
        identity: String,
        login: String,
        plan: Option<String>,
        credential: Credential,
    ) -> Result<Self> {
        if identity.trim().is_empty() || login.trim().is_empty() {
            return Err(AuthError::InvalidResponse);
        }
        Ok(Self {
            profile: Profile {
                id: uuid::Uuid::new_v4().to_string(),
                provider: request.provider,
                login: login
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(160)
                    .collect(),
                region: request.region,
                domain: request.github_domain.clone(),
                linked: matches!(credential, Credential::Current),
                plan,
                quota: None,
                error: None,
                attempted_at: None,
            },
            identity,
            credential,
            generation: 0,
        })
    }

    pub fn same_user(&self, other: &Self) -> bool {
        self.profile.provider == other.profile.provider
            && self.profile.region == other.profile.region
            && self.profile.domain == other.profile.domain
            && self.identity == other.identity
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Limit {
    pub name: String,
    pub remaining_percent: Option<f64>,
    pub remaining: Option<f64>,
    pub total: Option<f64>,
    pub unit: Option<String>,
    pub resets_at: Option<i64>,
    pub unlimited: bool,
}

impl Limit {
    pub fn used(name: &str, used: f64, resets_at: Option<i64>) -> Self {
        Self {
            name: name.into(),
            remaining_percent: Some((100.0 - used).clamp(0.0, 100.0)),
            resets_at,
            ..Default::default()
        }
    }

    pub fn balance(name: &str, remaining: f64, total: Option<f64>, unit: &str) -> Self {
        Self {
            name: name.into(),
            remaining: Some(remaining),
            total,
            unit: Some(unit.into()),
            remaining_percent: total
                .filter(|n| *n > 0.0)
                .map(|n| (remaining / n * 100.0).clamp(0.0, 100.0)),
            ..Default::default()
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Quota {
    pub limits: Vec<Limit>,
    pub fetched_at: i64,
}

impl Quota {
    pub fn new(limits: Vec<Limit>) -> Result<Self> {
        if limits.is_empty() {
            return Err(AuthError::NoQuota);
        }
        Ok(Self {
            limits,
            fetched_at: now(),
        })
    }
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Preferences {
    pub auto_refresh: bool,
    pub open_browser: bool,
    pub show_in_island: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            auto_refresh: true,
            open_browser: true,
            show_in_island: true,
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginInfo {
    pub id: String,
    pub provider: Provider,
    pub url: Option<String>,
    pub user_code: Option<String>,
    pub expires_at: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub revision: u64,
    pub accounts: Vec<Profile>,
    pub selected_id: Option<String>,
    pub preferences: Preferences,
    pub login: Option<LoginInfo>,
}
