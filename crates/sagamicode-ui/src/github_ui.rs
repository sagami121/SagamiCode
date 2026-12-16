//! GitHubログイン（Device Flow）のUI状態と処理。
//!
//! HTTP・トークン保存は `sagamicode-github` クレート。ここでは
//! バックグラウンド実行と状態遷移だけを持つ。ブラウザ起動は
//! GPUI標準の `cx.open_url`（ShellExecute直接呼び出しは再入で
//! クラッシュした前例があるため使わない）。

use crate::{NoteApp, config, t, tf};
use gpui::{Context, Image, ImageFormat};
use sagamicode_github as github;
use std::sync::Arc;
use std::time::Duration;

pub enum GithubState {
    LoggedOut,
    /// デバイスコード取得中。
    Starting,
    /// ブラウザでの承認待ち。
    Waiting {
        user_code: String,
        verification_uri: String,
    },
    LoggedIn {
        user: github::User,
        avatar: Option<Arc<Image>>,
    },
}

fn avatar_image(bytes: Vec<u8>) -> Option<Arc<Image>> {
    let format = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        ImageFormat::Png
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        ImageFormat::Jpeg
    } else {
        return None;
    };
    Some(Arc::new(Image::from_bytes(format, bytes)))
}

/// トークンからユーザー情報とアバターを取得する（バックグラウンド用）。
fn fetch_user_and_avatar(
    tokens: &github::Tokens,
) -> Result<(github::User, Option<Arc<Image>>), String> {
    let user = github::fetch_user(&tokens.access_token)?;
    let avatar = github::download_avatar(&user.avatar_url)
        .ok()
        .and_then(avatar_image);
    Ok((user, avatar))
}

impl NoteApp {
    /// 起動時: 保存済みトークンがあればログイン状態を復元する。
    pub fn github_restore(&mut self, cx: &mut Context<Self>) {
        let generation = self.github_generation;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let dir = config::config_dir();
                    let mut tokens = github::load_tokens(&dir)?;
                    if tokens.expiring_soon() {
                        if let Some(refresh) = tokens.refresh_token.clone() {
                            if let Ok(refreshed) = github::refresh_tokens(&refresh) {
                                tokens = refreshed;
                                let _ = github::save_tokens(&dir, &tokens);
                            }
                        }
                    }
                    fetch_user_and_avatar(&tokens).ok()
                })
                .await;
            if let Some((user, avatar)) = result {
                let _ = this.update(cx, |this, cx| {
                    if this.github_generation == generation
                        && matches!(this.github_state, GithubState::LoggedOut)
                    {
                        this.github_state = GithubState::LoggedIn { user, avatar };
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    /// 「GitHubでログイン」: デバイスコード取得→ブラウザ→承認ポーリング。
    pub fn github_login(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.github_state,
            GithubState::Starting | GithubState::Waiting { .. } | GithubState::LoggedIn { .. }
        ) {
            return;
        }
        self.github_generation += 1;
        let generation = self.github_generation;
        self.github_state = GithubState::Starting;
        cx.spawn(async move |this, cx| {
            let device = cx
                .background_executor()
                .spawn(async move { github::request_device_code() })
                .await;
            let device = match device {
                Ok(device) => device,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.github_generation == generation {
                            this.github_state = GithubState::LoggedOut;
                            this.status = tf("github.login_failed", &[("error", &error)]);
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let alive = this.update(cx, |this, cx| {
                if this.github_generation != generation {
                    return false;
                }
                this.github_state = GithubState::Waiting {
                    user_code: device.user_code.clone(),
                    verification_uri: device.verification_uri.clone(),
                };
                cx.open_url(&device.verification_uri);
                cx.notify();
                true
            });
            if !matches!(alive, Ok(true)) {
                return;
            }
            let mut interval = device.interval.max(1);
            let mut waited = 0u64;
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(interval))
                    .await;
                waited += interval;
                if waited > device.expires_in {
                    let _ = this.update(cx, |this, cx| {
                        if this.github_generation == generation {
                            this.github_state = GithubState::LoggedOut;
                            this.status = t("github.expired").to_string();
                            cx.notify();
                        }
                    });
                    return;
                }
                // キャンセル／ログアウトで世代が変わったら止める
                let current = this.update(cx, |this, _| this.github_generation == generation);
                if !matches!(current, Ok(true)) {
                    return;
                }
                let device_code = device.device_code.clone();
                let outcome = cx
                    .background_executor()
                    .spawn(async move { github::poll_token(&device_code) })
                    .await;
                match outcome {
                    Ok(github::PollOutcome::Pending) => {}
                    Ok(github::PollOutcome::SlowDown) => interval += 5,
                    Ok(github::PollOutcome::Tokens(tokens)) => {
                        let result = cx
                            .background_executor()
                            .spawn(async move {
                                let dir = config::config_dir();
                                let _ = github::save_tokens(&dir, &tokens);
                                fetch_user_and_avatar(&tokens)
                            })
                            .await;
                        let _ = this.update(cx, |this, cx| {
                            if this.github_generation != generation {
                                return;
                            }
                            match result {
                                Ok((user, avatar)) => {
                                    this.status = tf("github.logged_in", &[("login", &user.login)]);
                                    this.github_state = GithubState::LoggedIn { user, avatar };
                                }
                                Err(error) => {
                                    this.github_state = GithubState::LoggedOut;
                                    this.status = tf("github.login_failed", &[("error", &error)]);
                                }
                            }
                            cx.notify();
                        });
                        return;
                    }
                    Err(error) => {
                        let _ = this.update(cx, |this, cx| {
                            if this.github_generation == generation {
                                this.github_state = GithubState::LoggedOut;
                                this.status = if error == "expired_token" {
                                    t("github.expired").to_string()
                                } else if error == "access_denied" {
                                    t("github.denied").to_string()
                                } else {
                                    tf("github.login_failed", &[("error", &error)])
                                };
                                cx.notify();
                            }
                        });
                        return;
                    }
                }
            }
        })
        .detach();
    }

    /// 承認待ちをキャンセルする。
    pub fn github_cancel(&mut self) {
        self.github_generation += 1;
        self.github_state = GithubState::LoggedOut;
    }

    /// ログアウト（保存済みトークンを削除）。
    pub fn github_logout(&mut self) {
        self.github_generation += 1;
        self.github_state = GithubState::LoggedOut;
        std::thread::spawn(|| {
            github::delete_tokens(&config::config_dir());
        });
    }

    /// 承認ページをもう一度ブラウザで開く。
    pub fn github_open_browser(&mut self, cx: &mut Context<Self>) {
        if let GithubState::Waiting {
            verification_uri, ..
        } = &self.github_state
        {
            cx.open_url(verification_uri);
        }
    }
}
