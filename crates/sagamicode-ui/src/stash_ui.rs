//! ソース管理パネルのスタッシュセクションの状態と処理。
//!
//! 一覧は `refresh_scm` が `ScmState` に載せて取得し、作成・適用・
//! 削除は `sagamicode-git` のAPIをバックグラウンドで実行する。
//! 未保存タブがリポジトリ内にある場合は、退避・適用でディスク上の
//! ファイルが書き換わって未保存内容と競合しないよう、先に保存を
//! 求めて止める（自動保存はしない）。競合等の失敗はパネル内の
//! セクションに理由をそのまま表示し、スタッシュと変更は失われない。

use crate::{FocusTarget, NoteApp, git, t, tf};
use gpui::Context;

/// スタッシュ操作の種別（完了後の後始末と未保存ガードの判定用）。
#[derive(Clone, Copy, PartialEq, Eq)]
enum StashOp {
    Create,
    Apply,
    Drop,
}

impl NoteApp {
    /// 退避フォームを開いてメッセージ欄にフォーカスする。
    /// コマンドパレットから呼ばれた場合はソース管理パネルも開く。
    pub fn open_stash_form(&mut self, cx: &mut Context<Self>) {
        // リポジトリ外ではフォームを出さない（パネルにもセクションが無い）
        let Some(path) = self.active_repo_path() else {
            self.status = t("msg.open_file_first").to_string();
            return;
        };
        if git::repo_root_for(&path).is_none() {
            self.status = t("branch.not_a_repo").to_string();
            return;
        }
        if !self.show_scm || self.left_panel_closing {
            self.toggle_scm(cx);
        }
        self.stash_form_open = true;
        self.stash_error = None;
        self.focus_field_end(FocusTarget::StashMessage);
        self.marked_utf16 = None;
        cx.notify();
    }

    /// 退避フォームを閉じる（入力中のメッセージは保持する）。
    pub fn close_stash_form(&mut self) {
        self.stash_form_open = false;
        self.marked_utf16 = None;
        if self.target == FocusTarget::StashMessage {
            self.target = FocusTarget::Editor;
        }
    }

    /// 入力中のメッセージ・未追跡指定でスタッシュを作成する。
    pub fn create_stash(&mut self, cx: &mut Context<Self>) {
        let message = self.stash_message.trim().to_string();
        let include_untracked = self.stash_include_untracked;
        self.run_stash_op(StashOp::Create, t("stash.op_create"), cx, move |path| {
            git::create_stash(
                path,
                if message.is_empty() {
                    None
                } else {
                    Some(message.as_str())
                },
                include_untracked,
            )
        });
    }

    /// スタッシュを適用する（`pop=true` は成功時に削除もする）。
    pub fn apply_stash(
        &mut self,
        reference: String,
        hash: String,
        pop: bool,
        cx: &mut Context<Self>,
    ) {
        self.run_stash_op(StashOp::Apply, t("stash.op_apply"), cx, move |path| {
            git::apply_stash(path, &reference, Some(&hash), pop)
        });
    }

    /// 確認済みスタッシュを削除する。
    pub fn drop_stash(&mut self, reference: String, hash: String, cx: &mut Context<Self>) {
        self.stash_drop_confirm = None;
        self.run_stash_op(StashOp::Drop, t("stash.op_drop"), cx, move |path| {
            git::drop_stash(path, &reference, Some(&hash))
        });
    }

    fn run_stash_op(
        &mut self,
        kind: StashOp,
        label: &'static str,
        cx: &mut Context<Self>,
        op: impl FnOnce(&std::path::Path) -> Result<String, String> + Send + 'static,
    ) {
        if self.git_busy.is_some() {
            self.stash_error = Some(tf("msg.running", &[("label", self.git_busy.unwrap_or(""))]));
            return;
        }
        // 退避・適用はディスク上のファイルを書き換える。未保存タブが
        // リポジトリ内にあると未保存内容と競合するため、先に保存を求める。
        // 削除はファイルに触れないので対象外。
        if kind != StashOp::Drop && self.has_dirty_tab_in_repo() {
            self.stash_error = Some(
                t(if kind == StashOp::Create {
                    "stash.save_first_create"
                } else {
                    "stash.save_first_apply"
                })
                .to_string(),
            );
            if kind == StashOp::Create {
                self.stash_form_open = true;
            }
            return;
        }
        let Some(path) = self.active_repo_path() else {
            self.stash_error = Some(t("msg.open_file_first").to_string());
            return;
        };
        self.stash_error = None;
        self.git_busy = Some(label);
        self.status = tf("msg.running", &[("label", label)]);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { op(&path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.git_busy = None;
                match result {
                    Ok(message) => {
                        this.status = crate::translations::localize_git_message(
                            message.lines().next().unwrap_or(""),
                        );
                        match kind {
                            StashOp::Create => {
                                this.stash_message.clear();
                                this.close_stash_form();
                                // 退避でファイル内容が HEAD に戻っている
                                this.reload_active(cx);
                            }
                            StashOp::Apply => {
                                // 適用でファイル内容が変わっている
                                this.reload_active(cx);
                            }
                            StashOp::Drop => {}
                        }
                    }
                    Err(error) => {
                        // 理由（競合ファイル等の詳細含む）をセクション内に
                        // 表示し、ステータスには1行目だけ出す
                        let localized = crate::translations::localize_git_message(&error);
                        this.status = localized.lines().next().unwrap_or("").to_string();
                        this.stash_error = Some(localized);
                        if kind == StashOp::Create {
                            // 入力を残したまま直せるようフォームを開いておく
                            this.stash_form_open = true;
                        }
                    }
                }
                let index = this.active;
                this.refresh_tab_git(index, cx);
                this.check_external_changes(cx);
                this.drain_pending_auto_commits(cx);
                this.diff_refresh_pending = true;
                this.explorer.ignore_dirty = true;
                if this.show_scm || this.tabs.iter().any(|tab| tab.is_diff()) {
                    this.refresh_scm(cx);
                } else {
                    this.scm_stale = true;
                    this.diff_refresh_pending = false;
                }
                cx.notify();
            });
        })
        .detach();
    }
}
