use crate::{LauncherError, LauncherPaths, Result};
use chrono::{DateTime, Duration, Utc};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::fs;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AccountKind {
    Offline,
    Microsoft,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub username: String,
    pub uuid: String,
    pub kind: AccountKind,
    pub access_token: String,
    pub ms_refresh_token: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
}

impl Account {
    pub fn offline(username: impl Into<String>) -> Self {
        let username = username.into().trim().to_string();
        // Standard Minecraft offline player UUID (UUIDv3 over "OfflinePlayer:<name>")
        let seed = format!("OfflinePlayer:{username}");
        let uuid = Uuid::new_v3(&Uuid::NAMESPACE_DNS, seed.as_bytes()).simple().to_string();
        Self {
            id: format!("offline_{}", uuid),
            username,
            uuid,
            kind: AccountKind::Offline,
            access_token: "0".to_string(),
            ms_refresh_token: None,
            expires_at: None,
        }
    }

    pub fn user_type(&self) -> &'static str {
        match self.kind {
            AccountKind::Microsoft => "msa",
            AccountKind::Offline => "legacy",
        }
    }

    pub fn is_expired(&self) -> bool {
        match self.expires_at {
            Some(exp) => Utc::now() + Duration::minutes(5) >= exp,
            None => false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AccountStore {
    pub active_id: Option<String>,
    pub accounts: Vec<Account>,
}

impl AccountStore {
    pub fn load(paths: &LauncherPaths) -> Result<Self> {
        if !paths.accounts_file.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&paths.accounts_file)?;
        Ok(serde_json::from_str(&raw)?)
    }

    pub fn save(&self, paths: &LauncherPaths) -> Result<()> {
        let raw = serde_json::to_string_pretty(self)?;
        fs::write(&paths.accounts_file, raw)?;
        Ok(())
    }

    pub fn add_or_update(&mut self, account: Account) {
        if let Some(existing) = self.accounts.iter_mut().find(|a| a.id == account.id) {
            *existing = account.clone();
        } else {
            self.accounts.push(account.clone());
        }
        self.active_id = Some(account.id);
    }

    pub fn remove(&mut self, id: &str) {
        self.accounts.retain(|a| a.id != id);
        if self.active_id.as_deref() == Some(id) {
            self.active_id = self.accounts.first().map(|a| a.id.clone());
        }
    }

    pub fn active(&self) -> Option<&Account> {
        let id = self.active_id.as_deref()?;
        self.accounts.iter().find(|a| a.id == id)
    }
}

/// Device code response returned by Microsoft Entra / OAuth2 endpoint.
#[derive(Debug, Clone, Deserialize)]
pub struct DeviceCodePrompt {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    pub interval: u64,
    pub message: Option<String>,
}

#[derive(Debug, Deserialize)]
struct MsTokenResponse {
    access_token: Option<String>,
    refresh_token: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct XblResponse {
    #[serde(rename = "Token")]
    token: String,
    #[serde(rename = "DisplayClaims")]
    display_claims: XblDisplayClaims,
}

#[derive(Debug, Deserialize)]
struct XblDisplayClaims {
    xui: Vec<XblXui>,
}

#[derive(Debug, Deserialize)]
struct XblXui {
    uhs: String,
}

#[derive(Debug, Deserialize)]
struct McLoginResponse {
    access_token: String,
    expires_in: i64,
}

#[derive(Debug, Deserialize)]
struct McProfileResponse {
    id: String,
    name: String,
}

/// Starts Microsoft OAuth 2.0 Device Authorization flow.
pub async fn start_microsoft_device_code(
    client: &Client,
    client_id: &str,
) -> Result<DeviceCodePrompt> {
    if client_id.trim().is_empty() {
        return Err(LauncherError::Auth(
            "Microsoft Azure Client ID is not configured. Open Settings -> Accounts and set your Azure App Client ID.".into(),
        ));
    }

    let resp = client
        .post("https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode")
        .form(&[
            ("client_id", client_id.trim()),
            ("scope", "XboxLive.SignIn XboxLive.offline_access"),
        ])
        .send()
        .await?
        .error_for_status()?;

    Ok(resp.json::<DeviceCodePrompt>().await?)
}

/// Polls Microsoft token endpoint until the user completes sign-in, then completes the
/// Xbox Live -> XSTS -> Minecraft Services -> Profile authentication chain.
pub async fn complete_microsoft_device_code(
    client: &Client,
    client_id: &str,
    prompt: &DeviceCodePrompt,
) -> Result<Account> {
    let deadline = Utc::now() + Duration::seconds(prompt.expires_in as i64);
    let interval = std::time::Duration::from_secs(prompt.interval.max(3));

    let (ms_access, ms_refresh) = loop {
        if Utc::now() >= deadline {
            return Err(LauncherError::Auth("Microsoft sign-in timed out".into()));
        }
        tokio::time::sleep(interval).await;

        let resp: MsTokenResponse = client
            .post("https://login.microsoftonline.com/consumers/oauth2/v2.0/token")
            .form(&[
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ("client_id", client_id.trim()),
                ("device_code", prompt.device_code.as_str()),
            ])
            .send()
            .await?
            .json()
            .await?;

        if let Some(access) = resp.access_token {
            break (access, resp.refresh_token);
        }

        match resp.error.as_deref() {
            Some("authorization_pending") | Some("slow_down") => continue,
            Some(err) => {
                let desc = resp.error_description.unwrap_or_default();
                return Err(LauncherError::Auth(format!("Microsoft OAuth error ({err}): {desc}")));
            }
            None => return Err(LauncherError::Auth("Unexpected empty OAuth response".into())),
        }
    };

    exchange_ms_token_for_minecraft(client, &ms_access, ms_refresh).await
}

/// Refreshes an existing Microsoft account using its stored OAuth refresh token.
pub async fn refresh_microsoft_account(
    client: &Client,
    client_id: &str,
    account: &Account,
) -> Result<Account> {
    let refresh_token = account
        .ms_refresh_token
        .as_deref()
        .ok_or_else(|| LauncherError::Auth("No refresh token stored for account".into()))?;

    let resp: MsTokenResponse = client
        .post("https://login.microsoftonline.com/consumers/oauth2/v2.0/token")
        .form(&[
            ("grant_type", "refresh_token"),
            ("client_id", client_id.trim()),
            ("refresh_token", refresh_token),
            ("scope", "XboxLive.SignIn XboxLive.offline_access"),
        ])
        .send()
        .await?
        .json()
        .await?;

    let ms_access = resp.access_token.ok_or_else(|| {
        LauncherError::Auth(format!(
            "Failed to refresh Microsoft token: {}",
            resp.error_description.unwrap_or_else(|| "unknown error".into())
        ))
    })?;

    exchange_ms_token_for_minecraft(
        client,
        &ms_access,
        resp.refresh_token.or_else(|| account.ms_refresh_token.clone()),
    )
    .await
}

async fn exchange_ms_token_for_minecraft(
    client: &Client,
    ms_access_token: &str,
    ms_refresh_token: Option<String>,
) -> Result<Account> {
    // 1. Xbox Live token
    let xbl: XblResponse = client
        .post("https://user.auth.xboxlive.com/user/authenticate")
        .json(&serde_json::json!({
            "Properties": {
                "AuthMethod": "RPS",
                "SiteName": "user.auth.xboxlive.com",
                "RpsTicket": format!("d={ms_access_token}")
            },
            "RelyingParty": "http://auth.xboxlive.com",
            "TokenType": "JWT"
        }))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let uhs = xbl
        .display_claims
        .xui
        .first()
        .map(|x| x.uhs.clone())
        .ok_or_else(|| LauncherError::Auth("Missing Xbox user hash (uhs)".into()))?;

    // 2. XSTS token
    let xsts_resp = client
        .post("https://xsts.auth.xboxlive.com/xsts/authorize")
        .json(&serde_json::json!({
            "Properties": {
                "SandboxId": "RETAIL",
                "UserTokens": [xbl.token]
            },
            "RelyingParty": "rp://api.minecraftservices.com/",
            "TokenType": "JWT"
        }))
        .send()
        .await?;

    if !xsts_resp.status().is_success() {
        let status = xsts_resp.status();
        let body = xsts_resp.text().await.unwrap_or_default();
        if body.contains("2148916233") {
            return Err(LauncherError::Auth(
                "This Microsoft account has no Xbox profile yet. Sign in once at xbox.com to create a Gamertag, then retry.".into(),
            ));
        }
        if body.contains("2148916238") {
            return Err(LauncherError::Auth(
                "This is a child Microsoft account and must be added to a Microsoft Family by an adult before signing in.".into(),
            ));
        }
        return Err(LauncherError::Auth(format!(
            "Xbox XSTS authorization failed ({status}): {body}"
        )));
    }
    let xsts: XblResponse = xsts_resp.json().await?;

    // 3. Minecraft Services access token
    let mc_resp = client
        .post("https://api.minecraftservices.com/authentication/login_with_xbox")
        .json(&serde_json::json!({
            "identityToken": format!("XBL3.0 x={uhs};{}", xsts.token)
        }))
        .send()
        .await?;

    if !mc_resp.status().is_success() {
        let status = mc_resp.status();
        let body = mc_resp.text().await.unwrap_or_default();
        if status.as_u16() == 403 {
            return Err(LauncherError::Auth(format!(
                "Minecraft Services rejected this Azure Client ID (403 — Mojang API approval pending/required). Details: {body}"
            )));
        }
        return Err(LauncherError::Auth(format!(
            "Minecraft login_with_xbox failed ({status}): {body}"
        )));
    }
    let mc_auth: McLoginResponse = mc_resp.json().await?;

    // 4. Minecraft profile (UUID & username)
    let profile: McProfileResponse = client
        .get("https://api.minecraftservices.com/minecraft/profile")
        .bearer_auth(&mc_auth.access_token)
        .send()
        .await?
        .error_for_status()
        .map_err(|_| {
            LauncherError::Auth(
                "Could not fetch Minecraft profile — make sure this Microsoft account owns Minecraft: Java Edition.".into(),
            )
        })?
        .json()
        .await?;

    Ok(Account {
        id: format!("msa_{}", profile.id),
        username: profile.name,
        uuid: profile.id,
        kind: AccountKind::Microsoft,
        access_token: mc_auth.access_token,
        ms_refresh_token,
        expires_at: Some(Utc::now() + Duration::seconds(mc_auth.expires_in)),
    })
}
