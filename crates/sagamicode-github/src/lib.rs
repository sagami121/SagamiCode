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

// ---------- アップデート（GitHub Releases） ----------

/// SagamiCode 自身のリポジトリ（アップデート確認先）。
pub const UPDATE_OWNER: &str = "sagami121";
pub const UPDATE_REPO: &str = "SagamiCode";

/// GitHub Release の添付ファイル。
#[derive(Clone, Debug, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
}

/// GitHub Release 1件。
#[derive(Clone, Debug, Deserialize)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub name: Option<String>,
    /// リリースノート本文（Markdown）。
    #[serde(default)]
    pub body: Option<String>,
    pub html_url: String,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub assets: Vec<ReleaseAsset>,
}

impl Release {
    /// 表示用バージョン（タグの先頭 `v` を除いたもの）。
    pub fn version(&self) -> &str {
        self.tag_name.strip_prefix('v').unwrap_or(&self.tag_name)
    }

    /// Windows用インストーラー（MSI優先、無ければzip）を選ぶ。
    pub fn windows_asset(&self) -> Option<&ReleaseAsset> {
        self.assets
            .iter()
            .find(|asset| asset.name.to_ascii_lowercase().ends_with(".msi"))
            .or_else(|| {
                self.assets
                    .iter()
                    .find(|asset| asset.name.to_ascii_lowercase().ends_with(".zip"))
            })
    }
}

/// 最新リリースを取得する（公開リポジトリなのでトークン不要）。
/// `/releases/latest` は draft / prerelease を含まない。
pub fn fetch_latest_release(owner: &str, repo: &str) -> Result<Release, String> {
    let url = format!("https://api.github.com/repos/{owner}/{repo}/releases/latest");
    let mut response = agent()
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call()
        .map_err(|e| e.to_string())?;
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())?;
    serde_json::from_str(&body).map_err(|e| e.to_string())
}

/// バージョン文字列を比較可能な形に分解する。
/// `v1.2.3` / `1.2.3` / `1.2` / `1.2.3-rc.1` / `1.2.3+build` に対応。
/// 戻り値は（major, minor, patch, プレリリース識別子の列）。
/// プレリリースが無い（正式版）場合は空列で、同じ数値の
/// プレリリース版より新しいものとして扱う（semver準拠）。
fn parse_version(value: &str) -> Option<(u64, u64, u64, Vec<String>)> {
    let value = value.trim().strip_prefix('v').unwrap_or(value.trim());
    // ビルドメタデータ（+以降）は比較に使わない
    let value = value.split('+').next().unwrap_or(value);
    let (core, prerelease) = match value.split_once('-') {
        Some((core, pre)) => (core, pre),
        None => (value, ""),
    };
    let mut parts = core.split('.');
    let major: u64 = parts.next()?.parse().ok()?;
    let minor: u64 = match parts.next() {
        Some(part) => part.parse().ok()?,
        None => 0,
    };
    let patch: u64 = match parts.next() {
        Some(part) => part.parse().ok()?,
        None => 0,
    };
    if parts.next().is_some() {
        return None;
    }
    let prerelease = if prerelease.is_empty() {
        Vec::new()
    } else {
        prerelease.split('.').map(str::to_string).collect()
    };
    Some((major, minor, patch, prerelease))
}

/// プレリリース識別子同士の比較（semver: 数値は数値として、
/// 数値 < 英数字、短い列 < 長い列）。
fn compare_prerelease(a: &[String], b: &[String]) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    // 正式版（空列）はプレリリース版より新しい
    match (a.is_empty(), b.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        (false, false) => {}
    }
    for (left, right) in a.iter().zip(b.iter()) {
        let ordering = match (left.parse::<u64>(), right.parse::<u64>()) {
            (Ok(l), Ok(r)) => l.cmp(&r),
            (Ok(_), Err(_)) => Ordering::Less,
            (Err(_), Ok(_)) => Ordering::Greater,
            (Err(_), Err(_)) => left.cmp(right),
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    a.len().cmp(&b.len())
}

/// `latest` が `current` より新しいバージョンか。
/// どちらか解析できない場合は false（誤って更新を促さない）。
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    let (Some(current), Some(latest)) = (parse_version(current), parse_version(latest)) else {
        return false;
    };
    let core = (latest.0, latest.1, latest.2).cmp(&(current.0, current.1, current.2));
    match core {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => {
            compare_prerelease(&latest.3, &current.3) == std::cmp::Ordering::Greater
        }
    }
}

/// ダウンロードがキャンセルされたことを示すエラー文字列。
pub const DOWNLOAD_CANCELLED: &str = "download_cancelled";

/// ファイルをダウンロードして `dest` に保存する（httpsのみ）。
/// `progress(ダウンロード済みバイト数, 総バイト数)` を進捗ごとに呼ぶ
/// （総バイト数は不明なら0）。`cancel` が立ったら中断して
/// [`DOWNLOAD_CANCELLED`] を返し、書きかけファイルは消す。
/// 戻り値は保存したバイト数。
pub fn download_file(
    url: &str,
    dest: &Path,
    cancel: &std::sync::atomic::AtomicBool,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<u64, String> {
    use std::io::{Read, Write};
    use std::sync::atomic::Ordering;
    if !url.starts_with("https://") {
        return Err("https 以外のURLは取得しません".to_string());
    }
    // 大きなファイルでも全体タイムアウトで切れないよう、
    // 接続と1回の読み取りだけにタイムアウトを付ける
    static PROVIDER: std::sync::Once = std::sync::Once::new();
    PROVIDER.call_once(|| {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(None)
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_per_read(Some(Duration::from_secs(60)))
        .user_agent(USER_AGENT)
        .build()
        .into();
    let mut response = agent
        .get(url)
        .header("Accept", "application/octet-stream")
        .call()
        .map_err(|e| e.to_string())?;
    let total = response
        .headers()
        .get("content-length")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    // 書きかけを最終ファイル名で残さないよう一時名に書いてから置き換える
    let temp = dest.with_extension("part");
    let result = (|| -> Result<u64, String> {
        let mut reader = response.body_mut().as_reader();
        let mut file = std::fs::File::create(&temp).map_err(|e| e.to_string())?;
        let mut downloaded = 0u64;
        let mut buffer = [0u8; 64 * 1024];
        progress(0, total);
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(DOWNLOAD_CANCELLED.to_string());
            }
            let read = reader.read(&mut buffer).map_err(|e| e.to_string())?;
            if read == 0 {
                break;
            }
            file.write_all(&buffer[..read]).map_err(|e| e.to_string())?;
            downloaded += read as u64;
            progress(downloaded, total);
        }
        file.sync_all().map_err(|e| e.to_string())?;
        drop(file);
        std::fs::rename(&temp, dest).map_err(|e| e.to_string())?;
        Ok(downloaded)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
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

    #[test]
    fn version_comparison() {
        assert!(is_newer_version("0.1.0", "v0.2.0"));
        assert!(is_newer_version("0.1.0", "0.1.1"));
        assert!(is_newer_version("0.1.0", "v1.0.0"));
        assert!(!is_newer_version("0.1.0", "v0.1.0"));
        assert!(!is_newer_version("0.2.0", "v0.1.9"));
        assert!(!is_newer_version("1.0.0", "v0.9.9"));
        // プレリリースは正式版より古い
        assert!(is_newer_version("0.2.0-rc.1", "v0.2.0"));
        assert!(!is_newer_version("0.2.0", "v0.2.0-rc.1"));
        assert!(is_newer_version("0.1.0", "v0.2.0-rc.1"));
        assert!(is_newer_version("0.2.0-rc.1", "v0.2.0-rc.2"));
        assert!(is_newer_version("0.2.0-alpha", "v0.2.0-alpha.1"));
        assert!(is_newer_version("0.2.0-alpha.1", "v0.2.0-alpha.beta"));
        // ビルドメタデータは無視、省略形も受け付ける
        assert!(!is_newer_version("0.1.0", "v0.1.0+build5"));
        assert!(is_newer_version("0.1", "v0.2"));
        // 解析できないものは更新扱いにしない
        assert!(!is_newer_version("0.1.0", "latest"));
        assert!(!is_newer_version("dev", "v9.9.9"));
        assert!(!is_newer_version("0.1.0", ""));
    }

    #[test]
    fn release_asset_selection() {
        let release: Release = serde_json::from_str(
            r#"{
                "tag_name": "v0.2.0",
                "name": "SagamiCode v0.2.0",
                "body": "notes",
                "html_url": "https://github.com/sagami121/SagamiCode/releases/tag/v0.2.0",
                "assets": [
                    {"name": "SagamiCode-0.2.0-windows-x64.zip",
                     "browser_download_url": "https://example.com/a.zip", "size": 10},
                    {"name": "SagamiCode-0.2.0-Windows-Setup.msi",
                     "browser_download_url": "https://example.com/a.msi", "size": 20},
                    {"name": "SagamiCode-0.2.0-Windows-Setup.msi.sha256",
                     "browser_download_url": "https://example.com/a.sha256", "size": 1}
                ]
            }"#,
        )
        .unwrap();
        assert_eq!(release.version(), "0.2.0");
        assert_eq!(
            release.windows_asset().map(|asset| asset.name.as_str()),
            Some("SagamiCode-0.2.0-Windows-Setup.msi")
        );
        let zip_only: Release = serde_json::from_str(
            r#"{"tag_name":"v0.2.0","html_url":"https://example.com",
                "assets":[{"name":"a.zip","browser_download_url":"https://example.com/a.zip"}]}"#,
        )
        .unwrap();
        assert_eq!(
            zip_only.windows_asset().map(|asset| asset.name.as_str()),
            Some("a.zip")
        );
        let none: Release =
            serde_json::from_str(r#"{"tag_name":"v0.2.0","html_url":"https://example.com"}"#)
                .unwrap();
        assert!(none.windows_asset().is_none());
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
