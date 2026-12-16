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
    /// 起動時: 保存済みトークンの確認中。この間ログイン操作は受け付けない
    /// （先にログインを始めると世代が進み、復元結果が破棄されてしまうため）。
    Restoring,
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
    let mut user = github::fetch_user(&tokens.access_token)?;
    // 公開メール未設定でも自分のコミットと照合できるようプライマリメールで補う
    if user.email.is_none() {
        user.email = github::fetch_primary_email(&tokens.access_token);
    }
    let avatar = github::download_avatar(&user.avatar_url)
        .ok()
        .and_then(avatar_image);
    Ok((user, avatar))
}

impl NoteApp {
    /// 起動時: 保存済みトークンがあればログイン状態を復元する。
    /// 完了までは Restoring にして、ログインボタンを無効表示にする。
    pub fn github_restore(&mut self, cx: &mut Context<Self>) {
        self.github_state = GithubState::Restoring;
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
                    crate::git::set_github_token(Some(tokens.access_token.clone()));
                    fetch_user_and_avatar(&tokens).ok()
                })
                .await;
            // トークンがない／取得に失敗した場合も Restoring のままにせず、
            // 必ず LoggedOut へ戻してログインボタンを有効化する
            let _ = this.update(cx, |this, cx| {
                if this.github_generation == generation
                    && matches!(this.github_state, GithubState::Restoring)
                {
                    this.github_state = match result {
                        Some((user, avatar)) => GithubState::LoggedIn { user, avatar },
                        None => GithubState::LoggedOut,
                    };
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 認証コード専用ダイアログを開く（承認待ち中に閉じていた場合の再表示）。
    pub fn open_github_login_dialog(&mut self) {
        self.github_login_dialog = true;
    }

    /// 認証コードダイアログを閉じるだけ（承認待ち自体は続ける）。
    /// 上部バーの「承認待ち…」や設定カードから再表示できる。
    pub fn close_github_login_dialog(&mut self) {
        self.github_login_dialog = false;
        self.github_login_error = None;
        self.github_code_copied = false;
    }

    /// ダイアログのキャンセル: 承認待ちを止めて閉じる。
    pub fn github_login_cancel_dialog(&mut self) {
        self.github_cancel();
        self.close_github_login_dialog();
    }

    /// 認証コードをクリップボードへコピーする。
    pub fn github_copy_code(&mut self, cx: &mut Context<Self>) {
        if let GithubState::Waiting { user_code, .. } = &self.github_state {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(user_code.clone()));
            self.github_code_copied = true;
        }
    }

    /// 「GitHubでログイン」: 専用ダイアログを開き、デバイスコード取得→
    /// ブラウザ→承認ポーリング。どの入口（設定／上部バー／セットアップ）
    /// からでもコードはダイアログに表示する。
    pub fn github_login(&mut self, cx: &mut Context<Self>) {
        // 復元確認中は始めない（世代を進めると復元結果が破棄される）。
        // どの入口から押されても同じで、表示側も「確認中…」の無効表示にする
        if matches!(
            self.github_state,
            GithubState::LoggedIn { .. } | GithubState::Restoring
        ) {
            return;
        }
        if matches!(
            self.github_state,
            GithubState::Starting | GithubState::Waiting { .. }
        ) {
            self.open_github_login_dialog();
            return;
        }
        self.github_login_dialog = true;
        self.github_login_error = None;
        self.github_code_copied = false;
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
                            let message = tf("github.login_failed", &[("error", &error)]);
                            this.github_login_error = Some(message.clone());
                            this.status = message;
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
                            let message = t("github.expired").to_string();
                            this.github_login_error = Some(message.clone());
                            this.status = message;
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
                        // ここではまだ保存しない。ユーザー情報の取得中に
                        // キャンセル／再ログインされても、保存済みトークンや
                        // git用トークンが残ったり古いアカウントで上書き
                        // したりしないよう、保存は世代チェック後まで遅らせる
                        let (tokens, result) = cx
                            .background_executor()
                            .spawn(async move {
                                let result = fetch_user_and_avatar(&tokens);
                                (tokens, result)
                            })
                            .await;
                        let _ = this.update(cx, |this, cx| {
                            if this.github_generation != generation {
                                return;
                            }
                            // キャンセル／ログアウト／再ログインも同じ
                            // UIスレッドで処理されるため、この世代チェックと
                            // 保存の間に割り込まれることはない。保存自体は
                            // 資格情報マネージャー／小さなファイルへの書き込みで軽い
                            let _ = github::save_tokens(&config::config_dir(), &tokens);
                            crate::git::set_github_token(Some(tokens.access_token.clone()));
                            match result {
                                Ok((user, avatar)) => {
                                    this.status = tf("github.logged_in", &[("login", &user.login)]);
                                    this.github_state = GithubState::LoggedIn { user, avatar };
                                    this.close_github_login_dialog();
                                }
                                Err(error) => {
                                    this.github_state = GithubState::LoggedOut;
                                    let message = tf("github.login_failed", &[("error", &error)]);
                                    this.github_login_error = Some(message.clone());
                                    this.status = message;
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
                                let message = if error == "expired_token" {
                                    t("github.expired").to_string()
                                } else if error == "access_denied" {
                                    t("github.denied").to_string()
                                } else {
                                    tf("github.login_failed", &[("error", &error)])
                                };
                                this.github_login_error = Some(message.clone());
                                this.status = message;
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
        self.close_github_login_dialog();
        self.github_generation += 1;
        crate::git::set_github_token(None);
        self.github_state = GithubState::LoggedOut;
        // 別アカウントで再ログインした際の保存と競合しないよう同期削除する
        // （資格情報マネージャー／ファイル削除で軽い。遅れた削除が
        // 新しいアカウントの保存を消す経路を塞ぐ）
        github::delete_tokens(&config::config_dir());
    }

    /// 履歴グラフの作者アバターをバックグラウンドで先読みする。
    /// noreplyメールからユーザー名が取れる作者だけ対象。取得中／失敗は
    /// キャッシュに None を入れ、ホバーカードは頭文字丸のまま表示する。
    pub fn github_prefetch_commit_avatars(&mut self, emails: Vec<String>, cx: &mut Context<Self>) {
        // 無制限に溜めない（リポジトリを渡り歩いた場合の上限）
        if self.github_avatar_cache.len() > 256 {
            self.github_avatar_cache.clear();
        }
        let mut targets: Vec<(String, String)> = Vec::new();
        for email in emails {
            let key = email.trim().to_ascii_lowercase();
            if key.is_empty() || self.github_avatar_cache.contains_key(&key) {
                continue;
            }
            let Some(username) = github::username_from_noreply_email(&email) else {
                continue;
            };
            // ログイン中ユーザー自身は取得済みアバターを再利用する
            if let GithubState::LoggedIn { user, .. } = &self.github_state
                && user.login.eq_ignore_ascii_case(&username)
            {
                continue;
            }
            self.github_avatar_cache.insert(key.clone(), None);
            targets.push((key, username));
        }
        for (key, username) in targets {
            cx.spawn(async move |this, cx| {
                let image = cx
                    .background_executor()
                    .spawn(async move {
                        let url = format!("https://github.com/{username}.png?size=64");
                        github::download_avatar(&url).ok().and_then(avatar_image)
                    })
                    .await;
                if image.is_some() {
                    let _ = this.update(cx, |this, cx| {
                        this.github_avatar_cache.insert(key, image);
                        cx.notify();
                    });
                }
            })
            .detach();
        }
    }

    /// コミット作者のアバター画像（取得済みの場合のみ）。
    /// ログイン中ユーザーとメール／ユーザー名が一致すれば取得済み画像を再利用。
    pub fn commit_avatar_image(&self, email: &str, author: &str) -> Option<Arc<Image>> {
        if let GithubState::LoggedIn { user, avatar } = &self.github_state
            && let Some(image) = avatar
        {
            let email_matches = user
                .email
                .as_deref()
                .is_some_and(|own| own.trim().eq_ignore_ascii_case(email.trim()));
            let username_matches = github::username_from_noreply_email(email)
                .is_some_and(|username| username.eq_ignore_ascii_case(&user.login));
            // 作者名がログイン名／表示名と一致する場合も自分のコミットとみなす
            let author_matches = !author.trim().is_empty()
                && (author.trim().eq_ignore_ascii_case(&user.login)
                    || user
                        .name
                        .as_deref()
                        .is_some_and(|name| author.trim().eq_ignore_ascii_case(name.trim())));
            if email_matches || username_matches || author_matches {
                return Some(image.clone());
            }
        }
        self.github_avatar_cache
            .get(&email.trim().to_ascii_lowercase())
            .cloned()
            .flatten()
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

/// GitHubダイアログ（Gist公開範囲選択／Issue・PR一覧）。
pub enum GithubDialog {
    GistChoice,
    Issues {
        repo: String,
        /// None=取得中、Some(Err)=失敗、Some(Ok)=一覧
        items: Option<Result<Vec<github::Issue>, String>>,
    },
}

impl NoteApp {
    fn github_logged_in(&self) -> bool {
        matches!(self.github_state, GithubState::LoggedIn { .. })
    }

    /// 保存済みトークンを読み、必要なら更新して返す（バックグラウンド用）。
    fn load_fresh_token() -> Option<String> {
        let dir = config::config_dir();
        let mut tokens = github::load_tokens(&dir)?;
        if tokens.expiring_soon() {
            if let Some(refresh) = tokens.refresh_token.clone() {
                if let Ok(refreshed) = github::refresh_tokens(&refresh) {
                    tokens = refreshed;
                    let _ = github::save_tokens(&dir, &tokens);
                    crate::git::set_github_token(Some(tokens.access_token.clone()));
                }
            }
        }
        Some(tokens.access_token)
    }

    /// Gist共有ダイアログを開く（公開/非公開選択）。
    pub fn github_open_gist(&mut self) {
        if !self.github_logged_in() {
            self.status = t("github.need_login").to_string();
            return;
        }
        if self.tab().is_readonly() {
            self.status = t("github.gist_no_tab").to_string();
            return;
        }
        self.github_dialog = Some(GithubDialog::GistChoice);
    }

    /// 現在タブ（選択範囲があればそれ）をGist作成しURLをコピーする。
    pub fn github_create_gist(&mut self, public: bool, cx: &mut Context<Self>) {
        self.github_dialog = None;
        let tab = self.tab();
        let content = tab
            .buffer
            .selected_text()
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| tab.buffer.text());
        if content.trim().is_empty() {
            self.status = t("github.gist_empty").to_string();
            return;
        }
        let title = tab.display_title();
        let filename = if title.contains('.') {
            title.clone()
        } else {
            format!("{title}.txt")
        };
        self.status = t("github.gist_creating").to_string();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let token =
                        Self::load_fresh_token().ok_or_else(|| "not logged in".to_string())?;
                    github::create_gist(&token, &filename, &content, public, &title)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(url) => {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(url.clone()));
                        this.status = tf("github.gist_created", &[("url", &url)]);
                    }
                    Err(error) => {
                        this.status = tf("github.gist_failed", &[("error", &error)]);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 現在リポジトリのIssue/PR一覧ダイアログを開く。
    pub fn github_open_issues(&mut self, cx: &mut Context<Self>) {
        if !self.github_logged_in() {
            self.status = t("github.need_login").to_string();
            return;
        }
        let Some(path) = self
            .tab()
            .path
            .clone()
            .or_else(|| self.scm.as_ref().map(|scm| scm.status.root.clone()))
        else {
            self.status = t("github.no_repo").to_string();
            return;
        };
        self.github_dialog = Some(GithubDialog::Issues {
            repo: String::new(),
            items: None,
        });
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let url =
                        crate::git::remote_url(&path).ok_or_else(|| "no remote".to_string())?;
                    let (owner, repo) = github::parse_github_remote(&url)
                        .ok_or_else(|| "not github".to_string())?;
                    let token =
                        Self::load_fresh_token().ok_or_else(|| "not logged in".to_string())?;
                    let items = github::list_issues(&token, &owner, &repo)?;
                    Ok::<_, String>((format!("{owner}/{repo}"), items))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(GithubDialog::Issues { repo, items }) = &mut this.github_dialog {
                    match result {
                        Ok((name, list)) => {
                            *repo = name;
                            *items = Some(Ok(list));
                        }
                        Err(error) => {
                            *items = Some(Err(error));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn github_close_dialog(&mut self) {
        self.github_dialog = None;
    }
}
