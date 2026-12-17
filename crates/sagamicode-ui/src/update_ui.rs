//! ソフトのアップデート（GitHub Releases の確認・ダウンロード・
//! インストーラー起動・更新後 Changelog 表示）。
//!
//! 確認は起動時と定期（6時間おき）。公開リポジトリの API を
//! トークンなしで叩くため、頻度は控えめにする。更新があると
//! 上部バー（GitHubアカウント表示の左）に更新ボタンを出す。
//! 自動更新がON（既定）の Windows では、更新が見つかったら
//! 自動で MSI をダウンロードし、インストーラーを自動実行して
//! 更新する。未保存タブ・実行中ターミナルがある間は終了せず、
//! 安全になってから実行する。手動ボタンも残す（zip しか無い
//! 場合はダウンロードしてエクスプローラーで表示し、手動展開を
//! 案内する）。非 Windows では Release ページを開く案内のみ。
//!
//! 更新開始前に「次回起動時に Changelog 表示」フラグと対象
//! バージョン・リリースノートを config に保存し、次回起動時に
//! 同梱の CHANGELOG.md（無ければ保存したノート）から該当
//! バージョンのセクションだけを Changelog 専用タブで表示して
//! フラグを消す。

use crate::{
    Buffer, ChangelogTabState, Encoding, MdMode, Newline, NoteApp, Palette, Tab, icon_colored,
    next_tab_id, t, tf,
};
use gpui::Context;
use gpui::{FontWeight, IntoElement, ParentElement, Styled, div, px, rgb};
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
        /// 自動更新によるダウンロードか（完了後に自動実行する）
        auto: bool,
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
    /// 自動更新でダウンロード済みだが、未保存タブ・実行中
    /// ターミナルのため実行を保留している MSI（Windowsのみ使用）。
    #[cfg_attr(not(windows), allow(dead_code))]
    pending_install: Option<(github::Release, PathBuf)>,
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
            pending_install: None,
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

/// Changelog／リリースノートから該当バージョンのセクションだけを抜き出す。
///
/// `## v0.1.1` のような見出し（`v` の有無・末尾の空白や日付は許容）から
/// 次の同レベル以上の見出しの直前まで。該当見出しが無ければ、最初の
/// `## ` セクション（最新版が先頭にある形式）を使う。それも無ければ
/// 全文をそのまま返す（GitHubのリリースノート単体など）。
pub fn latest_changelog_section(text: &str, version: &str) -> String {
    let version = version.trim().trim_start_matches('v');
    let lines: Vec<&str> = text.lines().collect();
    let heading_level = |line: &str| -> Option<usize> {
        let hashes = line.chars().take_while(|c| *c == '#').count();
        if hashes > 0 && line[hashes..].starts_with(' ') {
            Some(hashes)
        } else {
            None
        }
    };
    let is_version_heading = |line: &str| -> bool {
        let Some(level) = heading_level(line) else {
            return false;
        };
        if level > 3 {
            return false;
        }
        let rest = line[level..].trim().trim_start_matches('v');
        // "0.1.1" / "0.1.1 - 2026-12-17" / "[0.1.1]" 等を許容し、
        // "0.1.10" のような別バージョンへの前方一致は弾く
        let rest = rest.trim_start_matches('[');
        rest == version
            || rest
                .strip_prefix(version)
                .is_some_and(|tail| !tail.starts_with(|c: char| c.is_ascii_digit() || c == '.'))
    };
    let start = lines
        .iter()
        .position(|line| is_version_heading(line))
        .or_else(|| lines.iter().position(|line| heading_level(line) == Some(2)));
    let Some(start) = start else {
        return text.trim().to_string();
    };
    let level = heading_level(lines[start]).unwrap_or(2);
    let end = lines[start + 1..]
        .iter()
        .position(|line| heading_level(line).is_some_and(|l| l <= level))
        .map(|offset| start + 1 + offset)
        .unwrap_or(lines.len());
    lines[start..end].join("\n").trim().to_string()
}

/// 同梱 CHANGELOG.md の場所（exe と同じフォルダ。MSI / zip とも同梱）。
fn bundled_changelog_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let path = exe.parent()?.join("CHANGELOG.md");
    path.is_file().then_some(path)
}

#[cfg(windows)]
fn launch_installer(path: &Path, silent: bool) -> Result<(), String> {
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
            if silent {
                // 自動更新: 進捗だけ表示して操作なしで完了させる
                // （UACの確認だけはWindows側で出る）
                "Start-Sleep -Seconds 2; & msiexec.exe /i $env:SAGAMICODE_UPDATE_MSI /passive /norestart"
            } else {
                "Start-Sleep -Seconds 2; & msiexec.exe /i $env:SAGAMICODE_UPDATE_MSI"
            },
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
                        } else if this.config.auto_update {
                            // 自動更新: ダイアログを出さずにダウンロード開始
                            // （MSIが無い／非Windowsでは何もしない）
                            this.update_start_inner(true, cx);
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
        // 保留中の自動更新は、安全になったらすぐ実行する
        // （定期確認の設定とは独立に、2秒ごとのperiodicで見る）
        self.try_pending_install(cx);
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

    /// 未保存タブ・実行中ターミナルが無く、更新のために
    /// 終了しても安全か。
    #[cfg_attr(not(windows), allow(dead_code))]
    fn can_quit_for_update(&self) -> bool {
        !self.tabs.iter().any(|tab| tab.dirty) && !self.any_terminal_unfinished()
    }

    /// 保留中の自動更新MSIを、安全なら自動実行する。
    fn try_pending_install(&mut self, cx: &mut Context<Self>) {
        #[cfg(windows)]
        {
            if !self.config.auto_update || self.update.is_downloading() {
                return;
            }
            if self.update.pending_install.is_none() || !self.can_quit_for_update() {
                return;
            }
            let (release, path) = self.update.pending_install.take().unwrap();
            self.install_msi(release, path, true, cx);
        }
        #[cfg(not(windows))]
        {
            let _ = cx;
        }
    }

    /// 「今すぐ更新」（手動）: Windows はダウンロード→インストーラー起動。
    /// 非 Windows は Release ページを開く案内のみ。
    pub fn update_start(&mut self, cx: &mut Context<Self>) {
        self.update_start_inner(false, cx);
    }

    fn update_start_inner(&mut self, auto: bool, cx: &mut Context<Self>) {
        #[cfg(not(windows))]
        {
            if !auto {
                self.update_open_release_page(cx);
            }
        }
        #[cfg(windows)]
        {
            let Some(release) = self.update.release().cloned() else {
                return;
            };
            if self.update.is_downloading() {
                return;
            }
            // ダウンロード済みの保留MSIがあれば再ダウンロードしない
            if let Some((pending_release, path)) = self.update.pending_install.take() {
                if pending_release.tag_name == release.tag_name && path.is_file() {
                    if self.can_quit_for_update() {
                        self.install_msi(pending_release, path, auto, cx);
                    } else {
                        self.update.pending_install = Some((pending_release, path));
                        if auto {
                            self.status = t("update.auto_deferred").to_string();
                        } else {
                            self.update.state = UpdateState::Failed {
                                release: Some(release),
                                error: t("update.save_first").to_string(),
                            };
                        }
                    }
                    return;
                }
            }
            // 手動更新は未保存タブ・実行中ターミナルがあるまま終了しない。
            // 自動更新はダウンロードだけ先に済ませ、実行は保留する。
            if !auto && !self.can_quit_for_update() {
                self.update.state = UpdateState::Failed {
                    release: Some(release),
                    error: t("update.save_first").to_string(),
                };
                return;
            }
            let Some(asset) = release.windows_asset().cloned() else {
                if !auto {
                    self.update.state = UpdateState::Failed {
                        release: Some(release),
                        error: t("update.no_asset").to_string(),
                    };
                }
                return;
            };
            // 自動更新はMSIのときだけ（zipは手動展開が必要）
            if auto && !asset.name.to_ascii_lowercase().ends_with(".msi") {
                return;
            }
            let dest = std::env::temp_dir()
                .join("SagamiCode-update")
                .join(sanitize_asset_name(&asset.name));
            self.update.generation += 1;
            let generation = self.update.generation;
            self.update.cancel.store(false, Ordering::Relaxed);
            let cancel = self.update.cancel.clone();
            // 自動更新ではダイアログを出さない（進捗は上部ボタン%表示）
            self.update.dialog_open = !auto;
            self.update.state = UpdateState::Downloading {
                release: release.clone(),
                downloaded: 0,
                total: asset.size,
                auto,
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
                        Ok(path) => this.update_download_finished(release, path, auto, cx),
                        Err(error) if error == github::DOWNLOAD_CANCELLED => {
                            // キャンセルは失敗扱いにせず更新あり表示に戻す
                            this.update.state = UpdateState::Available(release);
                        }
                        Err(error) => {
                            let message = tf("update.download_failed", &[("error", &error)]);
                            if auto {
                                // 自動更新の失敗はダイアログを出さず、
                                // ステータスと更新ボタン（再試行）で知らせる
                                this.status = message.clone();
                                this.update.message = Some(message.clone());
                            }
                            this.update.state = UpdateState::Failed {
                                release: Some(release),
                                error: message,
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

    /// ダウンロード完了後（Windows）: MSI ならインストーラーを起動して
    /// 終了（自動更新で未保存等がある場合は保留）、zip なら表示して案内する。
    #[cfg(windows)]
    fn update_download_finished(
        &mut self,
        release: github::Release,
        path: PathBuf,
        auto: bool,
        cx: &mut Context<Self>,
    ) {
        let is_msi = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("msi"));
        if is_msi {
            if auto && !self.can_quit_for_update() {
                // 勝手に終了しない。安全になったら periodic で実行する
                self.update.pending_install = Some((release.clone(), path));
                self.update.state = UpdateState::Available(release);
                self.update.dialog_open = false;
                self.status = t("update.auto_deferred").to_string();
                self.update.message = Some(t("update.auto_deferred").to_string());
                return;
            }
            self.install_msi(release, path, auto, cx);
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

    /// MSIインストーラーを起動してアプリを終了する。
    /// `silent` は自動更新用（/passive）。Changelog表示フラグは
    /// 起動直前に保存する（保留中は保存しない）。
    #[cfg(windows)]
    fn install_msi(
        &mut self,
        release: github::Release,
        path: PathBuf,
        silent: bool,
        cx: &mut Context<Self>,
    ) {
        // 次回起動時に Changelog を表示する（インストーラーを
        // キャンセルした場合も一度だけ表示される）
        self.config.pending_changelog_version = release.version().to_string();
        self.config.pending_changelog_notes = release.body.clone().unwrap_or_default();
        self.save_config();
        match launch_installer(&path, silent) {
            Ok(()) => {
                self.status = t("update.installer_starting").to_string();
                self.update.dialog_open = false;
                // セッション書き出し・ターミナル終了をしてから閉じる
                self.finish_quit(false);
                cx.quit();
            }
            Err(error) => {
                let message = tf("update.download_failed", &[("error", &error)]);
                if silent {
                    self.status = message.clone();
                    self.update.message = Some(message.clone());
                } else {
                    self.update.dialog_open = true;
                }
                self.update.state = UpdateState::Failed {
                    release: Some(release),
                    error: message,
                };
            }
        }
    }

    /// 起動時: アップデート後の再起動なら Changelog 専用タブで表示する。
    /// 同梱 CHANGELOG.md（無ければ保存したリリースノート）から
    /// 該当バージョンのセクションだけを抜き出して表示する。
    /// フラグは表示前に消して保存する。
    pub fn show_pending_changelog(&mut self, _cx: &mut Context<Self>) {
        if self.config.pending_changelog_version.is_empty() {
            return;
        }
        let version = std::mem::take(&mut self.config.pending_changelog_version);
        let notes = std::mem::take(&mut self.config.pending_changelog_notes);
        self.save_config();
        // 既に同じバージョンのChangelogタブがあればそれを開く
        if let Some(index) = self.tabs.iter().position(|tab| {
            tab.changelog_tab
                .as_ref()
                .is_some_and(|changelog| changelog.version == version)
        }) {
            self.active = index;
            self.focused_pane = self.tabs[index].pane;
            self.pane_active[self.focused_pane] = Some(self.tabs[index].id);
            return;
        }
        let bundled = bundled_changelog_path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .unwrap_or_default();
        let section = if bundled.trim().is_empty() {
            latest_changelog_section(&notes, &version)
        } else {
            latest_changelog_section(&bundled, &version)
        };
        if section.trim().is_empty() {
            return;
        }
        let tab = Tab {
            id: next_tab_id(),
            born: Instant::now(),
            buffer: Buffer::from_text(&section),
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
            md_mode: MdMode::Preview,
            disk_stamp: None,
            external_ack_stamp: None,
            deleted_notified: false,
            reload_seq: 0,
            reloading: false,
            has_bom: false,
            disk_hash: None,
            diff_tab: None,
            image_tab: None,
            changelog_tab: Some(ChangelogTabState { version }),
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

/// Changelog専用タブの描画（見出しヘッダー＋最新版セクションの
/// Markdownプレビュー。通常のファイルタブとは別の見た目）。
pub fn render_changelog_tab(
    app: &NoteApp,
    palette: Palette,
    light: bool,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let version = app
        .tab()
        .changelog_tab
        .as_ref()
        .map(|changelog| changelog.version.clone())
        .unwrap_or_default();
    div()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .bg(rgb(palette.editor))
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .px_8()
                .py_4()
                .border_b_1()
                .border_color(rgb(palette.border))
                .child(
                    div()
                        .w(px(40.0))
                        .h(px(40.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(rgb(palette.button))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon_colored("history", 0xffffff, 20.0)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_lg()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(palette.text))
                                .child(t("update.changelog_heading")),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(rgb(palette.muted))
                                .child(tf("update.changelog_subtitle", &[("version", &version)])),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .px_2()
                        .py_1()
                        .rounded_full()
                        .bg(rgb(palette.hover))
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.accent))
                        .child(format!("v{version}")),
                ),
        )
        .child(crate::preview::render_preview(app, palette, light, cx))
}

#[cfg(test)]
mod tests {
    use super::{latest_changelog_section, sanitize_asset_name};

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

    #[test]
    fn changelog_section_latest_only() {
        let text = "# Changelog\n\n## v0.1.1\n- MacOS, Linux対応\n\n## v0.1.0\n\n初回リリース。\n- 機能A\n";
        assert_eq!(
            latest_changelog_section(text, "0.1.1"),
            "## v0.1.1\n- MacOS, Linux対応"
        );
        assert_eq!(
            latest_changelog_section(text, "v0.1.0"),
            "## v0.1.0\n\n初回リリース。\n- 機能A"
        );
        // 該当が無ければ先頭セクション（最新版）
        assert_eq!(
            latest_changelog_section(text, "9.9.9"),
            "## v0.1.1\n- MacOS, Linux対応"
        );
        // 前方一致の別バージョンは拾わない
        let text2 = "## v0.1.10\n- x\n\n## v0.1.1\n- y\n";
        assert_eq!(latest_changelog_section(text2, "0.1.1"), "## v0.1.1\n- y");
        // 見出しが無ければ全文
        assert_eq!(latest_changelog_section("- 変更点", "0.1.1"), "- 変更点");
    }
}
