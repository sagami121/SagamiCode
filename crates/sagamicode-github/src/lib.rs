//! GitHub連携（OAuth Device Flow・REST API・トークン保存）。
//!
//! GPUI非依存。HTTPは ureq（rustls）。トークンは Windows では
//! 資格情報マネージャー、非Windowsでは設定ディレクトリの
//! 権限0600ファイルに保存する。Client Secret は使わない
//! （Device Flow は公開クライアント向け）。

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// OAuth App の Client ID（公開情報）。
pub const CLIENT_ID: &str = "Ov23liymG7NSmh7Ctdag";
/// 要求するスコープ（リポジトリ・Gist・ユーザー情報）。
pub const SCOPES: &str = "repo gist read:user user:email";
const USER_AGENT: &str = "SagamiCode";
/// Windows 資格情報マネージャーのターゲット名。
#[cfg(windows)]
const CRED_TARGET: &str = "SagamiCode:github";
/// 非Windowsでのトークンファイル名（設定ディレクトリ直下）。
#[cfg(not(windows))]
const TOKEN_FILE: &str = "github-token.json";

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn agent() -> ureq::Agent {
    agent_with_timeout(Duration::from_secs(30))
}

fn agent_with_timeout(timeout: Duration) -> ureq::Agent {
    // ring プロバイダを一度だけ登録する（既に登録済みなら無視）
    static PROVIDER: std::sync::Once = std::sync::Once::new();
    PROVIDER.call_once(|| {
        // ring は耐量子アルゴリズム非対応で deprecated だが、
        // GitHub API 接続には十分で Windows ビルドも軽い
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .user_agent(USER_AGENT)
        .build()
        .into()
}

/// Device Flow の開始応答。
#[derive(Clone, Debug)]
pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    /// ポーリング間隔（秒）。
    pub interval: u64,
    /// 有効期限（秒）。
    pub expires_in: u64,
}

/// アクセストークン一式（保存対象）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    /// アクセストークンの失効時刻（Unix秒）。無期限なら None。
    pub expires_at: Option<i64>,
}

impl Tokens {
    /// 失効が近い（60秒以内）か。
    pub fn expiring_soon(&self) -> bool {
        self.expires_at
            .is_some_and(|expires_at| expires_at - now_unix() <= 60)
    }
}

/// GitHubユーザー情報。
#[derive(Clone, Debug, Deserialize)]
pub struct User {
    pub login: String,
    pub name: Option<String>,
    pub avatar_url: String,
    pub email: Option<String>,
}

/// トークンポーリングの結果。
#[derive(Debug)]
pub enum PollOutcome {
    /// まだ承認されていない。
    Pending,
    /// ポーリングが速すぎる（間隔を5秒延ばすこと）。
    SlowDown,
    /// 承認されトークンを取得した。
    Tokens(Tokens),
}

#[derive(Deserialize)]
struct DeviceCodeResponse {
    device_code: String,
    user_code: String,
    verification_uri: String,
    interval: u64,
    expires_in: u64,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: Option<String>,
    refresh_token: Option<String>,
    expires_in: Option<i64>,
    error: Option<String>,
    error_description: Option<String>,
}

fn post_form(url: &str, form: &[(&str, &str)]) -> Result<String, String> {
    let mut response = agent()
        .post(url)
        .header("Accept", "application/json")
        .send_form(form.iter().copied())
        .map_err(|e| e.to_string())?;
    response
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())
}

fn parse_tokens(body: &str) -> Result<PollOutcome, String> {
    let parsed: TokenResponse = serde_json::from_str(body).map_err(|e| e.to_string())?;
    if let Some(error) = parsed.error {
        return match error.as_str() {
            "authorization_pending" => Ok(PollOutcome::Pending),
            "slow_down" => Ok(PollOutcome::SlowDown),
            "expired_token" => Err("expired_token".to_string()),
            "access_denied" => Err("access_denied".to_string()),
            other => Err(parsed
                .error_description
                .unwrap_or_else(|| other.to_string())),
        };
    }
    let access_token = parsed
        .access_token
        .ok_or_else(|| "access_token がありません".to_string())?;
    Ok(PollOutcome::Tokens(Tokens {
        access_token,
        refresh_token: parsed.refresh_token,
        expires_at: parsed.expires_in.map(|secs| now_unix() + secs),
    }))
}

/// Device Flow を開始し、ユーザーコード等を取得する。
pub fn request_device_code() -> Result<DeviceCode, String> {
    let body = post_form(
        "https://github.com/login/device/code",
        &[("client_id", CLIENT_ID), ("scope", SCOPES)],
    )?;
    let parsed: DeviceCodeResponse = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    Ok(DeviceCode {
        device_code: parsed.device_code,
        user_code: parsed.user_code,
        verification_uri: parsed.verification_uri,
        interval: parsed.interval.max(1),
        expires_in: parsed.expires_in,
    })
}

/// トークン取得を1回試みる（ポーリングは呼び出し側）。
pub fn poll_token(device_code: &str) -> Result<PollOutcome, String> {
    let body = post_form(
        "https://github.com/login/oauth/access_token",
        &[
            ("client_id", CLIENT_ID),
            ("device_code", device_code),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
        ],
    )?;
    parse_tokens(&body)
}

/// refresh_token でアクセストークンを更新する。
pub fn refresh_tokens(refresh_token: &str) -> Result<Tokens, String> {
    let body = post_form(
        "https://github.com/login/oauth/access_token",
        &[
            ("client_id", CLIENT_ID),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
        ],
    )?;
    match parse_tokens(&body)? {
        PollOutcome::Tokens(tokens) => Ok(tokens),
        _ => Err("トークンを更新できませんでした".to_string()),
    }
}

/// ログイン中ユーザーの情報を取得する。
pub fn fetch_user(access_token: &str) -> Result<User, String> {
    let mut response = agent()
        .get("https://api.github.com/user")
        .header("Accept", "application/vnd.github+json")
        .header("Authorization", &format!("Bearer {access_token}"))
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call()
        .map_err(|e| e.to_string())?;
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())?;
    serde_json::from_str(&body).map_err(|e| e.to_string())
}

/// コミット作者メールが GitHub の noreply 形式ならユーザー名を取り出す。
/// `123456+username@users.noreply.github.com` /
/// `username@users.noreply.github.com` に対応。それ以外は None。
pub fn username_from_noreply_email(email: &str) -> Option<String> {
    let local = email.trim().strip_suffix("@users.noreply.github.com")?;
    let username = match local.split_once('+') {
        Some((id, username)) if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) => {
            username
        }
        Some(_) => return None,
        None => local,
    };
    // URLにそのまま入れるため、GitHubユーザー名として妥当な文字だけ許可
    let valid = !username.is_empty()
        && username.len() <= 39
        && !username.starts_with('-')
        && !username.ends_with('-')
        && username
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    valid.then(|| username.to_string())
}

/// ログイン中ユーザーのプライマリメールを取得する。
/// `user:email` スコープが無い古いトークンでは失敗し None を返す。
pub fn fetch_primary_email(access_token: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Entry {
        email: String,
        primary: bool,
        verified: bool,
    }
    let mut response = agent()
        .get("https://api.github.com/user/emails")
        .header("Accept", "application/vnd.github+json")
        .header("Authorization", &format!("Bearer {access_token}"))
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call()
        .ok()?;
    let body = response.body_mut().read_to_string().ok()?;
    let entries: Vec<Entry> = serde_json::from_str(&body).ok()?;
    entries
        .iter()
        .find(|entry| entry.primary && entry.verified)
        .or_else(|| entries.iter().find(|entry| entry.verified))
        .map(|entry| entry.email.clone())
}

/// アバター画像をダウンロードする（最大1MB）。
pub fn download_avatar(url: &str) -> Result<Vec<u8>, String> {
    download_image(url, 1024 * 1024)
}

/// 画像をダウンロードする（Markdownプレビューのリモート画像用）。
/// http / https のみ、サイズ上限と15秒タイムアウト付き。
pub fn download_image(url: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err("http/https 以外のURLは取得しません".to_string());
    }
    let mut response = agent_with_timeout(Duration::from_secs(15))
        .get(url)
        .header("Accept", "image/*")
        .call()
        .map_err(|e| e.to_string())?;
    response
        .body_mut()
        .with_config()
        .limit(max_bytes)
        .read_to_vec()
        .map_err(|e| e.to_string())
}

// ---------- Gist / Issue / PR ----------

fn api_get(access_token: &str, url: &str) -> Result<String, String> {
    let mut response = agent()
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .header("Authorization", &format!("Bearer {access_token}"))
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call()
        .map_err(|e| e.to_string())?;
    response
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())
}

/// Gistを作成し、html_urlを返す。
pub fn create_gist(
    access_token: &str,
    filename: &str,
    content: &str,
    public: bool,
    description: &str,
) -> Result<String, String> {
    #[derive(Serialize)]
    struct File<'a> {
        content: &'a str,
    }
    #[derive(Serialize)]
    struct Body<'a> {
        description: &'a str,
        public: bool,
        files: std::collections::HashMap<&'a str, File<'a>>,
    }
    #[derive(Deserialize)]
    struct Response {
        html_url: String,
    }
    let body = Body {
        description,
        public,
        files: [(filename, File { content })].into_iter().collect(),
    };
    let mut response = agent()
        .post("https://api.github.com/gists")
        .header("Accept", "application/vnd.github+json")
        .header("Authorization", &format!("Bearer {access_token}"))
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send_json(&body)
        .map_err(|e| e.to_string())?;
    let text = response
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())?;
    let parsed: Response = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    Ok(parsed.html_url)
}

/// Issue / PR の1件。
#[derive(Clone, Debug, Deserialize)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    pub html_url: String,
    pub state: String,
    pub user: IssueUser,
    /// PRの場合のみ存在する（Issue一覧APIはPRも混ざる）。
    #[serde(default)]
    pub pull_request: Option<serde_json::Value>,
    #[serde(default)]
    pub draft: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct IssueUser {
    pub login: String,
}

impl Issue {
    pub fn is_pull_request(&self) -> bool {
        self.pull_request.is_some()
    }
}

/// リポジトリのオープンなIssue（PR含む）を最大50件取得する。
pub fn list_issues(access_token: &str, owner: &str, repo: &str) -> Result<Vec<Issue>, String> {
    let url = format!("https://api.github.com/repos/{owner}/{repo}/issues?state=open&per_page=50");
    let body = api_get(access_token, &url)?;
    serde_json::from_str(&body).map_err(|e| e.to_string())
}

/// git remote URL から GitHub の (owner, repo) を取り出す。
/// https / ssh（git@github.com:owner/repo.git）/ ssh:// 形式に対応。
/// GitHub以外・解析不能なら None。
pub fn parse_github_remote(url: &str) -> Option<(String, String)> {
    let url = url.trim();
    let rest = if let Some(rest) = url.strip_prefix("git@github.com:") {
        rest
    } else if let Some(rest) = url.strip_prefix("ssh://git@github.com/") {
        rest
    } else if let Some(rest) = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("http://github.com/"))
    {
        rest
    } else {
        return None;
    };
    let rest = rest.trim_end_matches('/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let mut parts = rest.split('/');
    let owner = parts.next()?;
    let repo = parts.next()?;
    if owner.is_empty() || repo.is_empty() || parts.next().is_some() {
        return None;
    }
    Some((owner.to_string(), repo.to_string()))
}

// ---------- トークン保存 ----------

/// トークンを保存する。`config_dir` は非Windowsでのみ使う。
pub fn save_tokens(config_dir: &Path, tokens: &Tokens) -> Result<(), String> {
    let json = serde_json::to_string(tokens).map_err(|e| e.to_string())?;
    save_secret(config_dir, &json)
}

/// 保存済みトークンを読み込む。なければ None。
pub fn load_tokens(config_dir: &Path) -> Option<Tokens> {
    let json = load_secret(config_dir)?;
    serde_json::from_str(&json).ok()
}

/// 保存済みトークンを削除する（ログアウト）。
pub fn delete_tokens(config_dir: &Path) {
    delete_secret(config_dir);
}

#[cfg(windows)]
fn save_secret(_config_dir: &Path, secret: &str) -> Result<(), String> {
    use windows_sys::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredWriteW,
    };
    let target: Vec<u16> = CRED_TARGET.encode_utf16().chain([0]).collect();
    let user: Vec<u16> = "github".encode_utf16().chain([0]).collect();
    let blob = secret.as_bytes();
    // SAFETY: target / user / blob は呼び出し中だけ生きるローカルバッファ。
    unsafe {
        let mut credential: CREDENTIALW = std::mem::zeroed();
        credential.Type = CRED_TYPE_GENERIC;
        credential.TargetName = target.as_ptr() as *mut u16;
        credential.CredentialBlobSize = blob.len() as u32;
        credential.CredentialBlob = blob.as_ptr() as *mut u8;
        credential.Persist = CRED_PERSIST_LOCAL_MACHINE;
        credential.UserName = user.as_ptr() as *mut u16;
        if CredWriteW(&credential, 0) == 0 {
            return Err(format!(
                "資格情報マネージャーへ保存できませんでした ({})",
                std::io::Error::last_os_error()
            ));
        }
    }
    Ok(())
}

#[cfg(windows)]
fn load_secret(_config_dir: &Path) -> Option<String> {
    use windows_sys::Win32::Security::Credentials::{
        CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW,
    };
    let target: Vec<u16> = CRED_TARGET.encode_utf16().chain([0]).collect();
    // SAFETY: CredReadW が確保した領域は CredFree で解放する。
    unsafe {
        let mut credential: *mut CREDENTIALW = std::ptr::null_mut();
        if CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) == 0
            || credential.is_null()
        {
            return None;
        }
        let blob = std::slice::from_raw_parts(
            (*credential).CredentialBlob,
            (*credential).CredentialBlobSize as usize,
        );
        let secret = String::from_utf8(blob.to_vec()).ok();
        CredFree(credential as *const std::ffi::c_void);
        secret
    }
}

#[cfg(windows)]
fn delete_secret(_config_dir: &Path) {
    use windows_sys::Win32::Security::Credentials::{CRED_TYPE_GENERIC, CredDeleteW};
    let target: Vec<u16> = CRED_TARGET.encode_utf16().chain([0]).collect();
    // SAFETY: target は呼び出し中だけ生きるローカルバッファ。
    unsafe {
        CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0);
    }
}

#[cfg(not(windows))]
fn save_secret(config_dir: &Path, secret: &str) -> Result<(), String> {
    use std::io::Write;
    std::fs::create_dir_all(config_dir).map_err(|e| e.to_string())?;
    let path = config_dir.join(TOKEN_FILE);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&path).map_err(|e| e.to_string())?;
    file.write_all(secret.as_bytes())
        .map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

#[cfg(not(windows))]
fn load_secret(config_dir: &Path) -> Option<String> {
    std::fs::read_to_string(config_dir.join(TOKEN_FILE)).ok()
}

#[cfg(not(windows))]
fn delete_secret(config_dir: &Path) {
    let _ = std::fs::remove_file(config_dir.join(TOKEN_FILE));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_pending_and_slow_down() {
        assert!(matches!(
            parse_tokens(r#"{"error":"authorization_pending"}"#),
            Ok(PollOutcome::Pending)
        ));
        assert!(matches!(
            parse_tokens(r#"{"error":"slow_down"}"#),
            Ok(PollOutcome::SlowDown)
        ));
        assert!(parse_tokens(r#"{"error":"expired_token"}"#).is_err());
        assert!(parse_tokens(r#"{"error":"access_denied"}"#).is_err());
    }

    #[test]
    fn parse_tokens_with_refresh() {
        let outcome =
            parse_tokens(r#"{"access_token":"gho_x","refresh_token":"ghr_y","expires_in":28800}"#)
                .unwrap();
        let PollOutcome::Tokens(tokens) = outcome else {
            panic!("tokens expected");
        };
        assert_eq!(tokens.access_token, "gho_x");
        assert_eq!(tokens.refresh_token.as_deref(), Some("ghr_y"));
        assert!(tokens.expires_at.unwrap() > now_unix());
        assert!(!tokens.expiring_soon());
    }

    #[test]
    fn parse_remote_forms() {
        for url in [
            "https://github.com/sagami121/SagamiCode.git",
            "https://github.com/sagami121/SagamiCode",
            "git@github.com:sagami121/SagamiCode.git",
            "ssh://git@github.com/sagami121/SagamiCode.git",
        ] {
            assert_eq!(
                parse_github_remote(url),
                Some(("sagami121".to_string(), "SagamiCode".to_string())),
                "{url}"
            );
        }
        assert_eq!(parse_github_remote("https://example.com/a/b.git"), None);
        assert_eq!(parse_github_remote("https://github.com/onlyowner"), None);
    }

    #[test]
    fn username_from_noreply() {
        assert_eq!(
            username_from_noreply_email("123456+sagami121@users.noreply.github.com"),
            Some("sagami121".to_string())
        );
        assert_eq!(
            username_from_noreply_email("sagami121@users.noreply.github.com"),
            Some("sagami121".to_string())
        );
        assert_eq!(username_from_noreply_email("someone@example.com"), None);
        assert_eq!(
            username_from_noreply_email("abc+user@users.noreply.github.com"),
            None
        );
        assert_eq!(
            username_from_noreply_email("bad/name@users.noreply.github.com"),
            None
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn token_file_roundtrip() {
        let dir = std::env::temp_dir().join(format!("sagamicode-github-test-{}", now_unix()));
        let tokens = Tokens {
            access_token: "gho_x".to_string(),
            refresh_token: Some("ghr_y".to_string()),
            expires_at: Some(123),
        };
        save_tokens(&dir, &tokens).unwrap();
        let loaded = load_tokens(&dir).unwrap();
        assert_eq!(loaded.access_token, "gho_x");
        delete_tokens(&dir);
        assert!(load_tokens(&dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
