//! ソフトのアップデート（GitHub Releases の確認・ダウンロード・
//! インストーラー起動・更新後 Changelog 表示）。
//!
//! 確認は起動時と定期（6時間おき）。公開リポジトリの API を
//! トークンなしで叩くため、頻度は控えめにする。更新があると
//! 上部バー（GitHubアカウント表示の左）に更新ボタンを出す。
//! Windows では MSI をダウンロードしてインストーラーを起動し、
//! アプリを終了する（zip しか無い場合はダウンロードして
//! エクスプローラーで表示し、手動展開を案内する）。
//! 非 Windows では Release ページを開く案内のみ。
//!
//! 更新開始前に「次回起動時に Changelog 表示」フラグと対象
//! バージョン・リリースノートを config に保存し、次回起動時に
//! 同梱の CHANGELOG.md（無ければ保存したノート）をタブで表示して
//! フラグを消す。

use crate::{Buffer, Encoding, MdMode, Newline, NoteApp, Tab, next_tab_id, t, tf};
use gpui::Context;
use sagamicode_github as github;
#[cfg(windows)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// 現在のバージョン（Cargo.toml の workspace version）。
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// 定期確認の間隔（未認証 API のレート制限に配慮して控えめに）。
const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

// Downloading / Failed は Windows のダウンロード経路でのみ生成する
#[cfg_attr(not(windows), allow(dead_code))]
pub enum UpdateState {
    Idle,
    Checking,
    /// 新しいバージョンがある（上部バーに更新ボタンを表示）。
    Available(github::Release),
    Downloading {
        release: github::Release,
        downloaded: u64,
        total: u64,
    },
    Failed {
        release: Option<github::Release>,
        error: String,
    },
}

pub struct UpdateUi {
    pub state: UpdateState,
    pub dialog_open: bool,
    /// 設定画面のカードに出す直近の結果（確認中／最新／失敗等）。
    pub message: Option<String>,
    last_check: Option<Instant>,
    /// 古い非同期結果を捨てるための世代番号。
    generation: u64,
    cancel: Arc<AtomicBool>,
}

impl Default for UpdateUi {
    fn default() -> Self {
        Self {
            state: UpdateState::Idle,
            dialog_open: false,
            message: None,
            last_check: None,
            generation: 0,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl UpdateUi {
    /// 更新ボタン／ダイアログの対象リリース（あれば）。
    pub fn release(&self) -> Option<&github::Release> {
        match &self.state {
            UpdateState::Available(release) => Some(release),
            UpdateState::Downloading { release, .. } => Some(release),
            UpdateState::Failed { release, .. } => release.as_ref(),
            UpdateState::Idle | UpdateState::Checking => None,
        }
    }

    pub fn is_downloading(&self) -> bool {
        matches!(self.state, UpdateState::Downloading { .. })
    }
}

/// 添付ファイル名を安全なファイル名にする（パス区切り等を除去）。
#[cfg_attr(not(windows), allow(dead_code))]
fn sanitize_asset_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "SagamiCode-update".to_string()
    } else {
        cleaned
    }
}

/// 同梱 CHANGELOG.md の場所（exe と同じフォルダ。MSI / zip とも同梱）。
fn bundled_changelog_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let path = exe.parent()?.join("CHANGELOG.md");
    path.is_file().then_some(path)
}

#[cfg(windows)]
fn launch_installer(path: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // アプリ終了後にインストーラーを起動する（実行中 exe の
    // ファイルロックで置き換えに失敗しないよう少し待つ）。
    // パスは環境変数経由で渡し、引用符まわりの問題を避ける。
    std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-WindowStyle",
            "Hidden",
            "-Command",
            "Start-Sleep -Seconds 2; & msiexec.exe /i $env:SAGAMICODE_UPDATE_MSI",
        ])
        .env("SAGAMICODE_UPDATE_MSI", path)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

impl NoteApp {
    /// アップデートを確認する。`manual` は設定／コマンドパレットからの
    /// 手動確認で、結果（最新・失敗）も表示し、更新があれば
    /// ダイアログを開く。自動確認は更新があるときだけボタン表示。
    pub fn update_check(&mut self, manual: bool, cx: &mut Context<Self>) {
        if self.update.is_downloading() {
            if manual {
                self.update.dialog_open = true;
            }
            return;
        }
        if matches!(self.update.state, UpdateState::Checking) {
            return;
        }
        if manual && matches!(self.update.state, UpdateState::Available(_)) {
            self.update.dialog_open = true;
            return;
        }
        // 確認に失敗しても既知の更新は失わない
        let previous = self.update.release().cloned();
        self.update.generation += 1;
        let generation = self.update.generation;
        self.update.last_check = Some(Instant::now());
        self.update.state = UpdateState::Checking;
        if manual {
            self.update.message = Some(t("update.checking").to_string());
        }
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    github::fetch_latest_release(github::UPDATE_OWNER, github::UPDATE_REPO)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.update.generation != generation {
                    return;
                }
                match result {
                    Ok(release)
                        if !release.draft
                            && github::is_newer_version(CURRENT_VERSION, &release.tag_name) =>
                    {
                        this.update.message = Some(tf(
                            "update.available_tip",
                            &[("version", release.version())],
                        ));
                        this.update.state = UpdateState::Available(release);
                        if manual {
                            this.update.dialog_open = true;
                        }
                    }
                    Ok(_) => {
                        this.update.state = UpdateState::Idle;
                        this.update.message =
                            Some(tf("update.up_to_date", &[("version", CURRENT_VERSION)]));
                        if manual {
                            this.status = tf("update.up_to_date", &[("version", CURRENT_VERSION)]);
                        }
                    }
                    Err(error) => {
                        let message = tf("update.check_failed", &[("error", &error)]);
                        this.update.message = Some(message.clone());
                        this.update.state = match previous {
                            Some(release) => UpdateState::Available(release),
                            None => UpdateState::Idle,
                        };
                        if manual {
                            this.status = message;
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 定期確認（periodic から呼ぶ）。設定 OFF のときは何もしない。
    pub fn update_periodic(&mut self, cx: &mut Context<Self>) {
        if !self.config.check_updates || self.update.is_downloading() {
            return;
        }
        let due = self
            .update
            .last_check
            .is_none_or(|last| last.elapsed() >= CHECK_INTERVAL);
        if due {
            self.update_check(false, cx);
        }
    }

    pub fn open_update_dialog(&mut self) {
        if self.update.release().is_some() {
            self.update.dialog_open = true;
        }
    }

    pub fn close_update_dialog(&mut self) {
        // ダウンロード中でも閉じてよい（上部バーのボタンで再表示できる）
        self.update.dialog_open = false;
    }

    pub fn update_open_release_page(&mut self, cx: &mut Context<Self>) {
        let url = self
            .update
            .release()
            .map(|release| release.html_url.clone())
            .unwrap_or_else(|| {
                format!(
                    "https://github.com/{}/{}/releases/latest",
                    github::UPDATE_OWNER,
                    github::UPDATE_REPO
                )
            });
        cx.open_url(&url);
    }

    pub fn update_cancel_download(&mut self) {
        self.update.cancel.store(true, Ordering::Relaxed);
    }

    /// 「今すぐ更新」: Windows はダウンロード→インストーラー起動。
    /// 非 Windows は Release ページを開く案内のみ。
    pub fn update_start(&mut self, cx: &mut Context<Self>) {
        #[cfg(not(windows))]
        {
            self.update_open_release_page(cx);
        }
        #[cfg(windows)]
        {
            let Some(release) = self.update.release().cloned() else {
                return;
            };
            if self.update.is_downloading() {
                return;
            }
            // 未保存タブ・実行中ターミナルがあるまま終了しない
            if self.tabs.iter().any(|tab| tab.dirty) || self.any_terminal_unfinished() {
                self.update.state = UpdateState::Failed {
                    release: Some(release),
                    error: t("update.save_first").to_string(),
                };
                return;
            }
            let Some(asset) = release.windows_asset().cloned() else {
                self.update.state = UpdateState::Failed {
                    release: Some(release),
                    error: t("update.no_asset").to_string(),
                };
                return;
            };
            let dest = std::env::temp_dir()
                .join("SagamiCode-update")
                .join(sanitize_asset_name(&asset.name));
            self.update.generation += 1;
            let generation = self.update.generation;
            self.update.cancel.store(false, Ordering::Relaxed);
            let cancel = self.update.cancel.clone();
            self.update.dialog_open = true;
            self.update.state = UpdateState::Downloading {
                release: release.clone(),
                downloaded: 0,
                total: asset.size,
            };
            // 進捗はチャネル経由でポーリングして表示する
            let (sender, receiver) = std::sync::mpsc::channel::<(u64, u64)>();
            let url = asset.browser_download_url.clone();
            let expected_size = asset.size;
            let download_dest = dest.clone();
            cx.spawn(async move |this, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        let mut last_sent = 0u64;
                        let mut progress = |downloaded: u64, total: u64| {
                            // 256KB ごと（または完了時）だけ通知する
                            if downloaded >= last_sent + 256 * 1024
                                || (total > 0 && downloaded >= total)
                            {
                                last_sent = downloaded;
                                let _ = sender.send((downloaded, total));
                            }
                        };
                        let downloaded =
                            github::download_file(&url, &download_dest, &cancel, &mut progress)?;
                        if expected_size > 0 && downloaded != expected_size {
                            return Err(format!("size mismatch: {downloaded} != {expected_size}"));
                        }
                        Ok::<PathBuf, String>(download_dest)
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.update.generation != generation {
                        return;
                    }
                    match result {
                        Ok(path) => this.update_download_finished(release, path, cx),
                        Err(error) if error == github::DOWNLOAD_CANCELLED => {
                            // キャンセルは失敗扱いにせず更新あり表示に戻す
                            this.update.state = UpdateState::Available(release);
                        }
                        Err(error) => {
                            this.update.state = UpdateState::Failed {
                                release: Some(release),
                                error: tf("update.download_failed", &[("error", &error)]),
                            };
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
            // 進捗ポーリング（ダウンロード終了で止まる）
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                    let mut latest = None;
                    while let Ok(progress) = receiver.try_recv() {
                        latest = Some(progress);
                    }
                    let alive = this.update(cx, |this, cx| {
                        if this.update.generation != generation || !this.update.is_downloading() {
                            return false;
                        }
                        if let Some((downloaded, total)) = latest
                            && let UpdateState::Downloading {
                                downloaded: shown_downloaded,
                                total: shown_total,
                                ..
                            } = &mut this.update.state
                        {
                            *shown_downloaded = downloaded;
                            if total > 0 {
                                *shown_total = total;
                            }
                            cx.notify();
                        }
                        true
                    });
                    if !matches!(alive, Ok(true)) {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    /// ダウンロード完了後（Windows）: Changelog 表示フラグを保存し、
    /// MSI ならインストーラーを起動して終了、zip なら表示して案内する。
    #[cfg(windows)]
    fn update_download_finished(
        &mut self,
        release: github::Release,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let is_msi = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("msi"));
        // 次回起動時に Changelog を表示する（インストーラーを
        // キャンセルした場合も一度だけ表示される）
        self.config.pending_changelog_version = release.version().to_string();
        self.config.pending_changelog_notes = release.body.clone().unwrap_or_default();
        self.save_config();
        if is_msi {
            match launch_installer(&path) {
                Ok(()) => {
                    self.status = t("update.installer_starting").to_string();
                    self.update.dialog_open = false;
                    // セッション書き出し・ターミナル終了をしてから閉じる
                    self.finish_quit(false);
                    cx.quit();
                }
                Err(error) => {
                    self.update.state = UpdateState::Failed {
                        release: Some(release),
                        error: tf("update.download_failed", &[("error", &error)]),
                    };
                }
            }
        } else {
            crate::explorer::reveal_in_file_manager(&path);
            self.status = tf(
                "update.zip_downloaded",
                &[("path", &path.display().to_string())],
            );
            self.update.dialog_open = false;
            self.update.state = UpdateState::Available(release);
        }
    }

    /// 起動時: アップデート後の再起動なら Changelog をタブで表示する。
    /// 同梱 CHANGELOG.md を優先し、無ければ保存したリリースノートを
    /// 無題タブで表示する。フラグは表示前に消して保存する。
    pub fn show_pending_changelog(&mut self, cx: &mut Context<Self>) {
        if self.config.pending_changelog_version.is_empty() {
            return;
        }
        let version = std::mem::take(&mut self.config.pending_changelog_version);
        let notes = std::mem::take(&mut self.config.pending_changelog_notes);
        self.save_config();
        if let Some(path) = bundled_changelog_path() {
            self.open_path(path.clone(), cx);
            // Markdown プレビューで表示する
            if let Some(tab) = self
                .tabs
                .iter_mut()
                .find(|tab| tab.path.as_deref() == Some(path.as_path()))
            {
                tab.md_mode = MdMode::Preview;
            }
            return;
        }
        if notes.trim().is_empty() {
            return;
        }
        let tab = Tab {
            id: next_tab_id(),
            born: Instant::now(),
            buffer: Buffer::from_text(&notes),
            path: None,
            title: tf("update.changelog_tab", &[("version", &version)]),
            untitled_number: None,
            encoding: Encoding::Utf8,
            newline: Newline::Lf,
            dirty: false,
            scroll_line: 0,
            scroll_col: 0,
            scroll_sub: 0,
            git: None,
            diff: std::collections::HashMap::new(),
            loading: false,
            git_seq: 0,
            md_mode: MdMode::Edit,
            disk_stamp: None,
            external_ack_stamp: None,
            deleted_notified: false,
            reload_seq: 0,
            reloading: false,
            has_bom: false,
            disk_hash: None,
            diff_tab: None,
            image_tab: None,
            pane: self.focused_pane,
            sync_id: 0,
            synced_buffer_id: 0,
            synced_version: 0,
        };
        // 空の無題タブ1枚だけなら置き換える
        if self.tabs.len() == 1
            && self.tabs[0].path.is_none()
            && !self.tabs[0].dirty
            && !self.tabs[0].is_readonly()
            && self.tabs[0].buffer.byte_count() == 0
        {
            self.tabs[0] = tab;
            self.active = 0;
        } else {
            self.tabs.push(tab);
            self.active = self.tabs.len() - 1;
        }
        self.pane_active[self.focused_pane] = Some(self.tabs[self.active].id);
        self.scm_stale = true;
    }
}

#[cfg(test)]
mod tests {
    use super::sanitize_asset_name;

    #[test]
    fn sanitize_names() {
        assert_eq!(
            sanitize_asset_name("SagamiCode-0.2.0-Windows-Setup.msi"),
            "SagamiCode-0.2.0-Windows-Setup.msi"
        );
        assert_eq!(sanitize_asset_name("../../evil.exe"), "evil.exe");
        assert_eq!(sanitize_asset_name("a/b\\c d.zip"), "c_d.zip");
        assert_eq!(sanitize_asset_name(""), "SagamiCode-update");
        assert_eq!(sanitize_asset_name(".."), "SagamiCode-update");
    }
}
