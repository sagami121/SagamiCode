//! ブランチ切替・作成ダイアログの状態と処理。
//!
//! 一覧取得・切替・作成は `sagamicode-git` のAPIをバックグラウンドで
//! 実行する。未保存タブがリポジトリ内にある場合は、切替でファイルが
//! 書き換わって未保存内容と競合しないよう、先に保存を求めて止める。
//! 作業ツリーの変更との競合は git 自体が拒否するので、その理由を
//! ダイアログ内に表示する（変更は失われない）。

use crate::{FocusTarget, NoteApp, git, t, tf};
use gpui::Context;

/// ブランチダイアログの状態。
pub struct BranchDialog {
    /// None=取得中、Some(Err)=失敗、Some(Ok)=一覧
    pub list: Option<Result<git::BranchList, String>>,
    /// 新規ブランチ名の入力（IME対象）
    pub new_name: String,
    /// ダイアログ内に表示するエラー
    pub error: Option<String>,
    /// 切替・作成を実行中か
    pub busy: bool,
}

impl NoteApp {
    /// ブランチダイアログを開いて一覧を取得する。
    pub fn open_branch_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.active_repo_path() else {
            self.status = t("msg.open_file_first").to_string();
            return;
        };
        if git::repo_root_for(&path).is_none() {
            self.status = t("branch.not_a_repo").to_string();
            return;
        }
        self.branch_dialog = Some(BranchDialog {
            list: None,
            new_name: String::new(),
            error: None,
            busy: false,
        });
        self.focus_field_end(FocusTarget::BranchName);
        self.marked_utf16 = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { git::list_branches(&path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(dialog) = &mut this.branch_dialog {
                    dialog.list = Some(result);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn close_branch_dialog(&mut self) {
        self.branch_dialog = None;
        self.marked_utf16 = None;
        if self.target == FocusTarget::BranchName {
            self.target = FocusTarget::Editor;
        }
    }

    /// リポジトリ内に未保存タブがあるか（スタッシュ操作でも使う）。
    pub(crate) fn has_dirty_tab_in_repo(&self) -> bool {
        let Some(path) = self.active_repo_path() else {
            return false;
        };
        let Some(root) = git::repo_root_for(&path) else {
            return false;
        };
        self.tabs.iter().any(|tab| {
            tab.dirty
                && tab
                    .path
                    .as_ref()
                    .is_some_and(|tab_path| tab_path.starts_with(&root))
        })
    }

    /// ブランチへ切り替える（リモートは追跡ブランチを作成）。
    pub fn checkout_branch(&mut self, name: String, remote: bool, cx: &mut Context<Self>) {
        self.run_branch_op(cx, move |path| git::checkout_branch(path, &name, remote));
    }

    /// 入力中の名前で新規ブランチを作成して切り替える。
    pub fn create_branch(&mut self, cx: &mut Context<Self>) {
        let name = self
            .branch_dialog
            .as_ref()
            .map(|dialog| dialog.new_name.trim().to_string())
            .unwrap_or_default();
        if name.is_empty() {
            if let Some(dialog) = &mut self.branch_dialog {
                dialog.error = Some(t("branch.name_required").to_string());
            }
            return;
        }
        self.run_branch_op(cx, move |path| git::create_branch(path, &name));
    }

    fn run_branch_op(
        &mut self,
        cx: &mut Context<Self>,
        op: impl FnOnce(&std::path::Path) -> Result<String, String> + Send + 'static,
    ) {
        if self.git_busy.is_some() {
            if let Some(dialog) = &mut self.branch_dialog {
                dialog.error = Some(tf("msg.running", &[("label", self.git_busy.unwrap_or(""))]));
            }
            return;
        }
        if self.has_dirty_tab_in_repo() {
            if let Some(dialog) = &mut self.branch_dialog {
                dialog.error = Some(t("branch.save_first").to_string());
            }
            return;
        }
        let Some(path) = self.active_repo_path() else {
            self.close_branch_dialog();
            self.status = t("msg.open_file_first").to_string();
            return;
        };
        if let Some(dialog) = &mut self.branch_dialog {
            dialog.busy = true;
            dialog.error = None;
        }
        self.git_busy = Some(t("branch.switch"));
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { op(&path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.git_busy = None;
                match result {
                    Ok(message) => {
                        this.close_branch_dialog();
                        this.status = crate::translations::localize_git_message(
                            message.lines().next().unwrap_or(""),
                        );
                        // 切替でファイル内容が変わっている可能性がある
                        this.reload_active(cx);
                    }
                    Err(error) => {
                        // ダイアログを開いたまま理由を表示する
                        if let Some(dialog) = &mut this.branch_dialog {
                            dialog.busy = false;
                            dialog.error = Some(crate::translations::localize_git_message(&error));
                        } else {
                            this.show_error(
                                tf("error.failed", &[("label", t("branch.switch"))]),
                                crate::translations::localize_git_message(&error),
                            );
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
