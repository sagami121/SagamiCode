//! SagamiCode固有の翻訳テーブルと、現在の言語の保持。
//!
//! 汎用機構（言語検出・テーブル引き・パラメータ埋め込み）は
//! `sagamicode-i18n` クレートにあり、ここにはSagamiCodeの文字列
//! テーブル（日本語／英語／中国語・簡体字／韓国語）と、アプリ全体で
//! 共有する現在の言語だけを置く。UI側は `t("menu.file")` /
//! `tf("msg.opened", &[("path", path)])` で引く。

use sagamicode_i18n::{Language, Table, Translator, detect_system_language};
use std::sync::{OnceLock, RwLock};

const JA: Table = &[
    ("menu.file", "ファイル"),
    ("menu.edit", "編集"),
    ("menu.view", "表示"),
    ("common.new_tab", "新規タブ"),
    ("common.open", "開く"),
    ("common.save", "保存"),
    ("common.save_as", "名前を付けて保存"),
    ("common.recent_files", "最近使ったファイル"),
    ("common.quit", "終了"),
    ("common.undo", "元に戻す"),
    ("common.redo", "やり直し"),
    ("common.cut", "切り取り"),
    ("common.copy", "コピー"),
    ("common.paste", "貼り付け"),
    ("common.delete", "削除"),
    ("common.select_all", "すべて選択"),
    ("common.find", "検索"),
    ("common.replace", "置換"),
    ("common.settings", "設定"),
    ("common.cancel", "キャンセル"),
    ("common.close", "閉じる"),
    ("error.failed", "{label}に失敗しました"),
    ("error.copied", "コピーしました"),
    ("error.more", "他に {count} 件のエラーがあります"),
    ("error.auto_commit_failed", "自動コミットに失敗しました"),
    ("error.history_failed", "履歴を取得できませんでした"),
    ("error.old_version_failed", "過去の版を取得できませんでした"),
    ("error.diff_failed", "差分を取得できませんでした"),
    ("error.gist_failed", "Gistを作成できませんでした"),
    ("error.scm_failed", "gitの状態を取得できませんでした"),
    (
        "error.committed_push_failed",
        "{committed}（pushに失敗しました）",
    ),
    (
        "error.committed_sync_failed",
        "{committed}（同期に失敗しました）",
    ),
    ("common.explorer", "エクスプローラー"),
    ("common.source_control", "ソース管理"),
    ("common.file_history", "ファイル履歴"),
    ("common.command_palette", "コマンドパレット"),
    ("common.file_search", "ファイル検索"),
    ("common.line_numbers", "行番号"),
    ("common.word_wrap", "折り返し"),
    ("common.syntax_highlight", "シンタックスハイライト"),
    ("common.animations", "アニメーション"),
    ("common.minimap", "ミニマップ"),
    ("common.indent_guides", "インデントガイド"),
    ("common.dark_theme", "ダークテーマ"),
    ("common.commit", "コミット"),
    ("common.sync", "同期"),
    ("common.loading", "読み込み中…"),
    ("common.refresh", "最新の状態に更新"),
    ("common.open_file", "ファイルを開く"),
    ("common.open_folder", "フォルダを開く"),
    ("common.untitled", "無題 {number}"),
    ("edit.duplicate_lines", "行を複製"),
    ("edit.move_line_up", "行を上へ移動"),
    ("edit.move_line_down", "行を下へ移動"),
    ("edit.toggle_comment", "コメントの切り替え"),
    ("edit.delete_lines", "行を削除"),
    ("edit.insert_line_below", "下に行を挿入"),
    ("edit.insert_line_above", "上に行を挿入"),
    ("view.zoom_in", "拡大"),
    ("view.zoom_out", "縮小"),
    ("view.zoom_reset_menu", "ズームを既定に戻す"),
    ("view.source_control_panel", "ソース管理パネル"),
    ("view.markdown_edit", "Markdown: 編集"),
    ("view.markdown_preview", "Markdown: プレビュー"),
    ("view.markdown_split", "Markdown: 分割表示"),
    ("cmd.close_tab", "タブを閉じる"),
    ("cmd.next_tab", "次のタブ"),
    ("cmd.reload_file", "ファイルを再読込"),
    ("cmd.toggle_line_numbers", "行番号の表示切り替え"),
    ("cmd.toggle_word_wrap", "折り返しの切り替え"),
    ("cmd.toggle_highlight", "シンタックスハイライトの切り替え"),
    ("cmd.toggle_animations", "アニメーションのオン／オフ"),
    ("cmd.toggle_minimap", "ミニマップの表示切り替え"),
    ("cmd.toggle_indent_guides", "インデントガイドの表示切り替え"),
    ("cmd.zoom_reset", "ズームをリセット"),
    ("cmd.toggle_dark", "ダーク／ライトテーマ切り替え"),
    ("cmd.file_explorer", "ファイルエクスプローラー"),
    ("cmd.git_pull", "Git: プル"),
    ("cmd.branch_switch", "Git: ブランチ切替・作成"),
    ("cmd.git_push", "Git: プッシュ"),
    ("cmd.git_sync", "Git: 同期（プル＋プッシュ）"),
    ("cmd.language_system", "言語: システムに従う"),
    ("cmd.language_ja", "言語: 日本語"),
    ("cmd.language_en", "言語: English"),
    ("cmd.language_zh", "言語: 简体中文"),
    ("cmd.language_ko", "言語: 한국어"),
    ("palette.scanning_files", "ファイルを走査中…"),
    ("palette.no_commands", "一致するコマンドがありません"),
    ("palette.no_files", "一致するファイルがありません"),
    ("palette.type_command", "コマンドを入力"),
    ("palette.type_file_name", "ファイル名を入力"),
    ("titlebar.minimize", "最小化"),
    ("titlebar.restore", "元のサイズに戻す"),
    ("titlebar.maximize", "最大化"),
    ("titlebar.close_tab", "タブを閉じる (Ctrl+W)"),
    ("titlebar.new_tab", "新規タブ (Ctrl+N)"),
    ("md.edit_tip", "編集 (Ctrl+Shift+V で切替)"),
    ("md.split_tip", "分割表示 (Ctrl+Shift+V で切替)"),
    ("md.preview_tip", "プレビュー (Ctrl+Shift+V で切替)"),
    ("panel.folder", "フォルダ"),
    (
        "panel.explorer_tip",
        "ファイルエクスプローラー (Ctrl+Shift+E)",
    ),
    ("panel.source_control_tip", "ソース管理 (Ctrl+Shift+G)"),
    ("panel.history", "履歴"),
    ("panel.history_tip", "現在のファイルのコミット履歴"),
    ("common.terminal", "ターミナル"),
    ("cmd.toggle_terminal", "ターミナルパネルの表示切り替え"),
    ("cmd.new_terminal", "ターミナル: 新しいターミナル"),
    ("terminal.tip", "ターミナル (Ctrl+`)"),
    ("terminal.new_tip", "新しいターミナル"),
    ("terminal.close_tip", "ターミナルパネルを閉じる (Ctrl+`)"),
    ("terminal.close_tab_tip", "このターミナルを閉じる"),
    ("terminal.restart", "再起動"),
    ("terminal.exited", "プロセスが終了しました"),
    (
        "terminal.exited_code",
        "プロセスが終了しました（終了コード {code}）",
    ),
    (
        "terminal.press_enter_restart",
        "Enterキーまたは再起動ボタンで再起動できます",
    ),
    (
        "terminal.spawn_failed",
        "シェルを起動できませんでした: {error}",
    ),
    ("terminal.session_limit", "ターミナルは最大{max}個までです"),
    (
        "terminal.paste_confirm",
        "{lines}行のテキストを貼り付けますか？改行はEnterとして実行されます。",
    ),
    (
        "terminal.paste_too_large",
        "貼り付けが大きすぎます（上限{max_kb}KB）",
    ),
    (
        "terminal.input_queue_full",
        "入力キューがいっぱいのため、一部の入力を送れませんでした",
    ),
    (
        "terminal.output_dropped",
        "出力が多すぎるため、一部を破棄しました",
    ),
    (
        "terminal.close_running_confirm",
        "実行中のターミナルを閉じますか？プロセスも終了します。",
    ),
    (
        "terminal.restart_running_confirm",
        "実行中のターミナルを再起動しますか？プロセスも終了します。",
    ),
    (
        "terminal.clipboard_set",
        "ターミナルがクリップボードを設定しました",
    ),
    ("terminal.copied", "コピーしました"),
    ("settings.terminal_shell", "ターミナルのシェル"),
    (
        "settings.terminal_shell_desc",
        "新しく開くターミナルで使うシェル（Windows: 自動はpwshがあればpwsh、なければWindows PowerShell。Unix: 自動は$SHELL）",
    ),
    ("settings.terminal_shell_auto", "自動"),
    (
        "settings.confirm_quit_terminal",
        "実行中ターミナルの終了確認",
    ),
    (
        "settings.confirm_quit_terminal_desc",
        "実行中ターミナルがある状態でアプリを終了するときに確認する",
    ),
    ("github.title", "GitHub"),
    ("github.desc", "GitHubアカウントと連携します"),
    ("github.login", "GitHubでログイン"),
    ("github.waiting_short", "承認待ち…"),
    ("github.checking", "確認中…"),
    ("github.account_tip", "GitHubアカウント: {login}"),
    ("github.logout", "ログアウト"),
    (
        "github.waiting",
        "ブラウザでコード {code} を入力して承認してください",
    ),
    ("github.open_browser", "ブラウザを開く"),
    ("github.cancel", "キャンセル"),
    (
        "github.login_failed",
        "GitHubログインに失敗しました: {error}",
    ),
    (
        "github.expired",
        "コードの有効期限が切れました。もう一度お試しください",
    ),
    ("github.denied", "GitHubログインがキャンセルされました"),
    ("github.logged_in", "GitHubにログインしました: {login}"),
    ("github.need_login", "先にGitHubにログインしてください"),
    ("github.close", "閉じる"),
    (
        "github.code_desc",
        "ブラウザでこのコードを入力して承認してください",
    ),
    ("github.copied", "コピーしました"),
    ("github.show_code", "コードを表示"),
    ("github.retry", "もう一度試す"),
    ("github.gist_title", "Gistに共有"),
    (
        "github.gist_desc",
        "現在のタブ（選択範囲があれば選択範囲）をGistに作成し、URLをコピーします",
    ),
    ("github.gist_public", "公開Gistを作成"),
    ("github.gist_secret", "非公開Gistを作成"),
    ("github.gist_creating", "Gistを作成中…"),
    (
        "github.gist_created",
        "Gistを作成しURLをコピーしました: {url}",
    ),
    ("github.gist_failed", "Gistを作成できませんでした: {error}"),
    ("github.gist_empty", "共有する内容がありません"),
    ("github.gist_no_tab", "diffタブはGistに共有できません"),
    ("github.issues_title", "Issue / PR"),
    ("github.issues_repo", "Issue / PR — {repo}"),
    ("github.issues_empty", "オープンなIssue / PRはありません"),
    (
        "github.issues_failed",
        "Issue / PRを取得できませんでした: {error}",
    ),
    ("github.no_repo", "リポジトリ内のファイルを開いてください"),
    ("github.issue", "Issue"),
    ("github.pr", "PR"),
    ("github.pr_draft", "PR (Draft)"),
    ("branch.title", "ブランチ切替・作成"),
    ("branch.switch", "ブランチ切替"),
    ("branch.switch_tip", "ブランチを切り替え・作成"),
    ("branch.remote", "リモートブランチ"),
    ("branch.current", "現在"),
    (
        "branch.detached",
        "detached HEAD（{hash}）— ブランチを選ぶと切り替えます",
    ),
    ("branch.empty", "ブランチがありません"),
    ("branch.new_placeholder", "新しいブランチ名"),
    ("branch.create", "作成して切り替え"),
    ("branch.name_required", "ブランチ名を入力してください"),
    (
        "branch.save_first",
        "未保存のタブがあります。先に保存してから切り替えてください",
    ),
    (
        "branch.not_a_repo",
        "Gitリポジトリ内のファイルを開いてください",
    ),
    (
        "branch.list_failed",
        "ブランチ一覧を取得できませんでした: {error}",
    ),
    ("cmd.stash_create", "Git: 変更をスタッシュに退避"),
    ("cmd.split_editor_right", "エディタを右に分割"),
    ("cmd.focus_left_pane", "左ペインにフォーカス"),
    ("cmd.focus_right_pane", "右ペインにフォーカス"),
    ("cmd.move_tab_to_other_pane", "タブを反対側のペインへ移動"),
    ("cmd.close_split", "分割を解除"),
    ("tab.open_in_right_pane", "右に分割して開く"),
    ("tab.move_to_other_pane", "反対側のペインへ移動"),
    ("tab.close", "タブを閉じる"),
    ("stash.title", "スタッシュ"),
    ("stash.create", "変更を退避"),
    ("stash.create_tip", "変更をスタッシュに退避"),
    ("stash.message_placeholder", "メッセージ（任意）"),
    ("stash.include_untracked", "未追跡ファイルも含める"),
    ("stash.create_submit", "退避する"),
    ("stash.empty", "スタッシュはありません"),
    ("stash.apply", "適用"),
    (
        "stash.apply_tip",
        "作業ツリーに適用（スタッシュは残ります）",
    ),
    ("stash.pop", "Pop"),
    (
        "stash.pop_tip",
        "適用してスタッシュを削除（競合時は残ります）",
    ),
    ("stash.drop_tip", "スタッシュを削除"),
    (
        "stash.drop_confirm",
        "{reference} を削除しますか？元に戻せません",
    ),
    (
        "stash.save_first_create",
        "未保存のタブがあります。先に保存してから退避してください",
    ),
    (
        "stash.save_first_apply",
        "未保存のタブがあります。先に保存してから適用してください",
    ),
    (
        "stash.list_failed",
        "スタッシュ一覧を取得できませんでした: {error}",
    ),
    ("stash.op_create", "スタッシュ作成"),
    ("stash.op_apply", "スタッシュ適用"),
    ("stash.op_drop", "スタッシュ削除"),
    ("cmd.github_gist", "GitHub: Gistに共有"),
    ("cmd.github_issues", "GitHub: Issue / PR一覧"),
    ("update.button", "更新"),
    (
        "update.available_tip",
        "新しいバージョン {version} があります",
    ),
    ("update.title", "アップデート"),
    (
        "update.available_body",
        "新しいバージョン {version} が利用できます（現在 {current}）",
    ),
    ("update.release_notes", "リリースノート"),
    ("update.update_now", "今すぐ更新"),
    ("update.later", "後で"),
    ("update.open_release", "Releaseページを開く"),
    ("update.downloading", "ダウンロード中… {percent}%"),
    (
        "update.download_failed",
        "ダウンロードに失敗しました: {error}",
    ),
    ("update.check_failed", "更新の確認に失敗しました: {error}"),
    ("update.up_to_date", "最新バージョンです（{version}）"),
    ("update.checking", "更新を確認中…"),
    (
        "update.no_asset",
        "インストーラーが見つかりませんでした。Releaseページからダウンロードしてください",
    ),
    (
        "update.save_first",
        "未保存のタブがあります。先に保存してから更新してください",
    ),
    (
        "update.zip_downloaded",
        "zipをダウンロードしました。展開して上書きしてください: {path}",
    ),
    ("update.settings_check", "起動時に更新を確認"),
    (
        "update.settings_check_desc",
        "GitHub Releasesで新しいバージョンを確認し、上部バーに更新ボタンを表示します",
    ),
    ("update.check_now", "今すぐ確認"),
    ("update.current_version", "現在のバージョン: {version}"),
    ("update.changelog_tab", "Changelog {version}"),
    (
        "update.installer_starting",
        "インストーラーを起動します。SagamiCodeを終了します…",
    ),
    ("cmd.check_updates", "アップデートを確認"),
    ("update.settings_auto", "自動でアップデート"),
    (
        "update.settings_auto_desc",
        "新しいバージョンが見つかったら自動でダウンロードし、MSIインストーラーを実行して更新します（Windowsのみ）。未保存のタブや実行中のターミナルがある間は終了せず、安全になってから実行します",
    ),
    (
        "update.auto_deferred",
        "アップデートの準備ができました。未保存のタブや実行中のターミナルがなくなったら自動で更新します",
    ),
    ("update.changelog_heading", "Changelog"),
    ("update.changelog_subtitle", "SagamiCode {version} の変更点"),
    ("settings.file_assoc", "ファイル関連付け"),
    (
        "settings.file_assoc_desc",
        "テキストファイル（.txt / .md / .rs 等）を「プログラムから開く」の候補に SagamiCode を追加します（Windowsのみ）。既定アプリは変更しません",
    ),
    ("settings.file_assoc_type_name", "テキストファイル"),
    (
        "settings.file_assoc_app_desc",
        "git連動のメモ帳／軽量コードエディタ",
    ),
    (
        "settings.default_apps_open",
        "Windowsの既定アプリ設定を開く",
    ),
    (
        "settings.default_apps_open_tip",
        "既定アプリの変更はWindowsの設定画面で行います",
    ),
    (
        "msg.file_assoc_on",
        "ファイル関連付けを登録しました。「プログラムから開く」から選べます",
    ),
    ("msg.file_assoc_off", "ファイル関連付けの登録を解除しました"),
    (
        "msg.file_assoc_failed",
        "ファイル関連付けを変更できませんでした: {error}",
    ),
    ("find.next", "次へ"),
    ("find.next_tip", "次の一致へ (Enter)"),
    ("find.previous", "前へ"),
    ("find.previous_tip", "前の一致へ (Shift+Enter)"),
    ("find.case_sensitive", "大文字と小文字を区別する"),
    ("find.close_tip", "検索バーを閉じる (Esc)"),
    ("find.replace_next_tip", "現在の一致を置換して次へ"),
    ("find.replace_all", "すべて置換"),
    ("find.replace_all_tip", "一致する箇所をすべて置換"),
    ("find.options", "検索オプション"),
    ("find.whole_word", "単語単位で検索する"),
    ("find.regex", "正規表現を使う"),
    ("find.show_replace", "置換を表示"),
    ("find.hide_replace", "置換を隠す"),
    ("find.invalid_regex", "正規表現が不正です"),
    ("find.regex_error", "正規表現が不正です: {error}"),
    ("status.untracked", " (未追跡)"),
    (
        "status.source_control_tip",
        "ソース管理パネルを開く／閉じる (Ctrl+Shift+G)",
    ),
    ("status.line_col", "{line}行、{col}列"),
    ("status.char_count", "{count}文字"),
    ("status.long_line_limited", "長い行のため表示を制限中"),
    (
        "msg.settings_save_failed",
        "設定を保存できませんでした: {error}",
    ),
    (
        "msg.markdown_preview_md_only",
        "Markdownプレビューは .md ファイルで使えます",
    ),
    (
        "msg.comment_unknown",
        "この拡張子ではコメント記号が分かりません",
    ),
    ("msg.autosaved", "自動保存しました（{count}件）"),
    ("msg.opened", "開きました: {path}"),
    ("msg.loading_path", "読み込み中…: {path}"),
    ("msg.open_failed", "開けませんでした: {path} ({error})"),
    (
        "msg.loading_wait_save",
        "読み込み中です。完了してから保存してください",
    ),
    ("msg.save_failed", "保存できませんでした: {error}"),
    ("msg.saved", "保存しました: {path}"),
    ("msg.saved_with_message", "保存しました: {path} / {message}"),
    (
        "msg.saved_commit_failed",
        "保存しました（gitコミット失敗: {error}）",
    ),
    (
        "msg.file_deleted",
        "ファイルが削除されました: {path}（保存すると再作成されます）",
    ),
    (
        "msg.reload_failed",
        "再読込できませんでした: {path} ({error})",
    ),
    ("msg.external_reloaded", "外部変更を再読込しました: {path}"),
    (
        "msg.keep_own_changes",
        "自分の変更を保持します（保存で上書きされます）",
    ),
    (
        "msg.syntax_highlight_state",
        "シンタックスハイライト: {state}",
    ),
    ("msg.animations_state", "アニメーション: {state}"),
    ("msg.minimap_state", "ミニマップ: {state}"),
    ("msg.indent_guides_state", "インデントガイド: {state}"),
    ("msg.found_line", "見つかりました: {line}行目"),
    ("msg.not_found", "見つかりません: {query}"),
    ("msg.replaced_count", "{count}件置換しました"),
    (
        "msg.open_file_for_history",
        "ファイルを開いてから履歴を見てください",
    ),
    ("msg.fetching_history", "履歴を取得中…"),
    ("msg.no_commit_history", "コミット履歴がありません"),
    ("msg.history_failed", "履歴を取得できませんでした: {error}"),
    (
        "msg.open_file_for_preview",
        "ファイルを開いてからプレビューしてください",
    ),
    ("msg.fetching_old_version", "過去版を取得中…"),
    (
        "msg.old_version_failed",
        "過去版を取得できませんでした: {error}",
    ),
    (
        "msg.restored_version",
        "{version} の版に戻しました（未保存）",
    ),
    (
        "msg.open_file_first",
        "ファイルを開いてから実行してください",
    ),
    ("msg.running", "{label}実行中…"),
    ("msg.done", "完了"),
    ("msg.label_done", "{label}完了"),
    ("msg.label_failed", "{label}失敗: {error}"),
    ("msg.unknown_error", "不明なエラー"),
    (
        "msg.enter_commit_message",
        "コミットメッセージを入力してください",
    ),
    ("msg.no_changes_to_commit", "コミットする変更がありません"),
    (
        "msg.committed_push_failed",
        "{committed}（push失敗: {error}）",
    ),
    ("msg.committed_synced", "{committed} / 同期: {synced}"),
    (
        "msg.committed_sync_failed",
        "{committed}（同期失敗: {error}）",
    ),
    ("msg.stage", "ステージ"),
    ("msg.unstage", "ステージ解除"),
    ("msg.discard_changes", "変更の破棄"),
    ("msg.fetching_diff", "差分を取得中…"),
    ("msg.diff_title", "差分: {path}"),
    ("msg.no_diff", "（差分はありません）"),
    ("msg.diff_failed", "差分を取得できませんでした: {error}"),
    (
        "msg.file_missing_deleted",
        "ファイルがありません（削除済み）: {path}",
    ),
    ("msg.session_restored", "前回のタブを復元しました"),
    ("msg.recovered_note", "復旧したメモ"),
    ("msg.recovered_notes", "{count}件の未保存メモを復旧しました"),
    ("dialog.unsaved_title", "未保存の変更"),
    (
        "dialog.unsaved_close",
        "「{title}」に未保存の変更があります。保存しますか？",
    ),
    (
        "dialog.unsaved_quit",
        "未保存の変更があります。すべて保存して終了しますか？",
    ),
    ("dialog.quit_terminal_title", "実行中のターミナル"),
    (
        "dialog.quit_terminal_body",
        "実行中のターミナルがあります。終了するとプロセスも終了します。終了しますか？",
    ),
    (
        "dialog.quit_terminal_note",
        "実行中のターミナルも終了します。",
    ),
    ("dialog.dont_show_again", "次回から表示しない"),
    ("dialog.save", "保存する"),
    (
        "dialog.choose_save_location_close",
        "保存先を選んでから閉じてください",
    ),
    (
        "dialog.untitled_choose_location",
        "名前未設定のタブがあります。保存先を選んでください",
    ),
    ("dialog.dont_save", "保存しない"),
    ("dialog.recovery_title", "未保存メモの復旧"),
    (
        "dialog.recovery_body",
        "前回、保存されていないメモが残っています。復旧しますか？",
    ),
    ("dialog.recover", "復旧する"),
    ("dialog.discard", "破棄する"),
    ("dialog.recent_opened", "最近開いたファイル"),
    ("dialog.none_yet", "（まだありません）"),
    (
        "dialog.file_history_hint",
        "ファイル履歴（クリックでプレビュー）",
    ),
    ("dialog.close_history_panel", "履歴パネルを閉じる"),
    ("dialog.restore_this_version", "この版に戻す"),
    ("dialog.close_preview", "プレビューを閉じる"),
    (
        "dialog.discard_confirm",
        "「{path}」の変更を破棄しますか？この操作は元に戻せません。",
    ),
    (
        "dialog.diff_truncated",
        "…以降 {total} 行中 {shown} 行まで表示",
    ),
    ("dialog.external_changed_title", "外部で変更されました"),
    (
        "dialog.external_changed_body",
        "「{title}」が他のアプリや git pull などで変更されました。未保存の変更があります。どうしますか？",
    ),
    ("dialog.reload", "再読込する"),
    ("dialog.keep_mine", "自分の変更を保持"),
    ("settings.general", "一般"),
    ("settings.git", "git連動"),
    ("settings.about", "情報"),
    ("settings.appearance", "外観"),
    ("settings.editor", "エディタ"),
    ("settings.terminal", "ターミナル"),
    (
        "settings.appearance_tip",
        "テーマ・アクセント色・アニメーションの設定",
    ),
    (
        "settings.editor_tip",
        "フォント・折り返し・ミニマップなどの設定",
    ),
    ("settings.github_tip", "GitHubログインの設定"),
    ("settings.terminal_tip", "ターミナルのシェルの設定"),
    ("settings.update_tip", "アップデート確認の設定"),
    ("settings.search_placeholder", "設定を検索…"),
    (
        "settings.search_no_results",
        "「{query}」に一致する設定はありません",
    ),
    ("settings.general_tip", "言語・保存・セッションなどの設定"),
    ("settings.git_tip", "自動コミットなどの設定"),
    ("settings.about_tip", "アプリ情報"),
    ("settings.set_to", "{label} に設定"),
    ("settings.language", "言語"),
    (
        "settings.language_desc",
        "UIの表示言語（すぐに切り替わります）",
    ),
    ("settings.language_system", "システムに従う"),
    (
        "settings.dark_theme_desc",
        "オフでライトテーマ（Windows 11 Fluent風）",
    ),
    ("settings.accent_color", "アクセント色"),
    (
        "settings.accent_color_desc",
        "ボタン・選択・カーソルなどの色（すぐに切り替わります）",
    ),
    ("settings.accent_blue", "青"),
    ("settings.accent_green", "緑"),
    ("settings.accent_purple", "紫"),
    ("settings.accent_pink", "ピンク"),
    ("settings.accent_orange", "オレンジ"),
    ("settings.accent_teal", "ティール"),
    ("settings.accent_custom", "カスタム"),
    (
        "settings.accent_custom_hint",
        "#RRGGBB 形式で入力して Enter（明度は自動調整）",
    ),
    ("settings.accent_apply", "適用"),
    (
        "settings.accent_invalid",
        "#RRGGBB 形式で入力してください（例: #7c3aed）",
    ),
    ("settings.font_size", "フォントサイズ"),
    ("settings.font_size_desc", "エディタの文字サイズ"),
    ("settings.line_numbers_desc", "左端に行番号を表示する"),
    (
        "settings.syntax_highlight_desc",
        "コードや設定ファイルのキーワード・文字列・コメント等を色分けする",
    ),
    (
        "settings.animations_desc",
        "パネルやメニュー、ダイアログの開閉に滑らかな動きを付ける",
    ),
    (
        "settings.minimap_desc",
        "エディタ右端にファイル全体の縮小表示を出す（クリック／ドラッグで移動）",
    ),
    (
        "settings.indent_guides_desc",
        "インデントの深さごとに縦線を表示する（カーソル行のブロックは少し濃く表示）",
    ),
    (
        "settings.word_wrap_desc",
        "長い行をエディタの幅で折り返して表示する（OFFで横スクロール）",
    ),
    ("settings.restore_session", "前回のタブを復元"),
    (
        "settings.restore_session_desc",
        "起動時に前回開いていたファイル・無題メモ・カーソル位置を復元する",
    ),
    ("settings.autosave", "自動保存"),
    (
        "settings.autosave_desc",
        "ファイルがあるタブを定期的に保存する（gitコミットはしない）",
    ),
    ("settings.autosave_interval", "自動保存の間隔"),
    ("settings.seconds", "秒"),
    ("settings.autosave_interval_desc", "自動保存する間隔"),
    ("settings.seconds_30", "30秒"),
    ("settings.seconds_60", "60秒"),
    ("settings.minutes_5", "5分"),
    ("settings.save_encoding", "保存時の文字コード"),
    (
        "settings.save_encoding_desc",
        "新規ファイルと現在のタブに適用（開いたファイルは判定結果を保持）",
    ),
    ("settings.git_auto_commit", "保存時に自動コミット"),
    (
        "settings.git_auto_commit_desc",
        "gitリポジトリ内のファイルを手動保存したとき、そのファイルだけコミットする",
    ),
    ("settings.git_about_title", "git連動について"),
    (
        "settings.git_about_body",
        "リポジトリ内のファイルでは、ステータスバーにブランチと変更状態、左端に前回コミットとの差分（緑=追加、黄=変更、赤=削除）を表示します。左端のブランチアイコン（または表示メニュー、Ctrl+Shift+G）で開くソース管理パネルから、ステージ・コミット・同期（pull / push）・変更ファイルの差分確認・コミットグラフの閲覧ができます。「ファイル履歴」で過去版のプレビューと復元もできます。認証はgitのcredential helperに任せます。gitが入っていない環境では通常のメモ帳として動きます。",
    ),
    (
        "settings.about_body",
        "git連動のメモ帳。Rust + GPUI製。アイコンは Google Material Symbols（Apache-2.0）。",
    ),
    ("settings.close_tip", "設定を閉じる"),
    ("scm.updating", "更新中…"),
    (
        "scm.open_file_hint",
        "ファイルを開くと、そのファイルが属するリポジトリを表示します。",
    ),
    (
        "scm.no_repository",
        "リポジトリがありません。このファイルはgitリポジトリの外にあります。",
    ),
    (
        "scm.commit_placeholder",
        "メッセージ (Ctrl+Enter で \"{branch}\" にコミット)",
    ),
    (
        "scm.commit_staged_tip",
        "ステージ済みの変更をコミット (Ctrl+Enter)",
    ),
    ("scm.running", "実行中…"),
    ("scm.commit_push_sync_tip", "コミットしてプッシュ／同期"),
    ("scm.commit_and_push", "コミットしてプッシュ"),
    ("scm.commit_and_sync", "コミットして同期"),
    ("scm.staged_changes", "ステージされている変更"),
    ("scm.changes", "変更"),
    ("scm.no_changes", "変更はありません"),
    ("scm.history_graph", "履歴グラフ"),
    ("scm.sync_tip", "同期（pull してから push）"),
    ("scm.pull_tip", "プル（リモートの変更を取り込む）"),
    ("scm.push_tip", "プッシュ（コミットをリモートへ送る）"),
    ("scm.open_file_tip", "ファイルを開く"),
    ("diff.tab_title", "{name} (差分)"),
    ("diff.tab_title_staged", "{name} (ステージ済み差分)"),
    ("diff.readonly", "読み取り専用"),
    ("diff.open_file", "ファイルを開く"),
    ("image.fit", "フィット"),
    ("image.fit_tip", "表示領域に合わせる"),
    ("image.actual_tip", "100%表示"),
    ("image.zoom_in_tip", "拡大"),
    ("image.zoom_out_tip", "縮小"),
    ("image.readonly", "読み取り専用"),
    (
        "msg.image_invalid",
        "画像として開けません（形式が一致しないか、壊れています）: {path}",
    ),
    (
        "msg.image_dimensions_too_large",
        "画像の寸法が大きすぎるため開けません: {path}",
    ),
    ("msg.image_readonly", "画像プレビューは読み取り専用です"),
    (
        "dialog_filter.image_files",
        "画像ファイル (*.png; *.jpg; *.jpeg; *.gif; *.webp; *.bmp; *.svg; *.ico)",
    ),
    (
        "dialog_filter.text_and_image_files",
        "テキスト／画像ファイル (*.txt; *.md; *.log; *.csv; *.json; *.toml; *.rs; *.py; *.ini; *.xml; *.html; *.css; *.js; *.ts; *.png; *.jpg; *.jpeg; *.gif; *.webp; *.bmp; *.svg; *.ico)",
    ),
    ("scm.discard_change", "変更を破棄"),
    ("scm.unstage_change", "ステージを取り消す"),
    ("scm.stage_change", "変更をステージ"),
    (
        "scm.preview_commit_tip",
        "現在のファイルをこのコミットの内容でプレビュー",
    ),
    ("scm.preview_version", "現在のファイルをこの版でプレビュー"),
    ("explorer.new_file_name", "新しいファイル名"),
    ("explorer.new_folder_name", "新しいフォルダ名"),
    ("explorer.new_name", "新しい名前"),
    (
        "explorer.root_changed",
        "エクスプローラーのルートを変更しました",
    ),
    ("explorer.invalid_name", "名前が不正です"),
    ("explorer.create_failed", "作成できませんでした: {error}"),
    ("explorer.folder_created", "フォルダを作成しました: {name}"),
    ("explorer.renamed", "名前を変更しました: {name}"),
    (
        "explorer.rename_failed",
        "名前を変更できませんでした: {error}",
    ),
    ("explorer.deleted", "削除しました: {name}"),
    ("explorer.delete_failed", "削除できませんでした: {error}"),
    ("explorer.new_file_at_root", "ルートに新しいファイルを作成"),
    (
        "explorer.new_folder_at_root",
        "ルートに新しいフォルダを作成",
    ),
    ("explorer.open_another_folder", "別のフォルダを開く"),
    ("explorer.collapse_all", "すべて折りたたむ"),
    ("common.new_project", "新しいプロジェクトを作成"),
    ("project.title", "新しいプロジェクトを作成"),
    ("project.name", "プロジェクト名"),
    ("project.name_placeholder", "my-project"),
    ("project.location", "場所"),
    ("project.choose_location", "選択"),
    ("project.target_path", "作成先: {path}"),
    ("project.template", "テンプレート"),
    ("project.language", "言語"),
    ("project.git_create", "Gitリポジトリも作成"),
    (
        "project.git_create_desc",
        "git init と言語別の .gitignore、README.md を作成します",
    ),
    ("project.template_empty", "空のフォルダ"),
    ("project.template_empty_desc", "フォルダだけを作成します"),
    ("project.template_rust", "Rust"),
    (
        "project.template_rust_desc",
        "Cargo.toml と src/main.rs を作成します",
    ),
    ("project.template_git", "Gitリポジトリ"),
    (
        "project.template_git_desc",
        "git init と README.md、.gitignore を作成します",
    ),
    ("project.template_rust_git", "Rust + Git"),
    (
        "project.template_rust_git_desc",
        "Rustプロジェクトを作成して git init します",
    ),
    ("project.create", "作成"),
    ("project.creating", "作成中…"),
    ("project.created", "プロジェクトを作成しました: {name}"),
    (
        "project.error_invalid_name",
        "プロジェクト名が不正です（使用できない文字が含まれているか、空です）",
    ),
    (
        "project.error_parent_missing",
        "作成先のフォルダが存在しません。場所を選び直してください",
    ),
    (
        "project.error_exists_not_empty",
        "同名のフォルダが既にあり、空ではありません。上書きはしません",
    ),
    ("project.error_exists_file", "同名のファイルが既にあります"),
    (
        "project.error_create_failed",
        "作成できませんでした: {error}",
    ),
    (
        "project.git_init_failed",
        "プロジェクトは作成しましたが、git init に失敗しました: {error}",
    ),
    (
        "explorer.open_folder_hint",
        "フォルダを開くと、ファイルツリーを表示します。",
    ),
    ("explorer.truncated", "先頭{count}件のみ表示しています"),
    ("explorer.input_hint", "{label}（Enterで確定、Escで取消）"),
    ("explorer.new_file", "新しいファイル"),
    ("explorer.new_folder", "新しいフォルダ"),
    ("explorer.make_root", "このフォルダをルートにする"),
    ("explorer.reveal", "エクスプローラーで表示"),
    ("explorer.rename", "名前の変更"),
    ("explorer.delete_folder_q", "フォルダを削除しますか？"),
    ("explorer.delete_file_q", "ファイルを削除しますか？"),
    (
        "explorer.delete_confirm",
        "「{name}」を完全に削除します。元に戻せません。",
    ),
    (
        "dialog_filter.text_files",
        "テキストファイル (*.txt; *.md; *.log; *.csv; *.json; *.toml; *.rs; *.py; *.ini; *.xml; *.html; *.css; *.js; *.ts)",
    ),
    ("dialog_filter.all_files", "すべてのファイル (*.*)"),
    ("dialog_filter.open_text", "テキストファイルを開く"),
    ("dialog_filter.text_txt", "テキストファイル (*.txt)"),
    ("preview.empty_document", "（空のドキュメント）"),
    ("preview.image", "画像: {alt}"),
    ("preview.link_not_found", "リンク先が見つかりません: {url}"),
    ("preview.alert_note", "注記"),
    ("preview.alert_tip", "ヒント"),
    ("preview.alert_important", "重要"),
    ("preview.alert_warning", "警告"),
    ("preview.alert_caution", "注意"),
    ("gitmsg.not_a_repository", "Gitリポジトリ内ではありません"),
    ("gitmsg.no_changes", "変更なし"),
    ("gitmsg.committed_hash", "コミットしました: {hash}"),
    ("gitmsg.committed", "コミットしました"),
    (
        "gitmsg.file_not_in_commit",
        "指定したコミットにファイルがありません",
    ),
    (
        "gitmsg.binary_cannot_show",
        "バイナリファイルのため表示できません",
    ),
    (
        "gitmsg.not_utf8_cannot_show",
        "UTF-8のテキストではないため表示できません",
    ),
    ("gitmsg.push_done", "pushが完了しました"),
    ("gitmsg.pull_done", "pullが完了しました"),
    ("gitmsg.branch_switched", "ブランチを切り替えました: {name}"),
    ("gitmsg.branch_created", "ブランチを作成しました: {name}"),
    (
        "gitmsg.branch_exists",
        "同名のブランチが既にあります: {name}",
    ),
    ("gitmsg.branch_invalid", "不正なブランチ名です: {name}"),
    (
        "gitmsg.branch_conflict",
        "作業ツリーの変更と競合するため切り替えできませんでした。変更をコミットするか退避してから再試行してください: {detail}",
    ),
    (
        "gitmsg.branch_switch_failed",
        "ブランチを切り替えできませんでした: {detail}",
    ),
    (
        "gitmsg.branch_list_failed",
        "ブランチ一覧を取得できませんでした: {detail}",
    ),
    ("gitmsg.stash_created", "変更をスタッシュに退避しました"),
    (
        "gitmsg.stash_created_message",
        "変更をスタッシュに退避しました: {message}",
    ),
    (
        "gitmsg.stash_applied",
        "スタッシュを適用しました: {reference}",
    ),
    (
        "gitmsg.stash_popped",
        "スタッシュを適用して削除しました: {reference}",
    ),
    (
        "gitmsg.stash_dropped",
        "スタッシュを削除しました: {reference}",
    ),
    ("gitmsg.stash_no_changes", "退避する変更がありません"),
    (
        "gitmsg.stash_no_changes_hint",
        "退避する変更がありません（未追跡ファイルだけの場合は「未追跡ファイルも含める」を有効にしてください）",
    ),
    (
        "gitmsg.stash_invalid_reference",
        "不正なスタッシュ参照です: {reference}",
    ),
    (
        "gitmsg.stash_not_found",
        "スタッシュが見つかりません（既に削除／適用済みの可能性があります）: {reference}",
    ),
    (
        "gitmsg.stash_stale",
        "スタッシュ一覧が古くなっています（{reference} の内容が変わりました）。一覧を更新してから再試行してください",
    ),
    (
        "gitmsg.stash_unborn_create",
        "初回コミット前はスタッシュを作成できません",
    ),
    (
        "gitmsg.stash_unborn_apply",
        "初回コミット前はスタッシュを適用できません",
    ),
    (
        "gitmsg.stash_message_invalid",
        "スタッシュのメッセージが長すぎるか、改行・制御文字を含んでいます",
    ),
    (
        "gitmsg.stash_operation_in_progress",
        "{op}の最中のためスタッシュを操作できません（操作を完了／中止してからにしてください）",
    ),
    (
        "gitmsg.stash_unmerged",
        "未解決の競合があるためスタッシュを操作できません（競合を解決してからにしてください）",
    ),
    (
        "gitmsg.stash_conflict",
        "競合が発生したためスタッシュを適用できませんでした。競合マーカーのあるファイルを解決してください（{reference}は削除されずに残っています）",
    ),
    (
        "gitmsg.stash_worktree_conflict",
        "作業ツリーの変更と競合するためスタッシュを適用できませんでした（変更もスタッシュもそのまま残っています。変更をコミットするか退避してから再試行してください）",
    ),
    (
        "gitmsg.stash_untracked_exists",
        "未追跡ファイルが既に存在するため、スタッシュ内の未追跡ファイルを復元できませんでした（既存ファイルは上書きされず、スタッシュも残っています。追跡ファイルの変更だけ適用されている場合があります）",
    ),
    (
        "gitmsg.stash_apply_failed",
        "スタッシュを適用できませんでした（スタッシュは残っています）",
    ),
    (
        "gitmsg.stash_create_failed",
        "スタッシュを作成できませんでした",
    ),
    (
        "gitmsg.stash_drop_failed",
        "スタッシュを削除できませんでした",
    ),
    (
        "gitmsg.stash_list_failed",
        "スタッシュ一覧を取得できませんでした: {detail}",
    ),
    ("gitmsg.staged", "ステージしました: {path}"),
    ("gitmsg.unstaged", "ステージを解除しました: {path}"),
    (
        "gitmsg.conflict_cannot_discard",
        "競合中のため破棄できません: {path}",
    ),
    (
        "gitmsg.deleted_untracked",
        "未追跡ファイルを削除しました: {path}",
    ),
    ("gitmsg.discarded", "変更を破棄しました: {path}"),
    (
        "gitmsg.cannot_discard_directory",
        "ディレクトリは破棄できません: {path}",
    ),
    (
        "gitmsg.no_discardable_changes",
        "破棄できる変更がありません: {path}",
    ),
    ("gitmsg.empty_commit_message", "コミットメッセージが空です"),
    (
        "gitmsg.resolve_conflicts_first",
        "競合を解決してからコミットしてください",
    ),
    ("gitmsg.pull_failed", "pullに失敗しました"),
    ("gitmsg.pull_failed_detail", "pullに失敗しました: {detail}"),
    ("gitmsg.push_failed_detail", "pushに失敗しました: {detail}"),
    (
        "gitmsg.read_failed",
        "ファイルを読み取れませんでした: {error}",
    ),
    (
        "gitmsg.binary_diff",
        "バイナリファイルのため差分を表示できません",
    ),
    ("gitmsg.specify_file", "ファイルを指定してください"),
    (
        "gitmsg.command_failed",
        "git {command} が失敗しました: {detail}",
    ),
    (
        "gitmsg.command_failed_code",
        "git {command} が失敗しました: {detail}（終了コード {code}）",
    ),
    (
        "gitmsg.command_timeout",
        "git {command} がタイムアウトしました（{seconds}秒）",
    ),
    ("gitmsg.exit_code", "終了コード {code}"),
    (
        "gitmsg.discarded_worktree",
        "作業ツリーの変更を破棄しました（ステージ済み変更は残ります）: {path}",
    ),
    (
        "gitmsg.discarded_staged",
        "ステージ済み変更を破棄しました（作業ツリーは残ります）: {path}",
    ),
    (
        "gitmsg.deleted_recreated",
        "再作成されたファイルを削除しました（ステージ済み変更は残ります）: {path}",
    ),
    (
        "gitmsg.no_worktree_changes",
        "破棄できる作業ツリーの変更がありません: {path}",
    ),
    (
        "gitmsg.no_staged_changes",
        "ステージ済み変更がありません: {path}",
    ),
    (
        "dialog.reload_unsaved_body",
        "「{title}」には未保存の変更があります。再読込すると失われます。再読込しますか？",
    ),
    ("dialog.commit_all_title", "すべての変更をコミット"),
    (
        "dialog.commit_all_body",
        "ステージ済みの変更がありません。未追跡ファイルと削除を含むすべての変更（{count}件）をステージしてコミットしますか？",
    ),
    ("dialog.commit_all", "すべてコミット"),
    (
        "scm.commit_all_tip",
        "ステージ済みがないため、未追跡・削除を含む全変更をコミットします（確認あり）",
    ),
    (
        "dialog.discard_untracked",
        "「{path}」は未追跡ファイルです。破棄するとファイル自体が削除され、元に戻せません。削除しますか？",
    ),
    (
        "dialog.discard_staged_new",
        "「{path}」はステージ済みの新規ファイルです。破棄するとインデックスから外れ、ファイル自体も削除されます。元に戻せません。",
    ),
    (
        "dialog.discard_tracked",
        "「{path}」のステージ済み・未ステージ両方の変更をHEADの状態に戻します。元に戻せません。",
    ),
    (
        "dialog.discard_worktree",
        "「{path}」の未ステージ変更だけを破棄します（ステージ済み変更は残ります）。元に戻せません。",
    ),
    (
        "msg.external_changed_save_blocked",
        "ファイルが外部で変更されているため保存を中止しました: {path}",
    ),
    (
        "msg.encoding_lossy_blocked",
        "{encoding}で表せない文字があるため保存を中止しました。文字コードをUTF-8に変えてください",
    ),
    (
        "msg.binary_refused",
        "バイナリまたはUTF-16のファイルは開けません（内容を壊さないため）: {path}",
    ),
    (
        "msg.file_too_large",
        "ファイルが大きすぎるため開けません（上限{limit}MB）: {path}",
    ),
    ("msg.dialog_failed", "ファイルダイアログを開けませんでした"),
    ("msg.already_open", "既に開いています: {path}"),
    (
        "msg.another_instance",
        "別のSagamiCodeが起動中の可能性があります。セッションの上書きに注意してください",
    ),
    (
        "msg.reload_blocked_dirty",
        "未保存の変更があるため再読込を中止しました",
    ),
    (
        "msg.save_as_other_tab",
        "保存先は別のタブで開いているため中止しました: {path}",
    ),
    (
        "explorer.deleted_dirty_tabs",
        "削除しました。未保存タブ{count}件は内容を保持しています（保存すると再作成されます）",
    ),
    (
        "explorer.delete_confirm_dirty",
        "「{name}」を完全に削除します。未保存のタブ{count}件の内容は保持されますが、ファイルは元に戻せません。",
    ),
    (
        "explorer.truncated_rows",
        "表示行数の上限のため一部のみ表示しています",
    ),
    ("preview.anchor_not_found", "見出しが見つかりません: {url}"),
    (
        "project.error_path_too_long",
        "プロジェクト名または作成先パスが長すぎます",
    ),
    (
        "msg.encoding_changed_dirty",
        "文字コードを変更しました（未保存）",
    ),
    (
        "msg.session_write_failed",
        "セッションを保存できませんでした: {error}",
    ),
    ("setup.title", "セットアップ"),
    ("setup.welcome_title", "SagamiCodeへようこそ"),
    (
        "setup.welcome_desc",
        "git連動のメモ帳／軽量コードエディタです。最初に表示言語を選んでください（あとで設定画面から変更できます）。",
    ),
    ("setup.step_of", "{current} / {total}"),
    ("setup.back", "戻る"),
    ("setup.next", "次へ"),
    ("setup.skip", "スキップ"),
    ("setup.finish", "始める"),
    ("setup.appearance_title", "見た目"),
    (
        "setup.appearance_desc",
        "テーマ、アクセント色、エディタの文字サイズを選んでください。",
    ),
    ("setup.theme_light", "ライト"),
    ("setup.theme_dark", "ダーク"),
    ("setup.font_preview", "あいうえお ABC abc 0123"),
    ("setup.editor_title", "エディタ"),
    (
        "setup.editor_desc",
        "好みに合わせて切り替えてください（あとで設定画面から変更できます）。",
    ),
    (
        "setup.github_desc",
        "連携するとアバター表示、pull / push の認証、Gist共有、Issue / PR一覧が使えます。任意なのでスキップしても大丈夫です。",
    ),
    (
        "setup.file_assoc_note",
        "任意です。オンにするとテキストファイルの「プログラムから開く」候補に SagamiCode が追加されます（既定アプリは変更しません）。",
    ),
    ("setup.done_title", "準備ができました"),
    (
        "setup.done_desc",
        "設定は設定画面からいつでも変更できます。セットアップは設定画面から再表示もできます。",
    ),
    ("setup.reopen", "セットアップを再表示"),
    (
        "setup.reopen_desc",
        "初回起動時のセットアップ（言語・テーマ・GitHub連携など）をもう一度表示します",
    ),
    (
        "setup.close_tip",
        "セットアップを閉じる（完了扱いになります）",
    ),
];

const EN: Table = &[
    ("menu.file", "File"),
    ("menu.edit", "Edit"),
    ("menu.view", "View"),
    ("common.new_tab", "New Tab"),
    ("common.open", "Open"),
    ("common.save", "Save"),
    ("common.save_as", "Save As"),
    ("common.recent_files", "Recent Files"),
    ("common.quit", "Exit"),
    ("common.undo", "Undo"),
    ("common.redo", "Redo"),
    ("common.cut", "Cut"),
    ("common.copy", "Copy"),
    ("common.paste", "Paste"),
    ("common.delete", "Delete"),
    ("common.select_all", "Select All"),
    ("common.find", "Find"),
    ("common.replace", "Replace"),
    ("common.settings", "Settings"),
    ("common.cancel", "Cancel"),
    ("common.close", "Close"),
    ("error.failed", "{label} failed"),
    ("error.copied", "Copied"),
    ("error.more", "{count} more error(s)"),
    ("error.auto_commit_failed", "Auto-commit failed"),
    ("error.history_failed", "Could not load history"),
    ("error.old_version_failed", "Could not load the old version"),
    ("error.diff_failed", "Could not load the diff"),
    ("error.gist_failed", "Could not create the Gist"),
    ("error.scm_failed", "Could not load git status"),
    ("error.committed_push_failed", "{committed} (push failed)"),
    ("error.committed_sync_failed", "{committed} (sync failed)"),
    ("common.explorer", "Explorer"),
    ("common.source_control", "Source Control"),
    ("common.file_history", "File History"),
    ("common.command_palette", "Command Palette"),
    ("common.file_search", "File Search"),
    ("common.line_numbers", "Line Numbers"),
    ("common.word_wrap", "Word Wrap"),
    ("common.syntax_highlight", "Syntax Highlighting"),
    ("common.animations", "Animations"),
    ("common.minimap", "Minimap"),
    ("common.indent_guides", "Indent Guides"),
    ("common.dark_theme", "Dark Theme"),
    ("common.commit", "Commit"),
    ("common.sync", "Sync"),
    ("common.loading", "Loading…"),
    ("common.refresh", "Refresh"),
    ("common.open_file", "Open File"),
    ("common.open_folder", "Open Folder"),
    ("common.untitled", "Untitled {number}"),
    ("edit.duplicate_lines", "Duplicate Line"),
    ("edit.move_line_up", "Move Line Up"),
    ("edit.move_line_down", "Move Line Down"),
    ("edit.toggle_comment", "Toggle Comment"),
    ("edit.delete_lines", "Delete Line"),
    ("edit.insert_line_below", "Insert Line Below"),
    ("edit.insert_line_above", "Insert Line Above"),
    ("view.zoom_in", "Zoom In"),
    ("view.zoom_out", "Zoom Out"),
    ("view.zoom_reset_menu", "Reset Zoom"),
    ("view.source_control_panel", "Source Control Panel"),
    ("view.markdown_edit", "Markdown: Edit"),
    ("view.markdown_preview", "Markdown: Preview"),
    ("view.markdown_split", "Markdown: Split View"),
    ("cmd.close_tab", "Close Tab"),
    ("cmd.next_tab", "Next Tab"),
    ("cmd.reload_file", "Reload File"),
    ("cmd.toggle_line_numbers", "Toggle Line Numbers"),
    ("cmd.toggle_word_wrap", "Toggle Word Wrap"),
    ("cmd.toggle_highlight", "Toggle Syntax Highlighting"),
    ("cmd.toggle_animations", "Toggle Animations"),
    ("cmd.toggle_minimap", "Toggle Minimap"),
    ("cmd.toggle_indent_guides", "Toggle Indent Guides"),
    ("cmd.zoom_reset", "Reset Zoom"),
    ("cmd.toggle_dark", "Toggle Dark/Light Theme"),
    ("cmd.file_explorer", "File Explorer"),
    ("cmd.git_pull", "Git: Pull"),
    ("cmd.branch_switch", "Git: Switch / Create Branch"),
    ("cmd.git_push", "Git: Push"),
    ("cmd.git_sync", "Git: Sync (Pull + Push)"),
    ("cmd.language_system", "Language: Follow System"),
    ("cmd.language_ja", "Language: 日本語"),
    ("cmd.language_en", "Language: English"),
    ("cmd.language_zh", "Language: 简体中文"),
    ("cmd.language_ko", "Language: 한국어"),
    ("palette.scanning_files", "Scanning files…"),
    ("palette.no_commands", "No matching commands"),
    ("palette.no_files", "No matching files"),
    ("palette.type_command", "Type a command"),
    ("palette.type_file_name", "Type a file name"),
    ("titlebar.minimize", "Minimize"),
    ("titlebar.restore", "Restore"),
    ("titlebar.maximize", "Maximize"),
    ("titlebar.close_tab", "Close Tab (Ctrl+W)"),
    ("titlebar.new_tab", "New Tab (Ctrl+N)"),
    ("md.edit_tip", "Edit (Ctrl+Shift+V to switch)"),
    ("md.split_tip", "Split View (Ctrl+Shift+V to switch)"),
    ("md.preview_tip", "Preview (Ctrl+Shift+V to switch)"),
    ("panel.folder", "Folder"),
    ("panel.explorer_tip", "File Explorer (Ctrl+Shift+E)"),
    ("panel.source_control_tip", "Source Control (Ctrl+Shift+G)"),
    ("panel.history", "History"),
    ("panel.history_tip", "Commit history of the current file"),
    ("common.terminal", "Terminal"),
    ("cmd.toggle_terminal", "Toggle Terminal Panel"),
    ("cmd.new_terminal", "Terminal: New Terminal"),
    ("terminal.tip", "Terminal (Ctrl+`)"),
    ("terminal.new_tip", "New Terminal"),
    ("terminal.close_tip", "Close Terminal Panel (Ctrl+`)"),
    ("terminal.close_tab_tip", "Close this terminal"),
    ("terminal.restart", "Restart"),
    ("terminal.exited", "The process has exited"),
    (
        "terminal.exited_code",
        "The process has exited (exit code {code})",
    ),
    (
        "terminal.press_enter_restart",
        "Press Enter or the restart button to restart",
    ),
    (
        "terminal.spawn_failed",
        "Could not start the shell: {error}",
    ),
    (
        "terminal.session_limit",
        "You can open up to {max} terminals",
    ),
    (
        "terminal.paste_confirm",
        "Paste {lines} lines? Newlines will run as Enter.",
    ),
    (
        "terminal.paste_too_large",
        "Paste is too large (limit {max_kb} KB)",
    ),
    (
        "terminal.input_queue_full",
        "The input queue is full; some input could not be sent",
    ),
    (
        "terminal.output_dropped",
        "Too much output; some of it was dropped",
    ),
    (
        "terminal.close_running_confirm",
        "Close this running terminal? Its process will be terminated.",
    ),
    (
        "terminal.restart_running_confirm",
        "Restart this running terminal? Its process will be terminated.",
    ),
    ("terminal.clipboard_set", "The terminal set the clipboard"),
    ("terminal.copied", "Copied"),
    ("settings.terminal_shell", "Terminal shell"),
    (
        "settings.terminal_shell_desc",
        "Shell for newly opened terminals (Windows: Auto uses pwsh if available, otherwise Windows PowerShell. Unix: Auto uses $SHELL)",
    ),
    ("settings.terminal_shell_auto", "Auto"),
    (
        "settings.confirm_quit_terminal",
        "Confirm quit with running terminal",
    ),
    (
        "settings.confirm_quit_terminal_desc",
        "Ask before quitting while a terminal is still running",
    ),
    ("github.title", "GitHub"),
    ("github.desc", "Connect your GitHub account"),
    ("github.login", "Sign in with GitHub"),
    ("github.waiting_short", "Waiting for approval…"),
    ("github.checking", "Checking…"),
    ("github.account_tip", "GitHub account: {login}"),
    ("github.logout", "Sign out"),
    (
        "github.waiting",
        "Enter code {code} in your browser to authorize",
    ),
    ("github.open_browser", "Open browser"),
    ("github.cancel", "Cancel"),
    ("github.login_failed", "GitHub sign-in failed: {error}"),
    ("github.expired", "The code expired. Please try again"),
    ("github.denied", "GitHub sign-in was cancelled"),
    ("github.logged_in", "Signed in to GitHub: {login}"),
    ("github.need_login", "Sign in to GitHub first"),
    ("github.close", "Close"),
    (
        "github.code_desc",
        "Enter this code in your browser to authorize",
    ),
    ("github.copied", "Copied"),
    ("github.show_code", "Show code"),
    ("github.retry", "Try again"),
    ("github.gist_title", "Share as Gist"),
    (
        "github.gist_desc",
        "Create a Gist from the current tab (or selection) and copy its URL",
    ),
    ("github.gist_public", "Create public Gist"),
    ("github.gist_secret", "Create secret Gist"),
    ("github.gist_creating", "Creating Gist…"),
    ("github.gist_created", "Gist created, URL copied: {url}"),
    ("github.gist_failed", "Could not create Gist: {error}"),
    ("github.gist_empty", "Nothing to share"),
    ("github.gist_no_tab", "Diff tabs cannot be shared as a Gist"),
    ("github.issues_title", "Issues / PRs"),
    ("github.issues_repo", "Issues / PRs — {repo}"),
    ("github.issues_empty", "No open issues or PRs"),
    (
        "github.issues_failed",
        "Could not fetch issues / PRs: {error}",
    ),
    ("github.no_repo", "Open a file inside a repository first"),
    ("github.issue", "Issue"),
    ("github.pr", "PR"),
    ("github.pr_draft", "PR (Draft)"),
    ("branch.title", "Switch / Create Branch"),
    ("branch.switch", "Branch switch"),
    ("branch.switch_tip", "Switch or create a branch"),
    ("branch.remote", "Remote branches"),
    ("branch.current", "Current"),
    (
        "branch.detached",
        "Detached HEAD ({hash}) — pick a branch to switch",
    ),
    ("branch.empty", "No branches"),
    ("branch.new_placeholder", "New branch name"),
    ("branch.create", "Create and switch"),
    ("branch.name_required", "Enter a branch name"),
    (
        "branch.save_first",
        "There are unsaved tabs. Save them before switching",
    ),
    ("branch.not_a_repo", "Open a file inside a Git repository"),
    ("branch.list_failed", "Could not list branches: {error}"),
    ("cmd.stash_create", "Git: Stash Changes"),
    ("cmd.split_editor_right", "Split Editor Right"),
    ("cmd.focus_left_pane", "Focus Left Pane"),
    ("cmd.focus_right_pane", "Focus Right Pane"),
    ("cmd.move_tab_to_other_pane", "Move Tab to Other Pane"),
    ("cmd.close_split", "Close Split"),
    ("tab.open_in_right_pane", "Open in Right Pane (Split)"),
    ("tab.move_to_other_pane", "Move to Other Pane"),
    ("tab.close", "Close Tab"),
    ("stash.title", "Stashes"),
    ("stash.create", "Stash changes"),
    ("stash.create_tip", "Stash your changes"),
    ("stash.message_placeholder", "Message (optional)"),
    ("stash.include_untracked", "Include untracked files"),
    ("stash.create_submit", "Stash"),
    ("stash.empty", "No stashes"),
    ("stash.apply", "Apply"),
    ("stash.apply_tip", "Apply to working tree (stash is kept)"),
    ("stash.pop", "Pop"),
    (
        "stash.pop_tip",
        "Apply and drop the stash (kept on conflict)",
    ),
    ("stash.drop_tip", "Drop stash"),
    (
        "stash.drop_confirm",
        "Drop {reference}? This cannot be undone",
    ),
    (
        "stash.save_first_create",
        "There are unsaved tabs. Save them before stashing",
    ),
    (
        "stash.save_first_apply",
        "There are unsaved tabs. Save them before applying",
    ),
    ("stash.list_failed", "Could not list stashes: {error}"),
    ("stash.op_create", "Stash create"),
    ("stash.op_apply", "Stash apply"),
    ("stash.op_drop", "Stash drop"),
    ("cmd.github_gist", "GitHub: Share as Gist"),
    ("cmd.github_issues", "GitHub: Issues / PRs"),
    ("update.button", "Update"),
    ("update.available_tip", "Version {version} is available"),
    ("update.title", "Update"),
    (
        "update.available_body",
        "Version {version} is available (current {current})",
    ),
    ("update.release_notes", "Release notes"),
    ("update.update_now", "Update now"),
    ("update.later", "Later"),
    ("update.open_release", "Open release page"),
    ("update.downloading", "Downloading… {percent}%"),
    ("update.download_failed", "Download failed: {error}"),
    ("update.check_failed", "Update check failed: {error}"),
    ("update.up_to_date", "You're up to date ({version})"),
    ("update.checking", "Checking for updates…"),
    (
        "update.no_asset",
        "No installer found. Please download from the release page",
    ),
    (
        "update.save_first",
        "There are unsaved tabs. Save them before updating",
    ),
    (
        "update.zip_downloaded",
        "Downloaded the zip. Extract it over the current install: {path}",
    ),
    ("update.settings_check", "Check for updates on startup"),
    (
        "update.settings_check_desc",
        "Check GitHub Releases for a new version and show an update button in the top bar",
    ),
    ("update.check_now", "Check now"),
    ("update.current_version", "Current version: {version}"),
    ("update.changelog_tab", "Changelog {version}"),
    (
        "update.installer_starting",
        "Starting the installer. SagamiCode will close…",
    ),
    ("cmd.check_updates", "Check for updates"),
    ("update.settings_auto", "Update automatically"),
    (
        "update.settings_auto_desc",
        "When a new version is found, download it and run the MSI installer automatically (Windows only). It will not quit while there are unsaved tabs or running terminals; it runs once it is safe",
    ),
    (
        "update.auto_deferred",
        "The update is ready. It will install automatically once there are no unsaved tabs or running terminals",
    ),
    ("update.changelog_heading", "Changelog"),
    (
        "update.changelog_subtitle",
        "What's new in SagamiCode {version}",
    ),
    ("settings.file_assoc", "File associations"),
    (
        "settings.file_assoc_desc",
        "Add SagamiCode to the “Open with” list for text files (.txt / .md / .rs, etc.) on Windows. This does not change your default app",
    ),
    ("settings.file_assoc_type_name", "Text file"),
    (
        "settings.file_assoc_app_desc",
        "Git-aware notepad / lightweight code editor",
    ),
    (
        "settings.default_apps_open",
        "Open Windows default apps settings",
    ),
    (
        "settings.default_apps_open_tip",
        "Change the default app in Windows Settings",
    ),
    (
        "msg.file_assoc_on",
        "File associations registered. SagamiCode now appears under “Open with”",
    ),
    ("msg.file_assoc_off", "File associations removed"),
    (
        "msg.file_assoc_failed",
        "Could not change file associations: {error}",
    ),
    ("find.next", "Next"),
    ("find.next_tip", "Next Match (Enter)"),
    ("find.previous", "Previous"),
    ("find.previous_tip", "Previous Match (Shift+Enter)"),
    ("find.case_sensitive", "Match Case"),
    ("find.close_tip", "Close Find Bar (Esc)"),
    (
        "find.replace_next_tip",
        "Replace Current Match and Find Next",
    ),
    ("find.replace_all", "Replace All"),
    ("find.replace_all_tip", "Replace All Matches"),
    ("find.options", "Search Options"),
    ("find.whole_word", "Match Whole Word"),
    ("find.regex", "Use Regular Expression"),
    ("find.show_replace", "Show Replace"),
    ("find.hide_replace", "Hide Replace"),
    ("find.invalid_regex", "Invalid regex"),
    ("find.regex_error", "Invalid regex: {error}"),
    ("status.untracked", " (untracked)"),
    (
        "status.source_control_tip",
        "Open/Close Source Control Panel (Ctrl+Shift+G)",
    ),
    ("status.line_col", "Ln {line}, Col {col}"),
    ("status.char_count", "{count} characters"),
    ("status.long_line_limited", "Long line: display limited"),
    (
        "msg.settings_save_failed",
        "Could not save settings: {error}",
    ),
    (
        "msg.markdown_preview_md_only",
        "Markdown preview is available for .md files",
    ),
    (
        "msg.comment_unknown",
        "No comment syntax known for this extension",
    ),
    ("msg.autosaved", "Auto-saved ({count} files)"),
    ("msg.opened", "Opened: {path}"),
    ("msg.loading_path", "Loading…: {path}"),
    ("msg.open_failed", "Could not open: {path} ({error})"),
    (
        "msg.loading_wait_save",
        "Still loading. Please save after it finishes",
    ),
    ("msg.save_failed", "Could not save: {error}"),
    ("msg.saved", "Saved: {path}"),
    ("msg.saved_with_message", "Saved: {path} / {message}"),
    (
        "msg.saved_commit_failed",
        "Saved (git commit failed: {error})",
    ),
    (
        "msg.file_deleted",
        "File was deleted: {path} (saving will recreate it)",
    ),
    ("msg.reload_failed", "Could not reload: {path} ({error})"),
    ("msg.external_reloaded", "Reloaded external changes: {path}"),
    (
        "msg.keep_own_changes",
        "Keeping your changes (saving will overwrite)",
    ),
    ("msg.syntax_highlight_state", "Syntax highlighting: {state}"),
    ("msg.animations_state", "Animations: {state}"),
    ("msg.minimap_state", "Minimap: {state}"),
    ("msg.indent_guides_state", "Indent guides: {state}"),
    ("msg.found_line", "Found: line {line}"),
    ("msg.not_found", "Not found: {query}"),
    ("msg.replaced_count", "Replaced {count} occurrences"),
    (
        "msg.open_file_for_history",
        "Open a file to view its history",
    ),
    ("msg.fetching_history", "Fetching history…"),
    ("msg.no_commit_history", "No commit history"),
    ("msg.history_failed", "Could not fetch history: {error}"),
    ("msg.open_file_for_preview", "Open a file to preview it"),
    ("msg.fetching_old_version", "Fetching old version…"),
    (
        "msg.old_version_failed",
        "Could not fetch old version: {error}",
    ),
    (
        "msg.restored_version",
        "Restored to version {version} (unsaved)",
    ),
    ("msg.open_file_first", "Open a file first"),
    ("msg.running", "{label} running…"),
    ("msg.done", "Done"),
    ("msg.label_done", "{label} done"),
    ("msg.label_failed", "{label} failed: {error}"),
    ("msg.unknown_error", "Unknown error"),
    ("msg.enter_commit_message", "Enter a commit message"),
    ("msg.no_changes_to_commit", "No changes to commit"),
    (
        "msg.committed_push_failed",
        "{committed} (push failed: {error})",
    ),
    ("msg.committed_synced", "{committed} / Sync: {synced}"),
    (
        "msg.committed_sync_failed",
        "{committed} (sync failed: {error})",
    ),
    ("msg.stage", "Stage"),
    ("msg.unstage", "Unstage"),
    ("msg.discard_changes", "Discard Changes"),
    ("msg.fetching_diff", "Fetching diff…"),
    ("msg.diff_title", "Diff: {path}"),
    ("msg.no_diff", "(No differences)"),
    ("msg.diff_failed", "Could not fetch diff: {error}"),
    (
        "msg.file_missing_deleted",
        "File not found (deleted): {path}",
    ),
    ("msg.session_restored", "Restored previous tabs"),
    ("msg.recovered_note", "Recovered Note"),
    ("msg.recovered_notes", "Recovered {count} unsaved notes"),
    ("dialog.unsaved_title", "Unsaved Changes"),
    (
        "dialog.unsaved_close",
        "“{title}” has unsaved changes. Save them?",
    ),
    (
        "dialog.unsaved_quit",
        "There are unsaved changes. Save all and exit?",
    ),
    ("dialog.quit_terminal_title", "Terminal Still Running"),
    (
        "dialog.quit_terminal_body",
        "A terminal is still running. Exiting will terminate its process. Exit anyway?",
    ),
    (
        "dialog.quit_terminal_note",
        "The running terminal will also be terminated.",
    ),
    ("dialog.dont_show_again", "Don't show again"),
    ("dialog.save", "Save"),
    (
        "dialog.choose_save_location_close",
        "Choose a save location before closing",
    ),
    (
        "dialog.untitled_choose_location",
        "Some tabs have no name. Choose a save location",
    ),
    ("dialog.dont_save", "Don't Save"),
    ("dialog.recovery_title", "Recover Unsaved Notes"),
    (
        "dialog.recovery_body",
        "Unsaved notes from last time remain. Recover them?",
    ),
    ("dialog.recover", "Recover"),
    ("dialog.discard", "Discard"),
    ("dialog.recent_opened", "Recently Opened Files"),
    ("dialog.none_yet", "(None yet)"),
    (
        "dialog.file_history_hint",
        "File History (click to preview)",
    ),
    ("dialog.close_history_panel", "Close History Panel"),
    ("dialog.restore_this_version", "Restore This Version"),
    ("dialog.close_preview", "Close Preview"),
    (
        "dialog.discard_confirm",
        "Discard changes to “{path}”? This cannot be undone.",
    ),
    (
        "dialog.diff_truncated",
        "…showing first {shown} of {total} lines",
    ),
    ("dialog.external_changed_title", "Changed Externally"),
    (
        "dialog.external_changed_body",
        "“{title}” was changed by another app or git pull, and you have unsaved changes. What would you like to do?",
    ),
    ("dialog.reload", "Reload"),
    ("dialog.keep_mine", "Keep My Changes"),
    ("settings.general", "General"),
    ("settings.git", "Git Integration"),
    ("settings.about", "About"),
    ("settings.appearance", "Appearance"),
    ("settings.editor", "Editor"),
    ("settings.terminal", "Terminal"),
    (
        "settings.appearance_tip",
        "Theme, accent color and animation settings",
    ),
    ("settings.editor_tip", "Font, word wrap, minimap and more"),
    ("settings.github_tip", "GitHub sign-in settings"),
    ("settings.terminal_tip", "Terminal shell settings"),
    ("settings.update_tip", "Update check settings"),
    ("settings.search_placeholder", "Search settings…"),
    ("settings.search_no_results", "No settings match “{query}”"),
    ("settings.general_tip", "Language, saving, session and more"),
    ("settings.git_tip", "Auto-commit and related settings"),
    ("settings.about_tip", "App information"),
    ("settings.set_to", "Set to {label}"),
    ("settings.language", "Language"),
    (
        "settings.language_desc",
        "UI display language (applies immediately)",
    ),
    ("settings.language_system", "Follow System"),
    (
        "settings.dark_theme_desc",
        "Off for light theme (Windows 11 Fluent style)",
    ),
    ("settings.accent_color", "Accent Color"),
    (
        "settings.accent_color_desc",
        "Color for buttons, selection, cursor, and more (applies immediately)",
    ),
    ("settings.accent_blue", "Blue"),
    ("settings.accent_green", "Green"),
    ("settings.accent_purple", "Purple"),
    ("settings.accent_pink", "Pink"),
    ("settings.accent_orange", "Orange"),
    ("settings.accent_teal", "Teal"),
    ("settings.accent_custom", "Custom"),
    (
        "settings.accent_custom_hint",
        "Enter in #RRGGBB format and press Enter (lightness is adjusted automatically)",
    ),
    ("settings.accent_apply", "Apply"),
    (
        "settings.accent_invalid",
        "Enter a color in #RRGGBB format (e.g. #7c3aed)",
    ),
    ("settings.font_size", "Font Size"),
    ("settings.font_size_desc", "Editor text size"),
    (
        "settings.line_numbers_desc",
        "Show line numbers on the left",
    ),
    (
        "settings.syntax_highlight_desc",
        "Color keywords, strings, comments, etc. in code and config files",
    ),
    (
        "settings.animations_desc",
        "Smooth motion when opening/closing panels, menus, and dialogs",
    ),
    (
        "settings.minimap_desc",
        "Show a scaled-down overview of the whole file at the right edge of the editor (click/drag to scroll)",
    ),
    (
        "settings.indent_guides_desc",
        "Show vertical lines at each indent level (the cursor line's block is highlighted)",
    ),
    (
        "settings.word_wrap_desc",
        "Wrap long lines at the editor width (off for horizontal scrolling)",
    ),
    ("settings.restore_session", "Restore Previous Tabs"),
    (
        "settings.restore_session_desc",
        "Restore previously open files, untitled notes, and cursor positions at startup",
    ),
    ("settings.autosave", "Auto Save"),
    (
        "settings.autosave_desc",
        "Periodically save tabs that have a file (no git commit)",
    ),
    ("settings.autosave_interval", "Auto Save Interval"),
    ("settings.seconds", "Seconds"),
    ("settings.autosave_interval_desc", "How often to auto-save"),
    ("settings.seconds_30", "30 sec"),
    ("settings.seconds_60", "60 sec"),
    ("settings.minutes_5", "5 min"),
    ("settings.save_encoding", "Save Encoding"),
    (
        "settings.save_encoding_desc",
        "Applies to new files and the current tab (opened files keep their detected encoding)",
    ),
    ("settings.git_auto_commit", "Auto-commit on Save"),
    (
        "settings.git_auto_commit_desc",
        "When manually saving a file in a git repository, commit just that file",
    ),
    ("settings.git_about_title", "About Git Integration"),
    (
        "settings.git_about_body",
        "For files in a repository, the status bar shows the branch and change state, and the left edge shows the diff against the last commit (green = added, yellow = changed, red = deleted). From the Source Control panel, opened with the branch icon on the left (or the View menu, Ctrl+Shift+G), you can stage, commit, sync (pull / push), view diffs of changed files, and browse the commit graph. “File History” lets you preview and restore old versions. Authentication is left to git's credential helper. Without git installed, it works as a plain notepad.",
    ),
    (
        "settings.about_body",
        "A git-integrated notepad. Built with Rust + GPUI. Icons are Google Material Symbols (Apache-2.0).",
    ),
    ("settings.close_tip", "Close Settings"),
    ("scm.updating", "Updating…"),
    (
        "scm.open_file_hint",
        "Open a file to see the repository it belongs to.",
    ),
    (
        "scm.no_repository",
        "No repository. This file is outside a git repository.",
    ),
    (
        "scm.commit_placeholder",
        "Message (Ctrl+Enter to commit to \"{branch}\")",
    ),
    (
        "scm.commit_staged_tip",
        "Commit staged changes (Ctrl+Enter)",
    ),
    ("scm.running", "Running…"),
    ("scm.commit_push_sync_tip", "Commit and Push / Sync"),
    ("scm.commit_and_push", "Commit and Push"),
    ("scm.commit_and_sync", "Commit and Sync"),
    ("scm.staged_changes", "Staged Changes"),
    ("scm.changes", "Changes"),
    ("scm.no_changes", "No changes"),
    ("scm.history_graph", "History Graph"),
    ("scm.sync_tip", "Sync (pull, then push)"),
    ("scm.pull_tip", "Pull (fetch remote changes)"),
    ("scm.push_tip", "Push (send commits to remote)"),
    ("scm.open_file_tip", "Open File"),
    ("diff.tab_title", "{name} (Diff)"),
    ("diff.tab_title_staged", "{name} (Staged Diff)"),
    ("diff.readonly", "Read-only"),
    ("diff.open_file", "Open File"),
    ("image.fit", "Fit"),
    ("image.fit_tip", "Fit to window"),
    ("image.actual_tip", "Actual size (100%)"),
    ("image.zoom_in_tip", "Zoom in"),
    ("image.zoom_out_tip", "Zoom out"),
    ("image.readonly", "Read-only"),
    (
        "msg.image_invalid",
        "Cannot open as an image (format mismatch or corrupt): {path}",
    ),
    (
        "msg.image_dimensions_too_large",
        "Image dimensions are too large to open: {path}",
    ),
    ("msg.image_readonly", "Image preview is read-only"),
    (
        "dialog_filter.image_files",
        "Image Files (*.png; *.jpg; *.jpeg; *.gif; *.webp; *.bmp; *.svg; *.ico)",
    ),
    (
        "dialog_filter.text_and_image_files",
        "Text / Image Files (*.txt; *.md; *.log; *.csv; *.json; *.toml; *.rs; *.py; *.ini; *.xml; *.html; *.css; *.js; *.ts; *.png; *.jpg; *.jpeg; *.gif; *.webp; *.bmp; *.svg; *.ico)",
    ),
    ("scm.discard_change", "Discard Change"),
    ("scm.unstage_change", "Unstage Change"),
    ("scm.stage_change", "Stage Change"),
    (
        "scm.preview_commit_tip",
        "Preview the current file at this commit",
    ),
    (
        "scm.preview_version",
        "Preview Current File at This Version",
    ),
    ("explorer.new_file_name", "New File Name"),
    ("explorer.new_folder_name", "New Folder Name"),
    ("explorer.new_name", "New Name"),
    ("explorer.root_changed", "Changed the explorer root"),
    ("explorer.invalid_name", "Invalid name"),
    ("explorer.create_failed", "Could not create: {error}"),
    ("explorer.folder_created", "Created folder: {name}"),
    ("explorer.renamed", "Renamed to: {name}"),
    ("explorer.rename_failed", "Could not rename: {error}"),
    ("explorer.deleted", "Deleted: {name}"),
    ("explorer.delete_failed", "Could not delete: {error}"),
    ("explorer.new_file_at_root", "New File at Root"),
    ("explorer.new_folder_at_root", "New Folder at Root"),
    ("explorer.open_another_folder", "Open Another Folder"),
    ("explorer.collapse_all", "Collapse All Folders"),
    ("common.new_project", "New Project"),
    ("project.title", "Create New Project"),
    ("project.name", "Project name"),
    ("project.name_placeholder", "my-project"),
    ("project.location", "Location"),
    ("project.choose_location", "Choose"),
    ("project.target_path", "Will be created at: {path}"),
    ("project.template", "Template"),
    ("project.language", "Language"),
    ("project.git_create", "Also create a Git repository"),
    (
        "project.git_create_desc",
        "Runs git init and creates a language-specific .gitignore and README.md",
    ),
    ("project.template_empty", "Empty Folder"),
    ("project.template_empty_desc", "Create just a folder"),
    ("project.template_rust", "Rust"),
    (
        "project.template_rust_desc",
        "Create Cargo.toml and src/main.rs",
    ),
    ("project.template_git", "Git Repository"),
    (
        "project.template_git_desc",
        "Run git init and create README.md and .gitignore",
    ),
    ("project.template_rust_git", "Rust + Git"),
    (
        "project.template_rust_git_desc",
        "Create a Rust project and run git init",
    ),
    ("project.create", "Create"),
    ("project.creating", "Creating…"),
    ("project.created", "Created project: {name}"),
    (
        "project.error_invalid_name",
        "Invalid project name (empty or contains characters that cannot be used)",
    ),
    (
        "project.error_parent_missing",
        "The destination folder does not exist. Choose another location",
    ),
    (
        "project.error_exists_not_empty",
        "A folder with that name already exists and is not empty. It will not be overwritten",
    ),
    (
        "project.error_exists_file",
        "A file with that name already exists",
    ),
    (
        "project.error_create_failed",
        "Could not create project: {error}",
    ),
    (
        "project.git_init_failed",
        "Project created, but git init failed: {error}",
    ),
    (
        "explorer.open_folder_hint",
        "Open a folder to show the file tree.",
    ),
    ("explorer.truncated", "Showing only the first {count} items"),
    (
        "explorer.input_hint",
        "{label} (Enter to confirm, Esc to cancel)",
    ),
    ("explorer.new_file", "New File"),
    ("explorer.new_folder", "New Folder"),
    ("explorer.make_root", "Make This Folder the Root"),
    ("explorer.reveal", "Show in Explorer"),
    ("explorer.rename", "Rename"),
    ("explorer.delete_folder_q", "Delete Folder?"),
    ("explorer.delete_file_q", "Delete File?"),
    (
        "explorer.delete_confirm",
        "“{name}” will be permanently deleted. This cannot be undone.",
    ),
    (
        "dialog_filter.text_files",
        "Text Files (*.txt; *.md; *.log; *.csv; *.json; *.toml; *.rs; *.py; *.ini; *.xml; *.html; *.css; *.js; *.ts)",
    ),
    ("dialog_filter.all_files", "All Files (*.*)"),
    ("dialog_filter.open_text", "Open Text File"),
    ("dialog_filter.text_txt", "Text Files (*.txt)"),
    ("preview.empty_document", "(Empty document)"),
    ("preview.image", "Image: {alt}"),
    ("preview.link_not_found", "Link target not found: {url}"),
    ("preview.alert_note", "Note"),
    ("preview.alert_tip", "Tip"),
    ("preview.alert_important", "Important"),
    ("preview.alert_warning", "Warning"),
    ("preview.alert_caution", "Caution"),
    ("gitmsg.not_a_repository", "Not inside a Git repository"),
    ("gitmsg.no_changes", "No changes"),
    ("gitmsg.committed_hash", "Committed: {hash}"),
    ("gitmsg.committed", "Committed"),
    (
        "gitmsg.file_not_in_commit",
        "The file does not exist in the specified commit",
    ),
    ("gitmsg.binary_cannot_show", "Cannot display a binary file"),
    (
        "gitmsg.not_utf8_cannot_show",
        "Cannot display because it is not UTF-8 text",
    ),
    ("gitmsg.push_done", "Push complete"),
    ("gitmsg.pull_done", "Pull complete"),
    ("gitmsg.branch_switched", "Switched to branch: {name}"),
    ("gitmsg.branch_created", "Created branch: {name}"),
    (
        "gitmsg.branch_exists",
        "A branch with that name already exists: {name}",
    ),
    ("gitmsg.branch_invalid", "Invalid branch name: {name}"),
    (
        "gitmsg.branch_conflict",
        "Cannot switch because working tree changes conflict. Commit or stash them and retry: {detail}",
    ),
    (
        "gitmsg.branch_switch_failed",
        "Could not switch branch: {detail}",
    ),
    (
        "gitmsg.branch_list_failed",
        "Could not list branches: {detail}",
    ),
    ("gitmsg.stash_created", "Stashed your changes"),
    (
        "gitmsg.stash_created_message",
        "Stashed your changes: {message}",
    ),
    ("gitmsg.stash_applied", "Applied stash: {reference}"),
    (
        "gitmsg.stash_popped",
        "Applied and dropped stash: {reference}",
    ),
    ("gitmsg.stash_dropped", "Dropped stash: {reference}"),
    ("gitmsg.stash_no_changes", "No changes to stash"),
    (
        "gitmsg.stash_no_changes_hint",
        "No changes to stash (if only untracked files changed, enable “Include untracked files”)",
    ),
    (
        "gitmsg.stash_invalid_reference",
        "Invalid stash reference: {reference}",
    ),
    (
        "gitmsg.stash_not_found",
        "Stash not found (it may already have been dropped or applied): {reference}",
    ),
    (
        "gitmsg.stash_stale",
        "The stash list is out of date ({reference} has changed). Refresh the list and try again",
    ),
    (
        "gitmsg.stash_unborn_create",
        "Cannot create a stash before the first commit",
    ),
    (
        "gitmsg.stash_unborn_apply",
        "Cannot apply a stash before the first commit",
    ),
    (
        "gitmsg.stash_message_invalid",
        "The stash message is too long or contains line breaks / control characters",
    ),
    (
        "gitmsg.stash_operation_in_progress",
        "Cannot operate on stashes while {op} is in progress (finish or abort it first)",
    ),
    (
        "gitmsg.stash_unmerged",
        "Cannot operate on stashes while there are unresolved conflicts (resolve them first)",
    ),
    (
        "gitmsg.stash_conflict",
        "Could not apply the stash because of conflicts. Resolve the files with conflict markers ({reference} was not dropped and is still there)",
    ),
    (
        "gitmsg.stash_worktree_conflict",
        "Could not apply the stash because it conflicts with working tree changes (both your changes and the stash are untouched. Commit or stash your changes and try again)",
    ),
    (
        "gitmsg.stash_untracked_exists",
        "Could not restore untracked files from the stash because they already exist (existing files were not overwritten and the stash is kept. Tracked changes may already have been applied)",
    ),
    (
        "gitmsg.stash_apply_failed",
        "Could not apply the stash (the stash is kept)",
    ),
    ("gitmsg.stash_create_failed", "Could not create the stash"),
    ("gitmsg.stash_drop_failed", "Could not drop the stash"),
    (
        "gitmsg.stash_list_failed",
        "Could not list stashes: {detail}",
    ),
    ("gitmsg.staged", "Staged: {path}"),
    ("gitmsg.unstaged", "Unstaged: {path}"),
    (
        "gitmsg.conflict_cannot_discard",
        "Cannot discard while conflicted: {path}",
    ),
    ("gitmsg.deleted_untracked", "Deleted untracked file: {path}"),
    ("gitmsg.discarded", "Discarded changes: {path}"),
    (
        "gitmsg.cannot_discard_directory",
        "Cannot discard a directory: {path}",
    ),
    (
        "gitmsg.no_discardable_changes",
        "No changes to discard: {path}",
    ),
    ("gitmsg.empty_commit_message", "Commit message is empty"),
    (
        "gitmsg.resolve_conflicts_first",
        "Resolve conflicts before committing",
    ),
    ("gitmsg.pull_failed", "Pull failed"),
    ("gitmsg.pull_failed_detail", "Pull failed: {detail}"),
    ("gitmsg.push_failed_detail", "Push failed: {detail}"),
    ("gitmsg.read_failed", "Could not read the file: {error}"),
    ("gitmsg.binary_diff", "Cannot show diff for a binary file"),
    ("gitmsg.specify_file", "Please specify a file"),
    ("gitmsg.command_failed", "git {command} failed: {detail}"),
    (
        "gitmsg.command_failed_code",
        "git {command} failed: {detail} (exit code {code})",
    ),
    (
        "gitmsg.command_timeout",
        "git {command} timed out ({seconds}s)",
    ),
    ("gitmsg.exit_code", "exit code {code}"),
    (
        "gitmsg.discarded_worktree",
        "Discarded worktree changes (staged changes kept): {path}",
    ),
    (
        "gitmsg.discarded_staged",
        "Discarded staged changes (worktree kept): {path}",
    ),
    (
        "gitmsg.deleted_recreated",
        "Deleted the recreated file (staged changes kept): {path}",
    ),
    (
        "gitmsg.no_worktree_changes",
        "No worktree changes to discard: {path}",
    ),
    ("gitmsg.no_staged_changes", "No staged changes: {path}"),
    (
        "dialog.reload_unsaved_body",
        "“{title}” has unsaved changes. Reloading will discard them. Reload anyway?",
    ),
    ("dialog.commit_all_title", "Commit all changes"),
    (
        "dialog.commit_all_body",
        "Nothing is staged. Stage and commit all changes ({count}), including untracked files and deletions?",
    ),
    ("dialog.commit_all", "Commit all"),
    (
        "scm.commit_all_tip",
        "Nothing is staged, so this commits all changes including untracked files and deletions (asks first)",
    ),
    (
        "dialog.discard_untracked",
        "“{path}” is untracked. Discarding deletes the file itself and cannot be undone. Delete it?",
    ),
    (
        "dialog.discard_staged_new",
        "“{path}” is a newly staged file. Discarding removes it from the index and deletes the file itself. This cannot be undone.",
    ),
    (
        "dialog.discard_tracked",
        "Restore both staged and unstaged changes to “{path}” to HEAD. This cannot be undone.",
    ),
    (
        "dialog.discard_worktree",
        "Discard only the unstaged changes to “{path}” (staged changes are kept). This cannot be undone.",
    ),
    (
        "msg.external_changed_save_blocked",
        "Save cancelled because the file changed externally: {path}",
    ),
    (
        "msg.encoding_lossy_blocked",
        "Save cancelled because some characters cannot be represented in {encoding}. Change the encoding to UTF-8.",
    ),
    (
        "msg.binary_refused",
        "Binary or UTF-16 files cannot be opened (to avoid corrupting them): {path}",
    ),
    (
        "msg.file_too_large",
        "File is too large to open (limit {limit} MB): {path}",
    ),
    ("msg.dialog_failed", "Could not open the file dialog"),
    ("msg.already_open", "Already open: {path}"),
    (
        "msg.another_instance",
        "Another SagamiCode instance may be running. Take care not to overwrite its session.",
    ),
    (
        "msg.reload_blocked_dirty",
        "Reload cancelled because there are unsaved changes",
    ),
    (
        "msg.save_as_other_tab",
        "Save cancelled because the destination is open in another tab: {path}",
    ),
    (
        "explorer.deleted_dirty_tabs",
        "Deleted. {count} unsaved tab(s) keep their contents (saving recreates the file)",
    ),
    (
        "explorer.delete_confirm_dirty",
        "Permanently delete “{name}”. {count} unsaved tab(s) keep their contents, but the file cannot be recovered.",
    ),
    (
        "explorer.truncated_rows",
        "Only part of the tree is shown due to the row limit",
    ),
    ("preview.anchor_not_found", "Heading not found: {url}"),
    (
        "project.error_path_too_long",
        "The project name or destination path is too long",
    ),
    ("msg.encoding_changed_dirty", "Encoding changed (unsaved)"),
    (
        "msg.session_write_failed",
        "Could not save the session: {error}",
    ),
    ("setup.title", "Setup"),
    ("setup.welcome_title", "Welcome to SagamiCode"),
    (
        "setup.welcome_desc",
        "A git-integrated notepad / lightweight code editor. First, choose your display language (you can change it later in Settings).",
    ),
    ("setup.step_of", "{current} / {total}"),
    ("setup.back", "Back"),
    ("setup.next", "Next"),
    ("setup.skip", "Skip"),
    ("setup.finish", "Get started"),
    ("setup.appearance_title", "Appearance"),
    (
        "setup.appearance_desc",
        "Choose a theme, accent color, and the editor font size.",
    ),
    ("setup.theme_light", "Light"),
    ("setup.theme_dark", "Dark"),
    ("setup.font_preview", "The quick brown fox 0123"),
    ("setup.editor_title", "Editor"),
    (
        "setup.editor_desc",
        "Turn these on or off to your liking (you can change them later in Settings).",
    ),
    (
        "setup.github_desc",
        "Connecting enables your avatar, pull / push authentication, Gist sharing, and Issue / PR lists. Optional — feel free to skip.",
    ),
    (
        "setup.file_assoc_note",
        "Optional. Turning this on adds SagamiCode to the \"Open with\" choices for text files (your default app is not changed).",
    ),
    ("setup.done_title", "You're all set"),
    (
        "setup.done_desc",
        "You can change these settings any time in Settings, where you can also run this setup again.",
    ),
    ("setup.reopen", "Run setup again"),
    (
        "setup.reopen_desc",
        "Show the first-run setup (language, theme, GitHub, and more) again",
    ),
    ("setup.close_tip", "Close setup (treated as completed)"),
];

const ZH_CN: Table = &[
    ("menu.file", "文件"),
    ("menu.edit", "编辑"),
    ("menu.view", "查看"),
    ("common.new_tab", "新建标签页"),
    ("common.open", "打开"),
    ("common.save", "保存"),
    ("common.save_as", "另存为"),
    ("common.recent_files", "最近使用的文件"),
    ("common.quit", "退出"),
    ("common.undo", "撤销"),
    ("common.redo", "重做"),
    ("common.cut", "剪切"),
    ("common.copy", "复制"),
    ("common.paste", "粘贴"),
    ("common.delete", "删除"),
    ("common.select_all", "全选"),
    ("common.find", "查找"),
    ("common.replace", "替换"),
    ("common.settings", "设置"),
    ("common.cancel", "取消"),
    ("common.close", "关闭"),
    ("error.failed", "{label}失败"),
    ("error.copied", "已复制"),
    ("error.more", "还有 {count} 个错误"),
    ("error.auto_commit_failed", "自动提交失败"),
    ("error.history_failed", "无法获取历史记录"),
    ("error.old_version_failed", "无法获取旧版本"),
    ("error.diff_failed", "无法获取差异"),
    ("error.gist_failed", "无法创建 Gist"),
    ("error.scm_failed", "无法获取 git 状态"),
    ("error.committed_push_failed", "{committed}（推送失败）"),
    ("error.committed_sync_failed", "{committed}（同步失败）"),
    ("common.explorer", "资源管理器"),
    ("common.source_control", "源代码管理"),
    ("common.file_history", "文件历史记录"),
    ("common.command_palette", "命令面板"),
    ("common.file_search", "文件搜索"),
    ("common.line_numbers", "行号"),
    ("common.word_wrap", "自动换行"),
    ("common.syntax_highlight", "语法高亮"),
    ("common.animations", "动画"),
    ("common.minimap", "缩略图"),
    ("common.indent_guides", "缩进参考线"),
    ("common.dark_theme", "深色主题"),
    ("common.commit", "提交"),
    ("common.sync", "同步"),
    ("common.loading", "加载中…"),
    ("common.refresh", "刷新"),
    ("common.open_file", "打开文件"),
    ("common.open_folder", "打开文件夹"),
    ("common.untitled", "无标题 {number}"),
    ("edit.duplicate_lines", "复制行"),
    ("edit.move_line_up", "上移行"),
    ("edit.move_line_down", "下移行"),
    ("edit.toggle_comment", "切换注释"),
    ("edit.delete_lines", "删除行"),
    ("edit.insert_line_below", "在下方插入行"),
    ("edit.insert_line_above", "在上方插入行"),
    ("view.zoom_in", "放大"),
    ("view.zoom_out", "缩小"),
    ("view.zoom_reset_menu", "重置缩放"),
    ("view.source_control_panel", "源代码管理面板"),
    ("view.markdown_edit", "Markdown：编辑"),
    ("view.markdown_preview", "Markdown：预览"),
    ("view.markdown_split", "Markdown：分屏显示"),
    ("cmd.close_tab", "关闭标签页"),
    ("cmd.next_tab", "下一个标签页"),
    ("cmd.reload_file", "重新加载文件"),
    ("cmd.toggle_line_numbers", "切换行号显示"),
    ("cmd.toggle_word_wrap", "切换自动换行"),
    ("cmd.toggle_highlight", "切换语法高亮"),
    ("cmd.toggle_animations", "切换动画"),
    ("cmd.toggle_minimap", "切换缩略图"),
    ("cmd.toggle_indent_guides", "切换缩进参考线"),
    ("cmd.zoom_reset", "重置缩放"),
    ("cmd.toggle_dark", "切换深色/浅色主题"),
    ("cmd.file_explorer", "文件资源管理器"),
    ("cmd.git_pull", "Git：拉取"),
    ("cmd.branch_switch", "Git：切换 / 创建分支"),
    ("cmd.git_push", "Git：推送"),
    ("cmd.git_sync", "Git：同步（拉取＋推送）"),
    ("cmd.language_system", "语言：跟随系统"),
    ("cmd.language_ja", "语言：日本語"),
    ("cmd.language_en", "语言：English"),
    ("cmd.language_zh", "语言：简体中文"),
    ("cmd.language_ko", "语言：한국어"),
    ("palette.scanning_files", "正在扫描文件…"),
    ("palette.no_commands", "没有匹配的命令"),
    ("palette.no_files", "没有匹配的文件"),
    ("palette.type_command", "输入命令"),
    ("palette.type_file_name", "输入文件名"),
    ("titlebar.minimize", "最小化"),
    ("titlebar.restore", "还原"),
    ("titlebar.maximize", "最大化"),
    ("titlebar.close_tab", "关闭标签页 (Ctrl+W)"),
    ("titlebar.new_tab", "新建标签页 (Ctrl+N)"),
    ("md.edit_tip", "编辑 (Ctrl+Shift+V 切换)"),
    ("md.split_tip", "分屏显示 (Ctrl+Shift+V 切换)"),
    ("md.preview_tip", "预览 (Ctrl+Shift+V 切换)"),
    ("panel.folder", "文件夹"),
    ("panel.explorer_tip", "文件资源管理器 (Ctrl+Shift+E)"),
    ("panel.source_control_tip", "源代码管理 (Ctrl+Shift+G)"),
    ("panel.history", "历史记录"),
    ("panel.history_tip", "当前文件的提交历史"),
    ("common.terminal", "终端"),
    ("cmd.toggle_terminal", "切换终端面板"),
    ("cmd.new_terminal", "终端: 新建终端"),
    ("terminal.tip", "终端 (Ctrl+`)"),
    ("terminal.new_tip", "新建终端"),
    ("terminal.close_tip", "关闭终端面板 (Ctrl+`)"),
    ("terminal.close_tab_tip", "关闭此终端"),
    ("terminal.restart", "重新启动"),
    ("terminal.exited", "进程已退出"),
    ("terminal.exited_code", "进程已退出（退出代码 {code}）"),
    (
        "terminal.press_enter_restart",
        "按 Enter 键或重新启动按钮可重新启动",
    ),
    ("terminal.spawn_failed", "无法启动 shell: {error}"),
    ("terminal.session_limit", "最多可打开 {max} 个终端"),
    (
        "terminal.paste_confirm",
        "要粘贴 {lines} 行文本吗？换行将作为 Enter 执行。",
    ),
    (
        "terminal.paste_too_large",
        "粘贴内容过大（上限 {max_kb} KB）",
    ),
    (
        "terminal.input_queue_full",
        "输入队列已满，部分输入未能发送",
    ),
    ("terminal.output_dropped", "输出过多，已丢弃一部分"),
    (
        "terminal.close_running_confirm",
        "要关闭正在运行的终端吗？其进程也会被终止。",
    ),
    (
        "terminal.restart_running_confirm",
        "要重新启动正在运行的终端吗？其进程也会被终止。",
    ),
    ("terminal.clipboard_set", "终端已设置剪贴板"),
    ("terminal.copied", "已复制"),
    ("settings.terminal_shell", "终端 shell"),
    (
        "settings.terminal_shell_desc",
        "新打开的终端所用的 shell（Windows: 自动时优先 pwsh，否则用 Windows PowerShell。Unix: 自动时用 $SHELL）",
    ),
    ("settings.terminal_shell_auto", "自动"),
    ("settings.confirm_quit_terminal", "运行中终端的退出确认"),
    (
        "settings.confirm_quit_terminal_desc",
        "有终端正在运行时，退出应用前进行确认",
    ),
    ("github.title", "GitHub"),
    ("github.desc", "连接你的 GitHub 账户"),
    ("github.login", "使用 GitHub 登录"),
    ("github.waiting_short", "等待批准…"),
    ("github.checking", "正在检查…"),
    ("github.account_tip", "GitHub 账户：{login}"),
    ("github.logout", "退出登录"),
    ("github.waiting", "在浏览器中输入代码 {code} 以授权"),
    ("github.open_browser", "打开浏览器"),
    ("github.cancel", "取消"),
    ("github.login_failed", "GitHub 登录失败：{error}"),
    ("github.expired", "代码已过期，请重试"),
    ("github.denied", "GitHub 登录已取消"),
    ("github.logged_in", "已登录 GitHub：{login}"),
    ("github.need_login", "请先登录 GitHub"),
    ("github.close", "关闭"),
    ("github.code_desc", "在浏览器中输入此代码以授权"),
    ("github.copied", "已复制"),
    ("github.show_code", "显示代码"),
    ("github.retry", "重试"),
    ("github.gist_title", "分享为 Gist"),
    (
        "github.gist_desc",
        "将当前标签页（或选区）创建为 Gist 并复制 URL",
    ),
    ("github.gist_public", "创建公开 Gist"),
    ("github.gist_secret", "创建私密 Gist"),
    ("github.gist_creating", "正在创建 Gist…"),
    ("github.gist_created", "已创建 Gist 并复制 URL：{url}"),
    ("github.gist_failed", "无法创建 Gist：{error}"),
    ("github.gist_empty", "没有可分享的内容"),
    ("github.gist_no_tab", "diff 标签页不能分享为 Gist"),
    ("github.issues_title", "Issue / PR"),
    ("github.issues_repo", "Issue / PR — {repo}"),
    ("github.issues_empty", "没有打开的 Issue / PR"),
    ("github.issues_failed", "无法获取 Issue / PR：{error}"),
    ("github.no_repo", "请先打开仓库内的文件"),
    ("github.issue", "Issue"),
    ("github.pr", "PR"),
    ("github.pr_draft", "PR (Draft)"),
    ("branch.title", "切换 / 创建分支"),
    ("branch.switch", "切换分支"),
    ("branch.switch_tip", "切换或创建分支"),
    ("branch.remote", "远程分支"),
    ("branch.current", "当前"),
    (
        "branch.detached",
        "detached HEAD（{hash}）— 选择分支即可切换",
    ),
    ("branch.empty", "没有分支"),
    ("branch.new_placeholder", "新分支名"),
    ("branch.create", "创建并切换"),
    ("branch.name_required", "请输入分支名"),
    ("branch.save_first", "有未保存的标签页。请先保存再切换"),
    ("branch.not_a_repo", "请打开 Git 仓库内的文件"),
    ("branch.list_failed", "无法获取分支列表: {error}"),
    ("cmd.stash_create", "Git：将更改贮藏"),
    ("cmd.split_editor_right", "向右拆分编辑器"),
    ("cmd.focus_left_pane", "聚焦左侧窗格"),
    ("cmd.focus_right_pane", "聚焦右侧窗格"),
    ("cmd.move_tab_to_other_pane", "将标签页移到另一窗格"),
    ("cmd.close_split", "关闭拆分"),
    ("tab.open_in_right_pane", "在右侧窗格中打开（拆分）"),
    ("tab.move_to_other_pane", "移到另一窗格"),
    ("tab.close", "关闭标签页"),
    ("stash.title", "贮藏"),
    ("stash.create", "贮藏更改"),
    ("stash.create_tip", "将更改贮藏起来"),
    ("stash.message_placeholder", "消息（可选）"),
    ("stash.include_untracked", "包含未跟踪文件"),
    ("stash.create_submit", "贮藏"),
    ("stash.empty", "没有贮藏"),
    ("stash.apply", "应用"),
    ("stash.apply_tip", "应用到工作区（保留贮藏）"),
    ("stash.pop", "Pop"),
    ("stash.pop_tip", "应用并删除贮藏（冲突时保留）"),
    ("stash.drop_tip", "删除贮藏"),
    (
        "stash.drop_confirm",
        "要删除 {reference} 吗？此操作无法撤销",
    ),
    (
        "stash.save_first_create",
        "有未保存的标签页。请先保存再贮藏",
    ),
    ("stash.save_first_apply", "有未保存的标签页。请先保存再应用"),
    ("stash.list_failed", "无法获取贮藏列表: {error}"),
    ("stash.op_create", "创建贮藏"),
    ("stash.op_apply", "应用贮藏"),
    ("stash.op_drop", "删除贮藏"),
    ("cmd.github_gist", "GitHub：分享为 Gist"),
    ("cmd.github_issues", "GitHub：Issue / PR 列表"),
    ("update.button", "更新"),
    ("update.available_tip", "有新版本 {version}"),
    ("update.title", "更新"),
    (
        "update.available_body",
        "新版本 {version} 可用（当前 {current}）",
    ),
    ("update.release_notes", "发行说明"),
    ("update.update_now", "立即更新"),
    ("update.later", "稍后"),
    ("update.open_release", "打开 Release 页面"),
    ("update.downloading", "正在下载… {percent}%"),
    ("update.download_failed", "下载失败: {error}"),
    ("update.check_failed", "检查更新失败: {error}"),
    ("update.up_to_date", "已是最新版本（{version}）"),
    ("update.checking", "正在检查更新…"),
    ("update.no_asset", "未找到安装程序。请从 Release 页面下载"),
    ("update.save_first", "有未保存的标签页。请先保存再更新"),
    (
        "update.zip_downloaded",
        "已下载 zip。请解压并覆盖当前安装: {path}",
    ),
    ("update.settings_check", "启动时检查更新"),
    (
        "update.settings_check_desc",
        "在 GitHub Releases 检查新版本，并在顶部栏显示更新按钮",
    ),
    ("update.check_now", "立即检查"),
    ("update.current_version", "当前版本: {version}"),
    ("update.changelog_tab", "Changelog {version}"),
    (
        "update.installer_starting",
        "正在启动安装程序。SagamiCode 将关闭…",
    ),
    ("cmd.check_updates", "检查更新"),
    ("update.settings_auto", "自动更新"),
    (
        "update.settings_auto_desc",
        "发现新版本时自动下载并运行 MSI 安装程序进行更新（仅 Windows）。有未保存标签页或运行中终端时不会退出，安全后再执行",
    ),
    (
        "update.auto_deferred",
        "更新已准备好。没有未保存标签页或运行中终端后将自动安装",
    ),
    ("update.changelog_heading", "Changelog"),
    (
        "update.changelog_subtitle",
        "SagamiCode {version} 的变更内容",
    ),
    ("settings.file_assoc", "文件关联"),
    (
        "settings.file_assoc_desc",
        "将 SagamiCode 添加到文本文件（.txt / .md / .rs 等）的「打开方式」列表（仅 Windows）。不会更改默认应用",
    ),
    ("settings.file_assoc_type_name", "文本文件"),
    (
        "settings.file_assoc_app_desc",
        "与 git 联动的记事本／轻量代码编辑器",
    ),
    ("settings.default_apps_open", "打开 Windows 默认应用设置"),
    (
        "settings.default_apps_open_tip",
        "在 Windows 设置中更改默认应用",
    ),
    (
        "msg.file_assoc_on",
        "已注册文件关联，可从「打开方式」中选择 SagamiCode",
    ),
    ("msg.file_assoc_off", "已解除文件关联注册"),
    ("msg.file_assoc_failed", "无法更改文件关联：{error}"),
    ("find.next", "下一个"),
    ("find.next_tip", "下一个匹配项 (Enter)"),
    ("find.previous", "上一个"),
    ("find.previous_tip", "上一个匹配项 (Shift+Enter)"),
    ("find.case_sensitive", "区分大小写"),
    ("find.close_tip", "关闭查找栏 (Esc)"),
    ("find.replace_next_tip", "替换当前匹配项并查找下一个"),
    ("find.replace_all", "全部替换"),
    ("find.replace_all_tip", "替换所有匹配项"),
    ("find.options", "搜索选项"),
    ("find.whole_word", "全字匹配"),
    ("find.regex", "使用正则表达式"),
    ("find.show_replace", "显示替换"),
    ("find.hide_replace", "隐藏替换"),
    ("find.invalid_regex", "正则表达式无效"),
    ("find.regex_error", "正则表达式无效：{error}"),
    ("status.untracked", "（未跟踪）"),
    (
        "status.source_control_tip",
        "打开/关闭源代码管理面板 (Ctrl+Shift+G)",
    ),
    ("status.line_col", "第 {line} 行，第 {col} 列"),
    ("status.char_count", "{count} 个字符"),
    ("status.long_line_limited", "行过长，显示受限"),
    ("msg.settings_save_failed", "无法保存设置：{error}"),
    (
        "msg.markdown_preview_md_only",
        "Markdown 预览仅适用于 .md 文件",
    ),
    ("msg.comment_unknown", "此扩展名的注释符号未知"),
    ("msg.autosaved", "已自动保存（{count} 个文件）"),
    ("msg.opened", "已打开：{path}"),
    ("msg.loading_path", "加载中…：{path}"),
    ("msg.open_failed", "无法打开：{path} ({error})"),
    ("msg.loading_wait_save", "正在加载，请在完成后再保存"),
    ("msg.save_failed", "无法保存：{error}"),
    ("msg.saved", "已保存：{path}"),
    ("msg.saved_with_message", "已保存：{path} / {message}"),
    ("msg.saved_commit_failed", "已保存（git 提交失败：{error}）"),
    (
        "msg.file_deleted",
        "文件已被删除：{path}（保存后将重新创建）",
    ),
    ("msg.reload_failed", "无法重新加载：{path} ({error})"),
    ("msg.external_reloaded", "已重新加载外部更改：{path}"),
    ("msg.keep_own_changes", "保留您的更改（保存时将覆盖）"),
    ("msg.syntax_highlight_state", "语法高亮：{state}"),
    ("msg.animations_state", "动画：{state}"),
    ("msg.minimap_state", "缩略图：{state}"),
    ("msg.indent_guides_state", "缩进参考线：{state}"),
    ("msg.found_line", "已找到：第 {line} 行"),
    ("msg.not_found", "未找到：{query}"),
    ("msg.replaced_count", "已替换 {count} 处"),
    ("msg.open_file_for_history", "请先打开文件再查看历史记录"),
    ("msg.fetching_history", "正在获取历史记录…"),
    ("msg.no_commit_history", "没有提交历史"),
    ("msg.history_failed", "无法获取历史记录：{error}"),
    ("msg.open_file_for_preview", "请先打开文件再预览"),
    ("msg.fetching_old_version", "正在获取旧版本…"),
    ("msg.old_version_failed", "无法获取旧版本：{error}"),
    ("msg.restored_version", "已恢复到 {version} 版（未保存）"),
    ("msg.open_file_first", "请先打开文件"),
    ("msg.running", "正在运行{label}…"),
    ("msg.done", "完成"),
    ("msg.label_done", "{label}完成"),
    ("msg.label_failed", "{label}失败：{error}"),
    ("msg.unknown_error", "未知错误"),
    ("msg.enter_commit_message", "请输入提交消息"),
    ("msg.no_changes_to_commit", "没有要提交的更改"),
    (
        "msg.committed_push_failed",
        "{committed}（push 失败：{error}）",
    ),
    ("msg.committed_synced", "{committed} / 同步：{synced}"),
    (
        "msg.committed_sync_failed",
        "{committed}（同步失败：{error}）",
    ),
    ("msg.stage", "暂存"),
    ("msg.unstage", "取消暂存"),
    ("msg.discard_changes", "放弃更改"),
    ("msg.fetching_diff", "正在获取差异…"),
    ("msg.diff_title", "差异：{path}"),
    ("msg.no_diff", "（没有差异）"),
    ("msg.diff_failed", "无法获取差异：{error}"),
    ("msg.file_missing_deleted", "文件不存在（已删除）：{path}"),
    ("msg.session_restored", "已恢复上次的标签页"),
    ("msg.recovered_note", "已恢复的笔记"),
    ("msg.recovered_notes", "已恢复 {count} 个未保存的笔记"),
    ("dialog.unsaved_title", "未保存的更改"),
    (
        "dialog.unsaved_close",
        "“{title}”有未保存的更改。要保存吗？",
    ),
    (
        "dialog.unsaved_quit",
        "有未保存的更改。要全部保存并退出吗？",
    ),
    ("dialog.quit_terminal_title", "终端仍在运行"),
    (
        "dialog.quit_terminal_body",
        "有终端仍在运行。退出将终止其进程。要退出吗？",
    ),
    ("dialog.quit_terminal_note", "正在运行的终端也会被终止。"),
    ("dialog.dont_show_again", "下次不再显示"),
    ("dialog.save", "保存"),
    (
        "dialog.choose_save_location_close",
        "请先选择保存位置再关闭",
    ),
    (
        "dialog.untitled_choose_location",
        "有些标签页尚未命名，请选择保存位置",
    ),
    ("dialog.dont_save", "不保存"),
    ("dialog.recovery_title", "恢复未保存的笔记"),
    ("dialog.recovery_body", "上次未保存的笔记仍在。要恢复吗？"),
    ("dialog.recover", "恢复"),
    ("dialog.discard", "放弃"),
    ("dialog.recent_opened", "最近打开的文件"),
    ("dialog.none_yet", "（暂无）"),
    ("dialog.file_history_hint", "文件历史记录（点击预览）"),
    ("dialog.close_history_panel", "关闭历史记录面板"),
    ("dialog.restore_this_version", "恢复到此版本"),
    ("dialog.close_preview", "关闭预览"),
    (
        "dialog.discard_confirm",
        "要放弃“{path}”的更改吗？此操作无法撤销。",
    ),
    ("dialog.diff_truncated", "…显示 {total} 行中的前 {shown} 行"),
    ("dialog.external_changed_title", "已在外部更改"),
    (
        "dialog.external_changed_body",
        "“{title}”已被其他应用或 git pull 更改，且您有未保存的更改。您想怎么做？",
    ),
    ("dialog.reload", "重新加载"),
    ("dialog.keep_mine", "保留我的更改"),
    ("settings.general", "通用"),
    ("settings.git", "Git 集成"),
    ("settings.about", "关于"),
    ("settings.appearance", "外观"),
    ("settings.editor", "编辑器"),
    ("settings.terminal", "终端"),
    ("settings.appearance_tip", "主题、强调色和动画设置"),
    ("settings.editor_tip", "字体、自动换行、小地图等设置"),
    ("settings.github_tip", "GitHub 登录设置"),
    ("settings.terminal_tip", "终端 shell 设置"),
    ("settings.update_tip", "更新检查设置"),
    ("settings.search_placeholder", "搜索设置…"),
    ("settings.search_no_results", "没有与“{query}”匹配的设置"),
    ("settings.general_tip", "语言、保存、会话等设置"),
    ("settings.git_tip", "自动提交等设置"),
    ("settings.about_tip", "应用信息"),
    ("settings.set_to", "设置为 {label}"),
    ("settings.language", "语言"),
    ("settings.language_desc", "界面显示语言（立即生效）"),
    ("settings.language_system", "跟随系统"),
    (
        "settings.dark_theme_desc",
        "关闭则为浅色主题（Windows 11 Fluent 风格）",
    ),
    ("settings.accent_color", "强调色"),
    (
        "settings.accent_color_desc",
        "按钮、选区、光标等的颜色（立即生效）",
    ),
    ("settings.accent_blue", "蓝色"),
    ("settings.accent_green", "绿色"),
    ("settings.accent_purple", "紫色"),
    ("settings.accent_pink", "粉色"),
    ("settings.accent_orange", "橙色"),
    ("settings.accent_teal", "青绿色"),
    ("settings.accent_custom", "自定义"),
    (
        "settings.accent_custom_hint",
        "以 #RRGGBB 格式输入并按 Enter（明度会自动调整）",
    ),
    ("settings.accent_apply", "应用"),
    (
        "settings.accent_invalid",
        "请以 #RRGGBB 格式输入（例如 #7c3aed）",
    ),
    ("settings.font_size", "字体大小"),
    ("settings.font_size_desc", "编辑器文字大小"),
    ("settings.line_numbers_desc", "在左侧显示行号"),
    (
        "settings.syntax_highlight_desc",
        "为代码和配置文件中的关键字、字符串、注释等着色",
    ),
    (
        "settings.animations_desc",
        "为面板、菜单和对话框的打开/关闭添加平滑动画",
    ),
    (
        "settings.minimap_desc",
        "在编辑器右端显示整个文件的缩略图（点击/拖动滚动）",
    ),
    (
        "settings.indent_guides_desc",
        "在每个缩进级别显示竖线（光标所在代码块会加深显示）",
    ),
    (
        "settings.word_wrap_desc",
        "按编辑器宽度折行显示长行（关闭则横向滚动）",
    ),
    ("settings.restore_session", "恢复上次的标签页"),
    (
        "settings.restore_session_desc",
        "启动时恢复上次打开的文件、无标题笔记和光标位置",
    ),
    ("settings.autosave", "自动保存"),
    (
        "settings.autosave_desc",
        "定期保存有文件的标签页（不进行 git 提交）",
    ),
    ("settings.autosave_interval", "自动保存间隔"),
    ("settings.seconds", "秒"),
    ("settings.autosave_interval_desc", "自动保存的间隔"),
    ("settings.seconds_30", "30 秒"),
    ("settings.seconds_60", "60 秒"),
    ("settings.minutes_5", "5 分钟"),
    ("settings.save_encoding", "保存时的字符编码"),
    (
        "settings.save_encoding_desc",
        "适用于新文件和当前标签页（已打开的文件保留检测结果）",
    ),
    ("settings.git_auto_commit", "保存时自动提交"),
    (
        "settings.git_auto_commit_desc",
        "手动保存 git 仓库中的文件时，仅提交该文件",
    ),
    ("settings.git_about_title", "关于 Git 集成"),
    (
        "settings.git_about_body",
        "对于仓库中的文件，状态栏会显示分支和更改状态，左边缘会显示与上次提交的差异（绿色=添加，黄色=更改，红色=删除）。通过左侧的分支图标（或查看菜单、Ctrl+Shift+G）打开源代码管理面板，可以暂存、提交、同步（pull / push）、查看更改文件的差异和浏览提交图。还可以通过“文件历史记录”预览和恢复旧版本。身份验证交给 git 的 credential helper。没有安装 git 的环境中，它会作为普通记事本运行。",
    ),
    (
        "settings.about_body",
        "与 git 集成的记事本。使用 Rust + GPUI 构建。图标为 Google Material Symbols（Apache-2.0）。",
    ),
    ("settings.close_tip", "关闭设置"),
    ("scm.updating", "更新中…"),
    ("scm.open_file_hint", "打开文件后将显示该文件所属的仓库。"),
    ("scm.no_repository", "没有仓库。此文件位于 git 仓库之外。"),
    (
        "scm.commit_placeholder",
        "消息 (Ctrl+Enter 提交到 \"{branch}\")",
    ),
    ("scm.commit_staged_tip", "提交已暂存的更改 (Ctrl+Enter)"),
    ("scm.running", "运行中…"),
    ("scm.commit_push_sync_tip", "提交并推送/同步"),
    ("scm.commit_and_push", "提交并推送"),
    ("scm.commit_and_sync", "提交并同步"),
    ("scm.staged_changes", "已暂存的更改"),
    ("scm.changes", "更改"),
    ("scm.no_changes", "没有更改"),
    ("scm.history_graph", "历史图"),
    ("scm.sync_tip", "同步（先 pull 再 push）"),
    ("scm.pull_tip", "拉取（获取远程更改）"),
    ("scm.push_tip", "推送（将提交发送到远程）"),
    ("scm.open_file_tip", "打开文件"),
    ("diff.tab_title", "{name}（差异）"),
    ("diff.tab_title_staged", "{name}（已暂存差异）"),
    ("diff.readonly", "只读"),
    ("diff.open_file", "打开文件"),
    ("image.fit", "适应窗口"),
    ("image.fit_tip", "适应显示区域"),
    ("image.actual_tip", "实际大小（100%）"),
    ("image.zoom_in_tip", "放大"),
    ("image.zoom_out_tip", "缩小"),
    ("image.readonly", "只读"),
    (
        "msg.image_invalid",
        "无法作为图片打开（格式不符或文件已损坏）: {path}",
    ),
    (
        "msg.image_dimensions_too_large",
        "图片尺寸过大，无法打开: {path}",
    ),
    ("msg.image_readonly", "图片预览为只读"),
    (
        "dialog_filter.image_files",
        "图片文件 (*.png; *.jpg; *.jpeg; *.gif; *.webp; *.bmp; *.svg; *.ico)",
    ),
    (
        "dialog_filter.text_and_image_files",
        "文本／图片文件 (*.txt; *.md; *.log; *.csv; *.json; *.toml; *.rs; *.py; *.ini; *.xml; *.html; *.css; *.js; *.ts; *.png; *.jpg; *.jpeg; *.gif; *.webp; *.bmp; *.svg; *.ico)",
    ),
    ("scm.discard_change", "放弃更改"),
    ("scm.unstage_change", "取消暂存更改"),
    ("scm.stage_change", "暂存更改"),
    ("scm.preview_commit_tip", "以此提交的内容预览当前文件"),
    ("scm.preview_version", "以此版本预览当前文件"),
    ("explorer.new_file_name", "新文件名"),
    ("explorer.new_folder_name", "新文件夹名"),
    ("explorer.new_name", "新名称"),
    ("explorer.root_changed", "已更改资源管理器根目录"),
    ("explorer.invalid_name", "名称无效"),
    ("explorer.create_failed", "无法创建：{error}"),
    ("explorer.folder_created", "已创建文件夹：{name}"),
    ("explorer.renamed", "已重命名为：{name}"),
    ("explorer.rename_failed", "无法重命名：{error}"),
    ("explorer.deleted", "已删除：{name}"),
    ("explorer.delete_failed", "无法删除：{error}"),
    ("explorer.new_file_at_root", "在根目录新建文件"),
    ("explorer.new_folder_at_root", "在根目录新建文件夹"),
    ("explorer.open_another_folder", "打开其他文件夹"),
    ("explorer.collapse_all", "全部折叠"),
    ("common.new_project", "新建项目"),
    ("project.title", "创建新项目"),
    ("project.name", "项目名称"),
    ("project.name_placeholder", "my-project"),
    ("project.location", "位置"),
    ("project.choose_location", "选择"),
    ("project.target_path", "将创建于：{path}"),
    ("project.template", "模板"),
    ("project.language", "语言"),
    ("project.git_create", "同时创建 Git 仓库"),
    (
        "project.git_create_desc",
        "执行 git init，并创建对应语言的 .gitignore 和 README.md",
    ),
    ("project.template_empty", "空文件夹"),
    ("project.template_empty_desc", "仅创建文件夹"),
    ("project.template_rust", "Rust"),
    (
        "project.template_rust_desc",
        "创建 Cargo.toml 和 src/main.rs",
    ),
    ("project.template_git", "Git 仓库"),
    (
        "project.template_git_desc",
        "执行 git init 并创建 README.md 和 .gitignore",
    ),
    ("project.template_rust_git", "Rust + Git"),
    (
        "project.template_rust_git_desc",
        "创建 Rust 项目并执行 git init",
    ),
    ("project.create", "创建"),
    ("project.creating", "创建中…"),
    ("project.created", "已创建项目：{name}"),
    (
        "project.error_invalid_name",
        "项目名称无效（为空或包含不可用字符）",
    ),
    (
        "project.error_parent_missing",
        "目标文件夹不存在，请重新选择位置",
    ),
    (
        "project.error_exists_not_empty",
        "同名文件夹已存在且不为空，不会覆盖",
    ),
    ("project.error_exists_file", "同名文件已存在"),
    ("project.error_create_failed", "创建失败：{error}"),
    (
        "project.git_init_failed",
        "项目已创建，但 git init 失败：{error}",
    ),
    ("explorer.open_folder_hint", "打开文件夹后将显示文件树。"),
    ("explorer.truncated", "仅显示前 {count} 项"),
    ("explorer.input_hint", "{label}（Enter 确认，Esc 取消）"),
    ("explorer.new_file", "新建文件"),
    ("explorer.new_folder", "新建文件夹"),
    ("explorer.make_root", "将此文件夹设为根目录"),
    ("explorer.reveal", "在资源管理器中显示"),
    ("explorer.rename", "重命名"),
    ("explorer.delete_folder_q", "删除文件夹？"),
    ("explorer.delete_file_q", "删除文件？"),
    (
        "explorer.delete_confirm",
        "将永久删除“{name}”。此操作无法撤销。",
    ),
    (
        "dialog_filter.text_files",
        "文本文件 (*.txt; *.md; *.log; *.csv; *.json; *.toml; *.rs; *.py; *.ini; *.xml; *.html; *.css; *.js; *.ts)",
    ),
    ("dialog_filter.all_files", "所有文件 (*.*)"),
    ("dialog_filter.open_text", "打开文本文件"),
    ("dialog_filter.text_txt", "文本文件 (*.txt)"),
    ("preview.empty_document", "（空文档）"),
    ("preview.image", "图片：{alt}"),
    ("preview.link_not_found", "找不到链接目标：{url}"),
    ("preview.alert_note", "注意"),
    ("preview.alert_tip", "提示"),
    ("preview.alert_important", "重要"),
    ("preview.alert_warning", "警告"),
    ("preview.alert_caution", "小心"),
    ("gitmsg.not_a_repository", "不在 Git 仓库内"),
    ("gitmsg.no_changes", "没有更改"),
    ("gitmsg.committed_hash", "已提交：{hash}"),
    ("gitmsg.committed", "已提交"),
    ("gitmsg.file_not_in_commit", "指定提交中没有该文件"),
    ("gitmsg.binary_cannot_show", "无法显示二进制文件"),
    ("gitmsg.not_utf8_cannot_show", "不是 UTF-8 文本，无法显示"),
    ("gitmsg.push_done", "push 已完成"),
    ("gitmsg.pull_done", "pull 已完成"),
    ("gitmsg.branch_switched", "已切换到分支: {name}"),
    ("gitmsg.branch_created", "已创建分支: {name}"),
    ("gitmsg.branch_exists", "同名分支已存在: {name}"),
    ("gitmsg.branch_invalid", "分支名无效: {name}"),
    (
        "gitmsg.branch_conflict",
        "因与工作树更改冲突而无法切换。请提交或暂存更改后重试: {detail}",
    ),
    ("gitmsg.branch_switch_failed", "无法切换分支: {detail}"),
    ("gitmsg.branch_list_failed", "无法获取分支列表: {detail}"),
    ("gitmsg.stash_created", "已将更改贮藏"),
    ("gitmsg.stash_created_message", "已将更改贮藏: {message}"),
    ("gitmsg.stash_applied", "已应用贮藏: {reference}"),
    ("gitmsg.stash_popped", "已应用并删除贮藏: {reference}"),
    ("gitmsg.stash_dropped", "已删除贮藏: {reference}"),
    ("gitmsg.stash_no_changes", "没有可贮藏的更改"),
    (
        "gitmsg.stash_no_changes_hint",
        "没有可贮藏的更改（如果只有未跟踪文件，请启用「包含未跟踪文件」）",
    ),
    (
        "gitmsg.stash_invalid_reference",
        "无效的贮藏引用: {reference}",
    ),
    (
        "gitmsg.stash_not_found",
        "找不到贮藏（可能已被删除或应用）: {reference}",
    ),
    (
        "gitmsg.stash_stale",
        "贮藏列表已过期（{reference} 的内容已变化）。请刷新列表后重试",
    ),
    ("gitmsg.stash_unborn_create", "首次提交前无法创建贮藏"),
    ("gitmsg.stash_unborn_apply", "首次提交前无法应用贮藏"),
    (
        "gitmsg.stash_message_invalid",
        "贮藏消息过长，或包含换行/控制字符",
    ),
    (
        "gitmsg.stash_operation_in_progress",
        "正在进行{op}，无法操作贮藏（请先完成或中止该操作）",
    ),
    (
        "gitmsg.stash_unmerged",
        "存在未解决的冲突，无法操作贮藏（请先解决冲突）",
    ),
    (
        "gitmsg.stash_conflict",
        "因发生冲突无法应用贮藏。请解决带有冲突标记的文件（{reference} 未被删除，仍然保留）",
    ),
    (
        "gitmsg.stash_worktree_conflict",
        "因与工作区更改冲突无法应用贮藏（更改和贮藏均保持原样。请先提交或贮藏更改后重试）",
    ),
    (
        "gitmsg.stash_untracked_exists",
        "因未跟踪文件已存在，无法恢复贮藏中的未跟踪文件（现有文件未被覆盖，贮藏仍然保留。已跟踪文件的更改可能已被应用）",
    ),
    ("gitmsg.stash_apply_failed", "无法应用贮藏（贮藏仍然保留）"),
    ("gitmsg.stash_create_failed", "无法创建贮藏"),
    ("gitmsg.stash_drop_failed", "无法删除贮藏"),
    ("gitmsg.stash_list_failed", "无法获取贮藏列表: {detail}"),
    ("gitmsg.staged", "已暂存：{path}"),
    ("gitmsg.unstaged", "已取消暂存：{path}"),
    (
        "gitmsg.conflict_cannot_discard",
        "存在冲突，无法放弃：{path}",
    ),
    ("gitmsg.deleted_untracked", "已删除未跟踪文件：{path}"),
    ("gitmsg.discarded", "已放弃更改：{path}"),
    ("gitmsg.cannot_discard_directory", "无法放弃目录：{path}"),
    ("gitmsg.no_discardable_changes", "没有可放弃的更改：{path}"),
    ("gitmsg.empty_commit_message", "提交消息为空"),
    ("gitmsg.resolve_conflicts_first", "请先解决冲突再提交"),
    ("gitmsg.pull_failed", "pull 失败"),
    ("gitmsg.pull_failed_detail", "pull 失败：{detail}"),
    ("gitmsg.push_failed_detail", "push 失败：{detail}"),
    ("gitmsg.read_failed", "无法读取文件：{error}"),
    ("gitmsg.binary_diff", "无法显示二进制文件的差异"),
    ("gitmsg.specify_file", "请指定文件"),
    ("gitmsg.command_failed", "git {command} 失败：{detail}"),
    (
        "gitmsg.command_failed_code",
        "git {command} 失败：{detail}（退出代码 {code}）",
    ),
    (
        "gitmsg.command_timeout",
        "git {command} 超时（{seconds} 秒）",
    ),
    ("gitmsg.exit_code", "退出代码 {code}"),
    (
        "gitmsg.discarded_worktree",
        "已放弃工作区更改（已暂存的更改会保留）：{path}",
    ),
    (
        "gitmsg.discarded_staged",
        "已放弃已暂存的更改（工作区会保留）：{path}",
    ),
    (
        "gitmsg.deleted_recreated",
        "已删除重新创建的文件（已暂存的更改会保留）：{path}",
    ),
    (
        "gitmsg.no_worktree_changes",
        "没有可放弃的工作区更改：{path}",
    ),
    ("gitmsg.no_staged_changes", "没有已暂存的更改：{path}"),
    (
        "dialog.reload_unsaved_body",
        "“{title}”有未保存的更改。重新加载将丢失这些更改。仍要重新加载吗？",
    ),
    ("dialog.commit_all_title", "提交所有更改"),
    (
        "dialog.commit_all_body",
        "没有已暂存的更改。要暂存并提交全部更改（{count} 项），包括未跟踪文件和删除吗？",
    ),
    ("dialog.commit_all", "提交全部"),
    (
        "scm.commit_all_tip",
        "没有已暂存的更改，因此将提交全部更改，包括未跟踪文件和删除（会先确认）",
    ),
    (
        "dialog.discard_untracked",
        "“{path}”是未跟踪文件。放弃将删除文件本身且无法撤销。要删除吗？",
    ),
    (
        "dialog.discard_staged_new",
        "“{path}”是新暂存的文件。放弃将把它从索引中移除并删除文件本身，无法撤销。",
    ),
    (
        "dialog.discard_tracked",
        "将“{path}”已暂存和未暂存的更改都恢复到 HEAD，无法撤销。",
    ),
    (
        "dialog.discard_worktree",
        "仅放弃“{path}”未暂存的更改（已暂存的更改会保留），无法撤销。",
    ),
    (
        "msg.external_changed_save_blocked",
        "文件已被外部更改，已取消保存：{path}",
    ),
    (
        "msg.encoding_lossy_blocked",
        "有些字符无法用 {encoding} 表示，已取消保存。请将编码改为 UTF-8。",
    ),
    (
        "msg.binary_refused",
        "无法打开二进制或 UTF-16 文件（以免损坏内容）：{path}",
    ),
    (
        "msg.file_too_large",
        "文件过大，无法打开（上限 {limit} MB）：{path}",
    ),
    ("msg.dialog_failed", "无法打开文件对话框"),
    ("msg.already_open", "已打开：{path}"),
    (
        "msg.another_instance",
        "可能有另一个 SagamiCode 正在运行。请注意不要覆盖其会话。",
    ),
    ("msg.reload_blocked_dirty", "有未保存的更改，已取消重新加载"),
    (
        "msg.save_as_other_tab",
        "目标已在另一个标签页中打开，已取消保存：{path}",
    ),
    (
        "explorer.deleted_dirty_tabs",
        "已删除。{count} 个未保存标签页保留其内容（保存时会重新创建文件）",
    ),
    (
        "explorer.delete_confirm_dirty",
        "将永久删除“{name}”。{count} 个未保存标签页保留其内容，但文件无法恢复。",
    ),
    ("explorer.truncated_rows", "由于行数上限，仅显示部分内容"),
    ("preview.anchor_not_found", "找不到标题：{url}"),
    ("project.error_path_too_long", "项目名或目标路径过长"),
    ("msg.encoding_changed_dirty", "已更改编码（未保存）"),
    ("msg.session_write_failed", "无法保存会话：{error}"),
    ("setup.title", "设置向导"),
    ("setup.welcome_title", "欢迎使用 SagamiCode"),
    (
        "setup.welcome_desc",
        "这是一款与 git 联动的记事本／轻量代码编辑器。首先请选择显示语言（之后可在设置中更改）。",
    ),
    ("setup.step_of", "{current} / {total}"),
    ("setup.back", "上一步"),
    ("setup.next", "下一步"),
    ("setup.skip", "跳过"),
    ("setup.finish", "开始使用"),
    ("setup.appearance_title", "外观"),
    (
        "setup.appearance_desc",
        "请选择主题、强调色和编辑器字体大小。",
    ),
    ("setup.theme_light", "浅色"),
    ("setup.theme_dark", "深色"),
    ("setup.font_preview", "中文预览 ABC abc 0123"),
    ("setup.editor_title", "编辑器"),
    (
        "setup.editor_desc",
        "按喜好开启或关闭（之后可在设置中更改）。",
    ),
    (
        "setup.github_desc",
        "连接后可使用头像显示、pull / push 认证、Gist 分享和 Issue / PR 列表。此项可选，可以跳过。",
    ),
    (
        "setup.file_assoc_note",
        "可选。开启后 SagamiCode 会出现在文本文件的“打开方式”候选中（不会更改默认应用）。",
    ),
    ("setup.done_title", "准备就绪"),
    (
        "setup.done_desc",
        "这些设置随时可在设置中更改，也可以在那里重新运行本向导。",
    ),
    ("setup.reopen", "重新运行设置向导"),
    (
        "setup.reopen_desc",
        "再次显示初次启动时的设置向导（语言、主题、GitHub 连接等）",
    ),
    ("setup.close_tip", "关闭向导（视为已完成）"),
];

const KO: Table = &[
    ("menu.file", "파일"),
    ("menu.edit", "편집"),
    ("menu.view", "보기"),
    ("common.new_tab", "새 탭"),
    ("common.open", "열기"),
    ("common.save", "저장"),
    ("common.save_as", "다른 이름으로 저장"),
    ("common.recent_files", "최근 사용한 파일"),
    ("common.quit", "종료"),
    ("common.undo", "실행 취소"),
    ("common.redo", "다시 실행"),
    ("common.cut", "잘라내기"),
    ("common.copy", "복사"),
    ("common.paste", "붙여넣기"),
    ("common.delete", "삭제"),
    ("common.select_all", "모두 선택"),
    ("common.find", "찾기"),
    ("common.replace", "바꾸기"),
    ("common.settings", "설정"),
    ("common.cancel", "취소"),
    ("common.close", "닫기"),
    ("error.failed", "{label}에 실패했습니다"),
    ("error.copied", "복사했습니다"),
    ("error.more", "다른 오류가 {count}건 있습니다"),
    ("error.auto_commit_failed", "자동 커밋에 실패했습니다"),
    ("error.history_failed", "기록을 가져올 수 없습니다"),
    ("error.old_version_failed", "이전 버전을 가져올 수 없습니다"),
    ("error.diff_failed", "차이를 가져올 수 없습니다"),
    ("error.gist_failed", "Gist를 만들 수 없습니다"),
    ("error.scm_failed", "git 상태를 가져올 수 없습니다"),
    ("error.committed_push_failed", "{committed} (push 실패)"),
    ("error.committed_sync_failed", "{committed} (동기화 실패)"),
    ("common.explorer", "탐색기"),
    ("common.source_control", "소스 제어"),
    ("common.file_history", "파일 기록"),
    ("common.command_palette", "명령 팔레트"),
    ("common.file_search", "파일 검색"),
    ("common.line_numbers", "줄 번호"),
    ("common.word_wrap", "자동 줄 바꿈"),
    ("common.syntax_highlight", "구문 강조"),
    ("common.animations", "애니메이션"),
    ("common.minimap", "미니맵"),
    ("common.indent_guides", "들여쓰기 가이드"),
    ("common.dark_theme", "다크 테마"),
    ("common.commit", "커밋"),
    ("common.sync", "동기화"),
    ("common.loading", "불러오는 중…"),
    ("common.refresh", "새로 고침"),
    ("common.open_file", "파일 열기"),
    ("common.open_folder", "폴더 열기"),
    ("common.untitled", "제목 없음 {number}"),
    ("edit.duplicate_lines", "줄 복제"),
    ("edit.move_line_up", "줄을 위로 이동"),
    ("edit.move_line_down", "줄을 아래로 이동"),
    ("edit.toggle_comment", "주석 토글"),
    ("edit.delete_lines", "줄 삭제"),
    ("edit.insert_line_below", "아래에 줄 삽입"),
    ("edit.insert_line_above", "위에 줄 삽입"),
    ("view.zoom_in", "확대"),
    ("view.zoom_out", "축소"),
    ("view.zoom_reset_menu", "확대/축소 초기화"),
    ("view.source_control_panel", "소스 제어 패널"),
    ("view.markdown_edit", "Markdown: 편집"),
    ("view.markdown_preview", "Markdown: 미리 보기"),
    ("view.markdown_split", "Markdown: 분할 보기"),
    ("cmd.close_tab", "탭 닫기"),
    ("cmd.next_tab", "다음 탭"),
    ("cmd.reload_file", "파일 다시 불러오기"),
    ("cmd.toggle_line_numbers", "줄 번호 표시 토글"),
    ("cmd.toggle_word_wrap", "자동 줄 바꿈 토글"),
    ("cmd.toggle_highlight", "구문 강조 토글"),
    ("cmd.toggle_animations", "애니메이션 켜기/끄기"),
    ("cmd.toggle_minimap", "미니맵 표시 전환"),
    ("cmd.toggle_indent_guides", "들여쓰기 가이드 표시 전환"),
    ("cmd.zoom_reset", "확대/축소 초기화"),
    ("cmd.toggle_dark", "다크/라이트 테마 토글"),
    ("cmd.file_explorer", "파일 탐색기"),
    ("cmd.git_pull", "Git: 풀"),
    ("cmd.branch_switch", "Git: 브랜치 전환 / 생성"),
    ("cmd.git_push", "Git: 푸시"),
    ("cmd.git_sync", "Git: 동기화(풀+푸시)"),
    ("cmd.language_system", "언어: 시스템 따르기"),
    ("cmd.language_ja", "언어: 日本語"),
    ("cmd.language_en", "언어: English"),
    ("cmd.language_zh", "언어: 简体中文"),
    ("cmd.language_ko", "언어: 한국어"),
    ("palette.scanning_files", "파일 스캔 중…"),
    ("palette.no_commands", "일치하는 명령이 없습니다"),
    ("palette.no_files", "일치하는 파일이 없습니다"),
    ("palette.type_command", "명령 입력"),
    ("palette.type_file_name", "파일 이름 입력"),
    ("titlebar.minimize", "최소화"),
    ("titlebar.restore", "이전 크기로 복원"),
    ("titlebar.maximize", "최대화"),
    ("titlebar.close_tab", "탭 닫기 (Ctrl+W)"),
    ("titlebar.new_tab", "새 탭 (Ctrl+N)"),
    ("md.edit_tip", "편집 (Ctrl+Shift+V로 전환)"),
    ("md.split_tip", "분할 보기 (Ctrl+Shift+V로 전환)"),
    ("md.preview_tip", "미리 보기 (Ctrl+Shift+V로 전환)"),
    ("panel.folder", "폴더"),
    ("panel.explorer_tip", "파일 탐색기 (Ctrl+Shift+E)"),
    ("panel.source_control_tip", "소스 제어 (Ctrl+Shift+G)"),
    ("panel.history", "기록"),
    ("panel.history_tip", "현재 파일의 커밋 기록"),
    ("common.terminal", "터미널"),
    ("cmd.toggle_terminal", "터미널 패널 표시 전환"),
    ("cmd.new_terminal", "터미널: 새 터미널"),
    ("terminal.tip", "터미널 (Ctrl+`)"),
    ("terminal.new_tip", "새 터미널"),
    ("terminal.close_tip", "터미널 패널 닫기 (Ctrl+`)"),
    ("terminal.close_tab_tip", "이 터미널 닫기"),
    ("terminal.restart", "다시 시작"),
    ("terminal.exited", "프로세스가 종료되었습니다"),
    (
        "terminal.exited_code",
        "프로세스가 종료되었습니다 (종료 코드 {code})",
    ),
    (
        "terminal.press_enter_restart",
        "Enter 키 또는 다시 시작 버튼으로 다시 시작할 수 있습니다",
    ),
    ("terminal.spawn_failed", "셸을 시작할 수 없습니다: {error}"),
    (
        "terminal.session_limit",
        "터미널은 최대 {max}개까지 열 수 있습니다",
    ),
    (
        "terminal.paste_confirm",
        "{lines}줄의 텍스트를 붙여넣을까요? 줄바꿈은 Enter로 실행됩니다.",
    ),
    (
        "terminal.paste_too_large",
        "붙여넣기가 너무 큽니다(상한 {max_kb}KB)",
    ),
    (
        "terminal.input_queue_full",
        "입력 큐가 가득 차 일부 입력을 보내지 못했습니다",
    ),
    (
        "terminal.output_dropped",
        "출력이 너무 많아 일부를 버렸습니다",
    ),
    (
        "terminal.close_running_confirm",
        "실행 중인 터미널을 닫을까요? 프로세스도 종료됩니다.",
    ),
    (
        "terminal.restart_running_confirm",
        "실행 중인 터미널을 다시 시작할까요? 프로세스도 종료됩니다.",
    ),
    ("terminal.clipboard_set", "터미널이 클립보드를 설정했습니다"),
    ("terminal.copied", "복사했습니다"),
    ("settings.terminal_shell", "터미널 셸"),
    (
        "settings.terminal_shell_desc",
        "새로 여는 터미널에서 사용할 셸 (Windows: 자동은 pwsh가 있으면 pwsh, 없으면 Windows PowerShell. Unix: 자동은 $SHELL)",
    ),
    ("settings.terminal_shell_auto", "자동"),
    (
        "settings.confirm_quit_terminal",
        "실행 중인 터미널 종료 확인",
    ),
    (
        "settings.confirm_quit_terminal_desc",
        "터미널이 실행 중인 상태로 앱을 종료할 때 확인합니다",
    ),
    ("github.title", "GitHub"),
    ("github.desc", "GitHub 계정을 연결합니다"),
    ("github.login", "GitHub로 로그인"),
    ("github.waiting_short", "승인 대기 중…"),
    ("github.checking", "확인 중…"),
    ("github.account_tip", "GitHub 계정: {login}"),
    ("github.logout", "로그아웃"),
    (
        "github.waiting",
        "브라우저에서 코드 {code}를 입력해 승인하세요",
    ),
    ("github.open_browser", "브라우저 열기"),
    ("github.cancel", "취소"),
    (
        "github.login_failed",
        "GitHub 로그인에 실패했습니다: {error}",
    ),
    ("github.expired", "코드가 만료되었습니다. 다시 시도하세요"),
    ("github.denied", "GitHub 로그인이 취소되었습니다"),
    ("github.logged_in", "GitHub에 로그인했습니다: {login}"),
    ("github.need_login", "먼저 GitHub에 로그인하세요"),
    ("github.close", "닫기"),
    (
        "github.code_desc",
        "브라우저에서 이 코드를 입력해 승인하세요",
    ),
    ("github.copied", "복사했습니다"),
    ("github.show_code", "코드 표시"),
    ("github.retry", "다시 시도"),
    ("github.gist_title", "Gist로 공유"),
    (
        "github.gist_desc",
        "현재 탭(선택 범위가 있으면 선택 범위)으로 Gist를 만들고 URL을 복사합니다",
    ),
    ("github.gist_public", "공개 Gist 만들기"),
    ("github.gist_secret", "비공개 Gist 만들기"),
    ("github.gist_creating", "Gist 만드는 중…"),
    (
        "github.gist_created",
        "Gist를 만들고 URL을 복사했습니다: {url}",
    ),
    ("github.gist_failed", "Gist를 만들 수 없습니다: {error}"),
    ("github.gist_empty", "공유할 내용이 없습니다"),
    ("github.gist_no_tab", "diff 탭은 Gist로 공유할 수 없습니다"),
    ("github.issues_title", "Issue / PR"),
    ("github.issues_repo", "Issue / PR — {repo}"),
    ("github.issues_empty", "열린 Issue / PR이 없습니다"),
    (
        "github.issues_failed",
        "Issue / PR을 가져올 수 없습니다: {error}",
    ),
    ("github.no_repo", "저장소 안의 파일을 먼저 여세요"),
    ("github.issue", "Issue"),
    ("github.pr", "PR"),
    ("github.pr_draft", "PR (Draft)"),
    ("branch.title", "브랜치 전환 / 생성"),
    ("branch.switch", "브랜치 전환"),
    ("branch.switch_tip", "브랜치 전환 또는 생성"),
    ("branch.remote", "원격 브랜치"),
    ("branch.current", "현재"),
    (
        "branch.detached",
        "detached HEAD({hash}) — 브랜치를 선택하면 전환됩니다",
    ),
    ("branch.empty", "브랜치가 없습니다"),
    ("branch.new_placeholder", "새 브랜치 이름"),
    ("branch.create", "생성하고 전환"),
    ("branch.name_required", "브랜치 이름을 입력하세요"),
    (
        "branch.save_first",
        "저장되지 않은 탭이 있습니다. 먼저 저장한 뒤 전환하세요",
    ),
    ("branch.not_a_repo", "Git 저장소 안의 파일을 여세요"),
    (
        "branch.list_failed",
        "브랜치 목록을 가져오지 못했습니다: {error}",
    ),
    ("cmd.stash_create", "Git: 변경 사항 스태시"),
    ("cmd.split_editor_right", "편집기 오른쪽 분할"),
    ("cmd.focus_left_pane", "왼쪽 창 포커스"),
    ("cmd.focus_right_pane", "오른쪽 창 포커스"),
    ("cmd.move_tab_to_other_pane", "탭을 반대쪽 창으로 이동"),
    ("cmd.close_split", "분할 닫기"),
    ("tab.open_in_right_pane", "오른쪽 창에서 열기 (분할)"),
    ("tab.move_to_other_pane", "반대쪽 창으로 이동"),
    ("tab.close", "탭 닫기"),
    ("stash.title", "스태시"),
    ("stash.create", "변경 사항 스태시"),
    ("stash.create_tip", "변경 사항을 스태시에 보관"),
    ("stash.message_placeholder", "메시지(선택)"),
    ("stash.include_untracked", "추적되지 않은 파일 포함"),
    ("stash.create_submit", "스태시"),
    ("stash.empty", "스태시가 없습니다"),
    ("stash.apply", "적용"),
    ("stash.apply_tip", "작업 트리에 적용(스태시는 유지됨)"),
    ("stash.pop", "Pop"),
    ("stash.pop_tip", "적용하고 스태시 삭제(충돌 시 유지됨)"),
    ("stash.drop_tip", "스태시 삭제"),
    (
        "stash.drop_confirm",
        "{reference}을(를) 삭제하시겠습니까? 되돌릴 수 없습니다",
    ),
    (
        "stash.save_first_create",
        "저장되지 않은 탭이 있습니다. 먼저 저장한 뒤 스태시하세요",
    ),
    (
        "stash.save_first_apply",
        "저장되지 않은 탭이 있습니다. 먼저 저장한 뒤 적용하세요",
    ),
    (
        "stash.list_failed",
        "스태시 목록을 가져오지 못했습니다: {error}",
    ),
    ("stash.op_create", "스태시 생성"),
    ("stash.op_apply", "스태시 적용"),
    ("stash.op_drop", "스태시 삭제"),
    ("cmd.github_gist", "GitHub: Gist로 공유"),
    ("cmd.github_issues", "GitHub: Issue / PR 목록"),
    ("update.button", "업데이트"),
    ("update.available_tip", "새 버전 {version}이(가) 있습니다"),
    ("update.title", "업데이트"),
    (
        "update.available_body",
        "새 버전 {version}을(를) 사용할 수 있습니다 (현재 {current})",
    ),
    ("update.release_notes", "릴리스 노트"),
    ("update.update_now", "지금 업데이트"),
    ("update.later", "나중에"),
    ("update.open_release", "Release 페이지 열기"),
    ("update.downloading", "다운로드 중… {percent}%"),
    ("update.download_failed", "다운로드에 실패했습니다: {error}"),
    (
        "update.check_failed",
        "업데이트 확인에 실패했습니다: {error}",
    ),
    ("update.up_to_date", "최신 버전입니다 ({version})"),
    ("update.checking", "업데이트 확인 중…"),
    (
        "update.no_asset",
        "설치 프로그램을 찾을 수 없습니다. Release 페이지에서 다운로드하세요",
    ),
    (
        "update.save_first",
        "저장하지 않은 탭이 있습니다. 먼저 저장한 뒤 업데이트하세요",
    ),
    (
        "update.zip_downloaded",
        "zip을 다운로드했습니다. 압축을 풀어 덮어쓰세요: {path}",
    ),
    ("update.settings_check", "시작 시 업데이트 확인"),
    (
        "update.settings_check_desc",
        "GitHub Releases에서 새 버전을 확인하고 상단 바에 업데이트 버튼을 표시합니다",
    ),
    ("update.check_now", "지금 확인"),
    ("update.current_version", "현재 버전: {version}"),
    ("update.changelog_tab", "Changelog {version}"),
    (
        "update.installer_starting",
        "설치 프로그램을 시작합니다. SagamiCode가 종료됩니다…",
    ),
    ("cmd.check_updates", "업데이트 확인"),
    ("update.settings_auto", "자동으로 업데이트"),
    (
        "update.settings_auto_desc",
        "새 버전이 있으면 자동으로 다운로드하고 MSI 설치 프로그램을 실행해 업데이트합니다(Windows 전용). 저장되지 않은 탭이나 실행 중인 터미널이 있는 동안은 종료하지 않고 안전해진 뒤 실행합니다",
    ),
    (
        "update.auto_deferred",
        "업데이트 준비가 완료되었습니다. 저장되지 않은 탭이나 실행 중인 터미널이 없어지면 자동으로 설치합니다",
    ),
    ("update.changelog_heading", "Changelog"),
    (
        "update.changelog_subtitle",
        "SagamiCode {version}의 변경 사항",
    ),
    ("settings.file_assoc", "파일 연결"),
    (
        "settings.file_assoc_desc",
        "텍스트 파일(.txt / .md / .rs 등)의 “연결 프로그램” 목록에 SagamiCode를 추가합니다(Windows 전용). 기본 앱은 변경하지 않습니다",
    ),
    ("settings.file_assoc_type_name", "텍스트 파일"),
    (
        "settings.file_assoc_app_desc",
        "git 연동 메모장 / 경량 코드 편집기",
    ),
    ("settings.default_apps_open", "Windows 기본 앱 설정 열기"),
    (
        "settings.default_apps_open_tip",
        "기본 앱 변경은 Windows 설정에서 합니다",
    ),
    (
        "msg.file_assoc_on",
        "파일 연결을 등록했습니다. “연결 프로그램”에서 선택할 수 있습니다",
    ),
    ("msg.file_assoc_off", "파일 연결 등록을 해제했습니다"),
    (
        "msg.file_assoc_failed",
        "파일 연결을 변경할 수 없습니다: {error}",
    ),
    ("find.next", "다음"),
    ("find.next_tip", "다음 일치 항목 (Enter)"),
    ("find.previous", "이전"),
    ("find.previous_tip", "이전 일치 항목 (Shift+Enter)"),
    ("find.case_sensitive", "대/소문자 구분"),
    ("find.close_tip", "찾기 막대 닫기 (Esc)"),
    ("find.replace_next_tip", "현재 일치 항목을 바꾸고 다음으로"),
    ("find.replace_all", "모두 바꾸기"),
    ("find.replace_all_tip", "모든 일치 항목 바꾸기"),
    ("find.options", "검색 옵션"),
    ("find.whole_word", "단어 단위로 검색"),
    ("find.regex", "정규식 사용"),
    ("find.show_replace", "바꾸기 표시"),
    ("find.hide_replace", "바꾸기 숨기기"),
    ("find.invalid_regex", "정규식이 잘못되었습니다"),
    ("find.regex_error", "정규식이 잘못되었습니다: {error}"),
    ("status.untracked", " (추적되지 않음)"),
    (
        "status.source_control_tip",
        "소스 제어 패널 열기/닫기 (Ctrl+Shift+G)",
    ),
    ("status.line_col", "{line}행, {col}열"),
    ("status.char_count", "{count}자"),
    ("status.long_line_limited", "긴 줄이라 표시 제한 중"),
    (
        "msg.settings_save_failed",
        "설정을 저장할 수 없습니다: {error}",
    ),
    (
        "msg.markdown_preview_md_only",
        "Markdown 미리 보기는 .md 파일에서 사용할 수 있습니다",
    ),
    (
        "msg.comment_unknown",
        "이 확장자의 주석 기호를 알 수 없습니다",
    ),
    ("msg.autosaved", "자동 저장했습니다({count}개)"),
    ("msg.opened", "열었습니다: {path}"),
    ("msg.loading_path", "불러오는 중…: {path}"),
    ("msg.open_failed", "열 수 없습니다: {path} ({error})"),
    (
        "msg.loading_wait_save",
        "불러오는 중입니다. 완료된 후 저장해 주세요",
    ),
    ("msg.save_failed", "저장할 수 없습니다: {error}"),
    ("msg.saved", "저장했습니다: {path}"),
    ("msg.saved_with_message", "저장했습니다: {path} / {message}"),
    (
        "msg.saved_commit_failed",
        "저장했습니다(git 커밋 실패: {error})",
    ),
    (
        "msg.file_deleted",
        "파일이 삭제되었습니다: {path}(저장하면 다시 생성됩니다)",
    ),
    (
        "msg.reload_failed",
        "다시 불러올 수 없습니다: {path} ({error})",
    ),
    (
        "msg.external_reloaded",
        "외부 변경을 다시 불러왔습니다: {path}",
    ),
    (
        "msg.keep_own_changes",
        "내 변경을 유지합니다(저장하면 덮어씁니다)",
    ),
    ("msg.syntax_highlight_state", "구문 강조: {state}"),
    ("msg.animations_state", "애니메이션: {state}"),
    ("msg.minimap_state", "미니맵: {state}"),
    ("msg.indent_guides_state", "들여쓰기 가이드: {state}"),
    ("msg.found_line", "찾았습니다: {line}행"),
    ("msg.not_found", "찾을 수 없습니다: {query}"),
    ("msg.replaced_count", "{count}개를 바꿨습니다"),
    (
        "msg.open_file_for_history",
        "파일을 연 후 기록을 확인해 주세요",
    ),
    ("msg.fetching_history", "기록을 가져오는 중…"),
    ("msg.no_commit_history", "커밋 기록이 없습니다"),
    ("msg.history_failed", "기록을 가져올 수 없습니다: {error}"),
    ("msg.open_file_for_preview", "파일을 연 후 미리 봐 주세요"),
    ("msg.fetching_old_version", "이전 버전을 가져오는 중…"),
    (
        "msg.old_version_failed",
        "이전 버전을 가져올 수 없습니다: {error}",
    ),
    (
        "msg.restored_version",
        "{version} 버전으로 되돌렸습니다(저장되지 않음)",
    ),
    ("msg.open_file_first", "파일을 먼저 열어 주세요"),
    ("msg.running", "{label} 실행 중…"),
    ("msg.done", "완료"),
    ("msg.label_done", "{label} 완료"),
    ("msg.label_failed", "{label} 실패: {error}"),
    ("msg.unknown_error", "알 수 없는 오류"),
    ("msg.enter_commit_message", "커밋 메시지를 입력해 주세요"),
    ("msg.no_changes_to_commit", "커밋할 변경이 없습니다"),
    (
        "msg.committed_push_failed",
        "{committed}(push 실패: {error})",
    ),
    ("msg.committed_synced", "{committed} / 동기화: {synced}"),
    (
        "msg.committed_sync_failed",
        "{committed}(동기화 실패: {error})",
    ),
    ("msg.stage", "스테이지"),
    ("msg.unstage", "스테이지 해제"),
    ("msg.discard_changes", "변경 취소"),
    ("msg.fetching_diff", "차이를 가져오는 중…"),
    ("msg.diff_title", "차이: {path}"),
    ("msg.no_diff", "(차이가 없습니다)"),
    ("msg.diff_failed", "차이를 가져올 수 없습니다: {error}"),
    (
        "msg.file_missing_deleted",
        "파일이 없습니다(삭제됨): {path}",
    ),
    ("msg.session_restored", "이전 탭을 복원했습니다"),
    ("msg.recovered_note", "복구된 메모"),
    (
        "msg.recovered_notes",
        "저장되지 않은 메모 {count}개를 복구했습니다",
    ),
    ("dialog.unsaved_title", "저장되지 않은 변경"),
    (
        "dialog.unsaved_close",
        "'{title}'에 저장되지 않은 변경이 있습니다. 저장하시겠습니까?",
    ),
    (
        "dialog.unsaved_quit",
        "저장되지 않은 변경이 있습니다. 모두 저장하고 종료하시겠습니까?",
    ),
    ("dialog.quit_terminal_title", "실행 중인 터미널"),
    (
        "dialog.quit_terminal_body",
        "실행 중인 터미널이 있습니다. 종료하면 프로세스도 종료됩니다. 종료할까요?",
    ),
    (
        "dialog.quit_terminal_note",
        "실행 중인 터미널도 종료됩니다.",
    ),
    ("dialog.dont_show_again", "다음부터 표시하지 않음"),
    ("dialog.save", "저장"),
    (
        "dialog.choose_save_location_close",
        "저장 위치를 선택한 후 닫아 주세요",
    ),
    (
        "dialog.untitled_choose_location",
        "이름이 지정되지 않은 탭이 있습니다. 저장 위치를 선택해 주세요",
    ),
    ("dialog.dont_save", "저장 안 함"),
    ("dialog.recovery_title", "저장되지 않은 메모 복구"),
    (
        "dialog.recovery_body",
        "지난번에 저장되지 않은 메모가 남아 있습니다. 복구하시겠습니까?",
    ),
    ("dialog.recover", "복구"),
    ("dialog.discard", "버리기"),
    ("dialog.recent_opened", "최근에 연 파일"),
    ("dialog.none_yet", "(아직 없습니다)"),
    ("dialog.file_history_hint", "파일 기록(클릭하여 미리 보기)"),
    ("dialog.close_history_panel", "기록 패널 닫기"),
    ("dialog.restore_this_version", "이 버전으로 되돌리기"),
    ("dialog.close_preview", "미리 보기 닫기"),
    (
        "dialog.discard_confirm",
        "'{path}'의 변경을 버리시겠습니까? 이 작업은 되돌릴 수 없습니다.",
    ),
    (
        "dialog.diff_truncated",
        "…전체 {total}행 중 {shown}행까지 표시",
    ),
    ("dialog.external_changed_title", "외부에서 변경되었습니다"),
    (
        "dialog.external_changed_body",
        "'{title}'이(가) 다른 앱이나 git pull 등으로 변경되었고, 저장되지 않은 변경이 있습니다. 어떻게 하시겠습니까?",
    ),
    ("dialog.reload", "다시 불러오기"),
    ("dialog.keep_mine", "내 변경 유지"),
    ("settings.general", "일반"),
    ("settings.git", "Git 연동"),
    ("settings.about", "정보"),
    ("settings.appearance", "모양"),
    ("settings.editor", "편집기"),
    ("settings.terminal", "터미널"),
    ("settings.appearance_tip", "테마·강조 색상·애니메이션 설정"),
    ("settings.editor_tip", "글꼴·자동 줄 바꿈·미니맵 등의 설정"),
    ("settings.github_tip", "GitHub 로그인 설정"),
    ("settings.terminal_tip", "터미널 셸 설정"),
    ("settings.update_tip", "업데이트 확인 설정"),
    ("settings.search_placeholder", "설정 검색…"),
    (
        "settings.search_no_results",
        "“{query}”와(과) 일치하는 설정이 없습니다",
    ),
    ("settings.general_tip", "언어, 저장, 세션 등 설정"),
    ("settings.git_tip", "자동 커밋 등 설정"),
    ("settings.about_tip", "앱 정보"),
    ("settings.set_to", "{label}(으)로 설정"),
    ("settings.language", "언어"),
    ("settings.language_desc", "UI 표시 언어(바로 전환됩니다)"),
    ("settings.language_system", "시스템 따르기"),
    (
        "settings.dark_theme_desc",
        "끄면 라이트 테마(Windows 11 Fluent 스타일)",
    ),
    ("settings.accent_color", "강조 색상"),
    (
        "settings.accent_color_desc",
        "버튼, 선택 영역, 커서 등의 색상(바로 전환됩니다)",
    ),
    ("settings.accent_blue", "파랑"),
    ("settings.accent_green", "초록"),
    ("settings.accent_purple", "보라"),
    ("settings.accent_pink", "분홍"),
    ("settings.accent_orange", "주황"),
    ("settings.accent_teal", "청록"),
    ("settings.accent_custom", "사용자 지정"),
    (
        "settings.accent_custom_hint",
        "#RRGGBB 형식으로 입력하고 Enter(명도는 자동 조정)",
    ),
    ("settings.accent_apply", "적용"),
    (
        "settings.accent_invalid",
        "#RRGGBB 형식으로 입력하세요(예: #7c3aed)",
    ),
    ("settings.font_size", "글꼴 크기"),
    ("settings.font_size_desc", "편집기 글자 크기"),
    ("settings.line_numbers_desc", "왼쪽에 줄 번호 표시"),
    (
        "settings.syntax_highlight_desc",
        "코드와 설정 파일의 키워드, 문자열, 주석 등을 색으로 구분",
    ),
    (
        "settings.animations_desc",
        "패널, 메뉴, 대화 상자의 열기/닫기에 부드러운 움직임 적용",
    ),
    (
        "settings.minimap_desc",
        "편집기 오른쪽 끝에 파일 전체의 축소 표시를 보여줍니다(클릭/드래그로 스크롤)",
    ),
    (
        "settings.indent_guides_desc",
        "들여쓰기 단계마다 세로선을 표시합니다(커서 줄의 블록은 조금 진하게 표시)",
    ),
    (
        "settings.word_wrap_desc",
        "긴 줄을 편집기 너비로 줄 바꿈해 표시합니다(끄면 가로 스크롤)",
    ),
    ("settings.restore_session", "이전 탭 복원"),
    (
        "settings.restore_session_desc",
        "시작 시 이전에 열었던 파일, 제목 없는 메모, 커서 위치 복원",
    ),
    ("settings.autosave", "자동 저장"),
    (
        "settings.autosave_desc",
        "파일이 있는 탭을 주기적으로 저장( git 커밋은 하지 않음)",
    ),
    ("settings.autosave_interval", "자동 저장 간격"),
    ("settings.seconds", "초"),
    ("settings.autosave_interval_desc", "자동 저장 간격"),
    ("settings.seconds_30", "30초"),
    ("settings.seconds_60", "60초"),
    ("settings.minutes_5", "5분"),
    ("settings.save_encoding", "저장 시 문자 인코딩"),
    (
        "settings.save_encoding_desc",
        "새 파일과 현재 탭에 적용(열린 파일은 판정 결과 유지)",
    ),
    ("settings.git_auto_commit", "저장 시 자동 커밋"),
    (
        "settings.git_auto_commit_desc",
        "git 저장소 내 파일을 수동 저장할 때 그 파일만 커밋",
    ),
    ("settings.git_about_title", "Git 연동에 대해"),
    (
        "settings.git_about_body",
        "저장소 내 파일에서는 상태 표시줄에 브랜치와 변경 상태가, 왼쪽 끝에 지난 커밋과의 차이(녹색=추가, 노란색=변경, 빨간색=삭제)가 표시됩니다. 왼쪽 끝의 브랜치 아이콘(또는 보기 메뉴, Ctrl+Shift+G)으로 여는 소스 제어 패널에서 스테이지, 커밋, 동기화(pull / push), 변경 파일의 차이 확인, 커밋 그래프 열람을 할 수 있습니다. '파일 기록'으로 이전 버전 미리 보기와 복원도 가능합니다. 인증은 git의 credential helper에 맡깁니다. git이 없는 환경에서는 일반 메모장으로 동작합니다.",
    ),
    (
        "settings.about_body",
        "git 연동 메모장. Rust + GPUI로 제작. 아이콘은 Google Material Symbols(Apache-2.0).",
    ),
    ("settings.close_tip", "설정 닫기"),
    ("scm.updating", "업데이트 중…"),
    (
        "scm.open_file_hint",
        "파일을 열면 그 파일이 속한 저장소를 표시합니다.",
    ),
    (
        "scm.no_repository",
        "저장소가 없습니다. 이 파일은 git 저장소 밖에 있습니다.",
    ),
    (
        "scm.commit_placeholder",
        "메시지(Ctrl+Enter로 \"{branch}\"에 커밋)",
    ),
    ("scm.commit_staged_tip", "스테이지된 변경 커밋(Ctrl+Enter)"),
    ("scm.running", "실행 중…"),
    ("scm.commit_push_sync_tip", "커밋하고 푸시/동기화"),
    ("scm.commit_and_push", "커밋하고 푸시"),
    ("scm.commit_and_sync", "커밋하고 동기화"),
    ("scm.staged_changes", "스테이지된 변경"),
    ("scm.changes", "변경"),
    ("scm.no_changes", "변경이 없습니다"),
    ("scm.history_graph", "기록 그래프"),
    ("scm.sync_tip", "동기화(pull 후 push)"),
    ("scm.pull_tip", "풀(원격 변경 가져오기)"),
    ("scm.push_tip", "푸시(커밋을 원격으로 보내기)"),
    ("scm.open_file_tip", "파일 열기"),
    ("diff.tab_title", "{name} (차이)"),
    ("diff.tab_title_staged", "{name} (스테이지된 차이)"),
    ("diff.readonly", "읽기 전용"),
    ("diff.open_file", "파일 열기"),
    ("image.fit", "맞춤"),
    ("image.fit_tip", "표시 영역에 맞추기"),
    ("image.actual_tip", "실제 크기 (100%)"),
    ("image.zoom_in_tip", "확대"),
    ("image.zoom_out_tip", "축소"),
    ("image.readonly", "읽기 전용"),
    (
        "msg.image_invalid",
        "이미지로 열 수 없습니다 (형식이 다르거나 손상됨): {path}",
    ),
    (
        "msg.image_dimensions_too_large",
        "이미지 크기가 너무 커서 열 수 없습니다: {path}",
    ),
    ("msg.image_readonly", "이미지 미리보기는 읽기 전용입니다"),
    (
        "dialog_filter.image_files",
        "이미지 파일 (*.png; *.jpg; *.jpeg; *.gif; *.webp; *.bmp; *.svg; *.ico)",
    ),
    (
        "dialog_filter.text_and_image_files",
        "텍스트／이미지 파일 (*.txt; *.md; *.log; *.csv; *.json; *.toml; *.rs; *.py; *.ini; *.xml; *.html; *.css; *.js; *.ts; *.png; *.jpg; *.jpeg; *.gif; *.webp; *.bmp; *.svg; *.ico)",
    ),
    ("scm.discard_change", "변경 버리기"),
    ("scm.unstage_change", "스테이지 취소"),
    ("scm.stage_change", "변경 스테이지"),
    (
        "scm.preview_commit_tip",
        "현재 파일을 이 커밋 내용으로 미리 보기",
    ),
    ("scm.preview_version", "현재 파일을 이 버전으로 미리 보기"),
    ("explorer.new_file_name", "새 파일 이름"),
    ("explorer.new_folder_name", "새 폴더 이름"),
    ("explorer.new_name", "새 이름"),
    ("explorer.root_changed", "탐색기 루트를 변경했습니다"),
    ("explorer.invalid_name", "이름이 올바르지 않습니다"),
    ("explorer.create_failed", "만들 수 없습니다: {error}"),
    ("explorer.folder_created", "폴더를 만들었습니다: {name}"),
    ("explorer.renamed", "이름을 변경했습니다: {name}"),
    (
        "explorer.rename_failed",
        "이름을 변경할 수 없습니다: {error}",
    ),
    ("explorer.deleted", "삭제했습니다: {name}"),
    ("explorer.delete_failed", "삭제할 수 없습니다: {error}"),
    ("explorer.new_file_at_root", "루트에 새 파일 만들기"),
    ("explorer.new_folder_at_root", "루트에 새 폴더 만들기"),
    ("explorer.open_another_folder", "다른 폴더 열기"),
    ("explorer.collapse_all", "모두 접기"),
    ("common.new_project", "새 프로젝트 만들기"),
    ("project.title", "새 프로젝트 만들기"),
    ("project.name", "프로젝트 이름"),
    ("project.name_placeholder", "my-project"),
    ("project.location", "위치"),
    ("project.choose_location", "선택"),
    ("project.target_path", "생성 위치: {path}"),
    ("project.template", "템플릿"),
    ("project.language", "언어"),
    ("project.git_create", "Git 저장소도 만들기"),
    (
        "project.git_create_desc",
        "git init을 실행하고 언어별 .gitignore와 README.md를 만듭니다",
    ),
    ("project.template_empty", "빈 폴더"),
    ("project.template_empty_desc", "폴더만 만듭니다"),
    ("project.template_rust", "Rust"),
    (
        "project.template_rust_desc",
        "Cargo.toml과 src/main.rs를 만듭니다",
    ),
    ("project.template_git", "Git 저장소"),
    (
        "project.template_git_desc",
        "git init을 실행하고 README.md와 .gitignore를 만듭니다",
    ),
    ("project.template_rust_git", "Rust + Git"),
    (
        "project.template_rust_git_desc",
        "Rust 프로젝트를 만들고 git init을 실행합니다",
    ),
    ("project.create", "만들기"),
    ("project.creating", "만드는 중…"),
    ("project.created", "프로젝트를 만들었습니다: {name}"),
    (
        "project.error_invalid_name",
        "프로젝트 이름이 잘못되었습니다(비어 있거나 사용할 수 없는 문자가 포함됨)",
    ),
    (
        "project.error_parent_missing",
        "대상 폴더가 없습니다. 위치를 다시 선택하세요",
    ),
    (
        "project.error_exists_not_empty",
        "같은 이름의 폴더가 이미 있고 비어 있지 않습니다. 덮어쓰지 않습니다",
    ),
    (
        "project.error_exists_file",
        "같은 이름의 파일이 이미 있습니다",
    ),
    ("project.error_create_failed", "만들 수 없습니다: {error}"),
    (
        "project.git_init_failed",
        "프로젝트는 만들었지만 git init에 실패했습니다: {error}",
    ),
    (
        "explorer.open_folder_hint",
        "폴더를 열면 파일 트리를 표시합니다.",
    ),
    ("explorer.truncated", "처음 {count}개만 표시하고 있습니다"),
    ("explorer.input_hint", "{label}(Enter로 확정, Esc로 취소)"),
    ("explorer.new_file", "새 파일"),
    ("explorer.new_folder", "새 폴더"),
    ("explorer.make_root", "이 폴더를 루트로 설정"),
    ("explorer.reveal", "탐색기에서 표시"),
    ("explorer.rename", "이름 변경"),
    ("explorer.delete_folder_q", "폴더를 삭제하시겠습니까?"),
    ("explorer.delete_file_q", "파일을 삭제하시겠습니까?"),
    (
        "explorer.delete_confirm",
        "'{name}'을(를) 완전히 삭제합니다. 되돌릴 수 없습니다.",
    ),
    (
        "dialog_filter.text_files",
        "텍스트 파일 (*.txt; *.md; *.log; *.csv; *.json; *.toml; *.rs; *.py; *.ini; *.xml; *.html; *.css; *.js; *.ts)",
    ),
    ("dialog_filter.all_files", "모든 파일 (*.*)"),
    ("dialog_filter.open_text", "텍스트 파일 열기"),
    ("dialog_filter.text_txt", "텍스트 파일 (*.txt)"),
    ("preview.empty_document", "(빈 문서)"),
    ("preview.image", "이미지: {alt}"),
    (
        "preview.link_not_found",
        "링크 대상을 찾을 수 없습니다: {url}",
    ),
    ("preview.alert_note", "참고"),
    ("preview.alert_tip", "팁"),
    ("preview.alert_important", "중요"),
    ("preview.alert_warning", "경고"),
    ("preview.alert_caution", "주의"),
    ("gitmsg.not_a_repository", "Git 저장소 내부가 아닙니다"),
    ("gitmsg.no_changes", "변경 없음"),
    ("gitmsg.committed_hash", "커밋했습니다: {hash}"),
    ("gitmsg.committed", "커밋했습니다"),
    ("gitmsg.file_not_in_commit", "지정한 커밋에 파일이 없습니다"),
    (
        "gitmsg.binary_cannot_show",
        "바이너리 파일이라 표시할 수 없습니다",
    ),
    (
        "gitmsg.not_utf8_cannot_show",
        "UTF-8 텍스트가 아니라 표시할 수 없습니다",
    ),
    ("gitmsg.push_done", "push가 완료되었습니다"),
    ("gitmsg.pull_done", "pull이 완료되었습니다"),
    ("gitmsg.branch_switched", "브랜치를 전환했습니다: {name}"),
    ("gitmsg.branch_created", "브랜치를 생성했습니다: {name}"),
    (
        "gitmsg.branch_exists",
        "같은 이름의 브랜치가 이미 있습니다: {name}",
    ),
    ("gitmsg.branch_invalid", "잘못된 브랜치 이름입니다: {name}"),
    (
        "gitmsg.branch_conflict",
        "작업 트리 변경과 충돌해 전환할 수 없습니다. 변경을 커밋하거나 스태시한 뒤 다시 시도하세요: {detail}",
    ),
    (
        "gitmsg.branch_switch_failed",
        "브랜치를 전환할 수 없습니다: {detail}",
    ),
    (
        "gitmsg.branch_list_failed",
        "브랜치 목록을 가져오지 못했습니다: {detail}",
    ),
    ("gitmsg.stash_created", "변경 사항을 스태시에 보관했습니다"),
    (
        "gitmsg.stash_created_message",
        "변경 사항을 스태시에 보관했습니다: {message}",
    ),
    ("gitmsg.stash_applied", "스태시를 적용했습니다: {reference}"),
    (
        "gitmsg.stash_popped",
        "스태시를 적용하고 삭제했습니다: {reference}",
    ),
    ("gitmsg.stash_dropped", "스태시를 삭제했습니다: {reference}"),
    ("gitmsg.stash_no_changes", "스태시할 변경 사항이 없습니다"),
    (
        "gitmsg.stash_no_changes_hint",
        "스태시할 변경 사항이 없습니다(추적되지 않은 파일만 있다면 「추적되지 않은 파일 포함」을 켜세요)",
    ),
    (
        "gitmsg.stash_invalid_reference",
        "잘못된 스태시 참조입니다: {reference}",
    ),
    (
        "gitmsg.stash_not_found",
        "스태시를 찾을 수 없습니다(이미 삭제/적용되었을 수 있습니다): {reference}",
    ),
    (
        "gitmsg.stash_stale",
        "스태시 목록이 오래되었습니다({reference}의 내용이 바뀌었습니다). 목록을 새로고침한 뒤 다시 시도하세요",
    ),
    (
        "gitmsg.stash_unborn_create",
        "첫 커밋 전에는 스태시를 만들 수 없습니다",
    ),
    (
        "gitmsg.stash_unborn_apply",
        "첫 커밋 전에는 스태시를 적용할 수 없습니다",
    ),
    (
        "gitmsg.stash_message_invalid",
        "스태시 메시지가 너무 길거나 줄바꿈/제어 문자를 포함합니다",
    ),
    (
        "gitmsg.stash_operation_in_progress",
        "{op} 진행 중이라 스태시를 조작할 수 없습니다(작업을 완료/중단한 뒤에 하세요)",
    ),
    (
        "gitmsg.stash_unmerged",
        "해결되지 않은 충돌이 있어 스태시를 조작할 수 없습니다(충돌을 해결한 뒤에 하세요)",
    ),
    (
        "gitmsg.stash_conflict",
        "충돌이 발생해 스태시를 적용하지 못했습니다. 충돌 마커가 있는 파일을 해결하세요({reference}은(는) 삭제되지 않고 남아 있습니다)",
    ),
    (
        "gitmsg.stash_worktree_conflict",
        "작업 트리 변경 사항과 충돌해 스태시를 적용하지 못했습니다(변경 사항도 스태시도 그대로 남아 있습니다. 변경 사항을 커밋하거나 스태시한 뒤 다시 시도하세요)",
    ),
    (
        "gitmsg.stash_untracked_exists",
        "추적되지 않은 파일이 이미 있어 스태시 안의 추적되지 않은 파일을 복원하지 못했습니다(기존 파일은 덮어쓰지 않았고 스태시도 남아 있습니다. 추적 파일의 변경만 적용되었을 수 있습니다)",
    ),
    (
        "gitmsg.stash_apply_failed",
        "스태시를 적용하지 못했습니다(스태시는 남아 있습니다)",
    ),
    ("gitmsg.stash_create_failed", "스태시를 만들지 못했습니다"),
    ("gitmsg.stash_drop_failed", "스태시를 삭제하지 못했습니다"),
    (
        "gitmsg.stash_list_failed",
        "스태시 목록을 가져오지 못했습니다: {detail}",
    ),
    ("gitmsg.staged", "스테이지했습니다: {path}"),
    ("gitmsg.unstaged", "스테이지를 해제했습니다: {path}"),
    (
        "gitmsg.conflict_cannot_discard",
        "충돌 중이라 버릴 수 없습니다: {path}",
    ),
    (
        "gitmsg.deleted_untracked",
        "추적되지 않은 파일을 삭제했습니다: {path}",
    ),
    ("gitmsg.discarded", "변경을 버렸습니다: {path}"),
    (
        "gitmsg.cannot_discard_directory",
        "디렉터리는 버릴 수 없습니다: {path}",
    ),
    (
        "gitmsg.no_discardable_changes",
        "버릴 수 있는 변경이 없습니다: {path}",
    ),
    ("gitmsg.empty_commit_message", "커밋 메시지가 비어 있습니다"),
    (
        "gitmsg.resolve_conflicts_first",
        "충돌을 해결한 후 커밋해 주세요",
    ),
    ("gitmsg.pull_failed", "pull에 실패했습니다"),
    ("gitmsg.pull_failed_detail", "pull에 실패했습니다: {detail}"),
    ("gitmsg.push_failed_detail", "push에 실패했습니다: {detail}"),
    ("gitmsg.read_failed", "파일을 읽을 수 없습니다: {error}"),
    (
        "gitmsg.binary_diff",
        "바이너리 파일이라 차이를 표시할 수 없습니다",
    ),
    ("gitmsg.specify_file", "파일을 지정해 주세요"),
    ("gitmsg.command_failed", "git {command} 실패: {detail}"),
    (
        "gitmsg.command_failed_code",
        "git {command} 실패: {detail} (종료 코드 {code})",
    ),
    (
        "gitmsg.command_timeout",
        "git {command} 시간 초과({seconds}초)",
    ),
    ("gitmsg.exit_code", "종료 코드 {code}"),
    (
        "gitmsg.discarded_worktree",
        "작업 트리 변경을 버렸습니다(스테이징된 변경은 남습니다): {path}",
    ),
    (
        "gitmsg.discarded_staged",
        "스테이징된 변경을 버렸습니다(작업 트리는 남습니다): {path}",
    ),
    (
        "gitmsg.deleted_recreated",
        "다시 만들어진 파일을 삭제했습니다(스테이징된 변경은 남습니다): {path}",
    ),
    (
        "gitmsg.no_worktree_changes",
        "버릴 수 있는 작업 트리 변경이 없습니다: {path}",
    ),
    (
        "gitmsg.no_staged_changes",
        "스테이징된 변경이 없습니다: {path}",
    ),
    (
        "dialog.reload_unsaved_body",
        "“{title}”에 저장되지 않은 변경이 있습니다. 다시 읽으면 사라집니다. 그래도 다시 읽을까요?",
    ),
    ("dialog.commit_all_title", "모든 변경 커밋"),
    (
        "dialog.commit_all_body",
        "스테이징된 변경이 없습니다. 추적되지 않은 파일과 삭제를 포함한 모든 변경({count}건)을 스테이징하고 커밋할까요?",
    ),
    ("dialog.commit_all", "모두 커밋"),
    (
        "scm.commit_all_tip",
        "스테이징된 변경이 없어 추적되지 않은 파일과 삭제를 포함한 모든 변경을 커밋합니다(확인 있음)",
    ),
    (
        "dialog.discard_untracked",
        "“{path}”은(는) 추적되지 않은 파일입니다. 버리면 파일 자체가 삭제되며 되돌릴 수 없습니다. 삭제할까요?",
    ),
    (
        "dialog.discard_staged_new",
        "“{path}”은(는) 새로 스테이징된 파일입니다. 버리면 인덱스에서 제거되고 파일 자체도 삭제됩니다. 되돌릴 수 없습니다.",
    ),
    (
        "dialog.discard_tracked",
        "“{path}”의 스테이징된 변경과 스테이징되지 않은 변경을 모두 HEAD 상태로 되돌립니다. 되돌릴 수 없습니다.",
    ),
    (
        "dialog.discard_worktree",
        "“{path}”의 스테이징되지 않은 변경만 버립니다(스테이징된 변경은 남습니다). 되돌릴 수 없습니다.",
    ),
    (
        "msg.external_changed_save_blocked",
        "파일이 외부에서 변경되어 저장을 취소했습니다: {path}",
    ),
    (
        "msg.encoding_lossy_blocked",
        "{encoding}(으)로 표현할 수 없는 문자가 있어 저장을 취소했습니다. 인코딩을 UTF-8로 바꾸세요.",
    ),
    (
        "msg.binary_refused",
        "바이너리 또는 UTF-16 파일은 열 수 없습니다(내용 손상 방지): {path}",
    ),
    (
        "msg.file_too_large",
        "파일이 너무 커서 열 수 없습니다(상한 {limit}MB): {path}",
    ),
    ("msg.dialog_failed", "파일 대화상자를 열 수 없습니다"),
    ("msg.already_open", "이미 열려 있습니다: {path}"),
    (
        "msg.another_instance",
        "다른 SagamiCode가 실행 중일 수 있습니다. 세션을 덮어쓰지 않도록 주의하세요.",
    ),
    (
        "msg.reload_blocked_dirty",
        "저장되지 않은 변경이 있어 다시 읽기를 취소했습니다",
    ),
    (
        "msg.save_as_other_tab",
        "저장 대상이 다른 탭에 열려 있어 취소했습니다: {path}",
    ),
    (
        "explorer.deleted_dirty_tabs",
        "삭제했습니다. 저장되지 않은 탭 {count}개의 내용은 유지됩니다(저장하면 다시 생성됩니다)",
    ),
    (
        "explorer.delete_confirm_dirty",
        "“{name}”을(를) 완전히 삭제합니다. 저장되지 않은 탭 {count}개의 내용은 유지되지만 파일은 복구할 수 없습니다.",
    ),
    (
        "explorer.truncated_rows",
        "행 수 상한 때문에 일부만 표시합니다",
    ),
    ("preview.anchor_not_found", "제목을 찾을 수 없습니다: {url}"),
    (
        "project.error_path_too_long",
        "프로젝트 이름 또는 대상 경로가 너무 깁니다",
    ),
    (
        "msg.encoding_changed_dirty",
        "인코딩을 변경했습니다(저장되지 않음)",
    ),
    (
        "msg.session_write_failed",
        "세션을 저장할 수 없습니다: {error}",
    ),
    ("setup.title", "설정"),
    ("setup.welcome_title", "SagamiCode에 오신 것을 환영합니다"),
    (
        "setup.welcome_desc",
        "git 연동 메모장／경량 코드 편집기입니다. 먼저 표시 언어를 선택하세요(나중에 설정에서 변경할 수 있습니다).",
    ),
    ("setup.step_of", "{current} / {total}"),
    ("setup.back", "이전"),
    ("setup.next", "다음"),
    ("setup.skip", "건너뛰기"),
    ("setup.finish", "시작하기"),
    ("setup.appearance_title", "모양"),
    (
        "setup.appearance_desc",
        "테마, 강조 색상, 편집기 글꼴 크기를 선택하세요.",
    ),
    ("setup.theme_light", "라이트"),
    ("setup.theme_dark", "다크"),
    ("setup.font_preview", "가나다라마 ABC abc 0123"),
    ("setup.editor_title", "편집기"),
    (
        "setup.editor_desc",
        "취향에 맞게 켜거나 끄세요(나중에 설정에서 변경할 수 있습니다).",
    ),
    (
        "setup.github_desc",
        "연결하면 아바타 표시, pull / push 인증, Gist 공유, Issue / PR 목록을 사용할 수 있습니다. 선택 사항이니 건너뛰어도 됩니다.",
    ),
    (
        "setup.file_assoc_note",
        "선택 사항입니다. 켜면 텍스트 파일의 '연결 프로그램' 후보에 SagamiCode가 추가됩니다(기본 앱은 변경되지 않습니다).",
    ),
    ("setup.done_title", "준비가 완료되었습니다"),
    (
        "setup.done_desc",
        "이 설정은 설정 화면에서 언제든 변경할 수 있으며, 거기서 이 설정을 다시 실행할 수도 있습니다.",
    ),
    ("setup.reopen", "설정 다시 실행"),
    (
        "setup.reopen_desc",
        "첫 실행 설정(언어, 테마, GitHub 연동 등)을 다시 표시합니다",
    ),
    ("setup.close_tip", "설정 닫기(완료로 처리됩니다)"),
];

/// 全言語のテーブル（言語, テーブル）。
const TABLES: [(Language, Table); 4] = [
    (Language::Japanese, JA),
    (Language::English, EN),
    (Language::SimplifiedChinese, ZH_CN),
    (Language::Korean, KO),
];

fn translator() -> &'static RwLock<Translator<'static>> {
    static TRANSLATOR: OnceLock<RwLock<Translator<'static>>> = OnceLock::new();
    TRANSLATOR.get_or_init(|| {
        let mut translator = Translator::new(detect_system_language());
        for (language, table) in TABLES {
            translator.register(language, table);
        }
        RwLock::new(translator)
    })
}

/// 現在の言語でキーを引く（無ければ英語 → キー自体）。
pub fn t(key: &'static str) -> &'static str {
    translator().read().unwrap().t(key)
}

/// キーを引いて `{name}` パラメータを埋め込む。
pub fn tf(key: &'static str, params: &[(&str, &str)]) -> String {
    translator().read().unwrap().tf(key, params)
}

/// 特定言語でキーを引く（コマンドパレットの多言語検索用）。
pub fn lookup_in(language: Language, key: &str) -> Option<&'static str> {
    translator().read().unwrap().lookup_in(language, key)
}

/// 現在の表示言語。
pub fn current_language() -> Language {
    translator().read().unwrap().language()
}

/// 表示言語を切り替える（即時反映）。
pub fn set_language(language: Language) {
    translator().write().unwrap().set_language(language);
}

/// 設定値（"system" / "ja" / "en" / "zh-CN" / "ko"）から表示言語を決めて切り替える。
/// 実際に適用された言語を返す。
pub fn apply_language_pref(pref: &str) -> Language {
    let language = if pref == "system" {
        detect_system_language()
    } else {
        Language::from_code(pref).unwrap_or_else(detect_system_language)
    };
    set_language(language);
    language
}

/// gitクレートの操作名（`operation_in_progress` の戻り値）を現在の言語にする。
/// 未知の名前はそのまま返す。
fn localize_operation_name(op: &str) -> &str {
    match (current_language(), op) {
        (Language::Japanese, _) => op,
        (Language::English, "マージ") => "a merge",
        (Language::English, "リベース") => "a rebase",
        (Language::English, "リベース／am") => "a rebase/am",
        (Language::English, "sequencer操作") => "a sequencer operation",
        (Language::SimplifiedChinese, "マージ") => "合并",
        (Language::SimplifiedChinese, "リベース") => "变基",
        (Language::SimplifiedChinese, "リベース／am") => "变基/am",
        (Language::SimplifiedChinese, "sequencer操作") => "sequencer 操作",
        (Language::Korean, "マージ") => "병합",
        (Language::Korean, "リベース") => "리베이스",
        (Language::Korean, "リベース／am") => "리베이스/am",
        (Language::Korean, "sequencer操作") => "sequencer 작업",
        // cherry-pick / revert / bisect は各言語とも英語表記のまま
        _ => op,
    }
}

/// gitクレートが返す日本語メッセージを現在の言語に置き換える。
///
/// gitクレートはUI言語を知らない（依存を増やさない）ため、既知の
/// メッセージ（`gitmsg.*` キーの日本語文）だけをここで対応付ける。
/// 未知の文字列（gitコマンド自体の出力など。LC_ALL=C 固定なので
/// 英語で返る）はそのまま返す。コマンド名・終了コード付きの
/// 失敗メッセージ（`git push が失敗しました: fatal: …（終了コード 128）`）
/// は包んでいる日本語部分だけを置き換え、git 自体の出力は残す。
pub fn localize_git_message(message: &str) -> String {
    // 複数行（sync の "pull: …\npush: …" やエラー要約）は行ごとに
    if message.contains('\n') {
        return message
            .lines()
            .map(localize_git_message)
            .collect::<Vec<_>>()
            .join("\n");
    }
    // sync 成功時の "pull: pullが完了しました" 形式
    for prefix in ["pull: ", "push: "] {
        if let Some(rest) = message.strip_prefix(prefix) {
            return format!("{prefix}{}", localize_git_message(rest));
        }
    }
    if let Some(localized) = localize_git_command_failure(message) {
        return localized;
    }
    // 長いテンプレートから照合する（「コミットしました: {hash}」を
    // 「コミットしました」より先に当てるため）
    let mut keys: Vec<&'static str> = JA
        .iter()
        .map(|(key, _)| *key)
        .filter(|key| key.starts_with("gitmsg."))
        .collect();
    keys.sort_by_key(|key| {
        std::cmp::Reverse(lookup_in(Language::Japanese, key).map_or(0, str::len))
    });
    for key in keys {
        let Some(template) = lookup_in(Language::Japanese, key) else {
            continue;
        };
        if let Some((prefix, suffix)) = template.split_once('{') {
            let Some((name, suffix)) = suffix.split_once('}') else {
                continue;
            };
            // プレースホルダが2つあるテンプレート（command_failed 等）は
            // 上の専用パースで扱うので、ここでは照合しない
            if suffix.contains('{') {
                continue;
            }
            if let Some(value) = message
                .strip_prefix(prefix)
                .and_then(|rest| rest.strip_suffix(suffix))
            {
                // detail / error の中身も git メッセージなら再帰的に訳す
                // （"pullに失敗しました: git pull が失敗しました: …" 等）
                // op は git クレート側の操作名（マージ等）を訳す
                let value = if matches!(name, "detail" | "error") {
                    localize_git_message(value)
                } else if name == "op" {
                    localize_operation_name(value).to_string()
                } else {
                    value.to_string()
                };
                return tf(key, &[(name, &value)]);
            }
        } else if message == template {
            return t(key).to_string();
        }
    }
    message.to_string()
}

/// `git {command} が失敗しました: {detail}（終了コード {code}）` /
/// `git {command} がタイムアウトしました（{seconds}秒）` 形式の置き換え。
/// detail（git 自体の英語出力）はそのまま残す。形式が違えば `None`。
fn localize_git_command_failure(message: &str) -> Option<String> {
    let rest = message.strip_prefix("git ")?;
    let (command, rest) = rest.split_once(' ')?;
    if command.is_empty()
        || !command
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return None;
    }
    if let Some(detail) = rest.strip_prefix("が失敗しました: ") {
        // 末尾の「（終了コード N）」を切り分ける
        if let Some((detail, code)) = detail
            .strip_suffix('）')
            .and_then(|d| d.rsplit_once("（終了コード "))
            && !code.is_empty()
        {
            return Some(tf(
                "gitmsg.command_failed_code",
                &[("command", command), ("detail", detail), ("code", code)],
            ));
        }
        // detail 自体が「終了コード N」だけの場合
        if let Some(code) = detail.strip_prefix("終了コード ")
            && !code.is_empty()
        {
            let detail = tf("gitmsg.exit_code", &[("code", code)]);
            return Some(tf(
                "gitmsg.command_failed",
                &[("command", command), ("detail", &detail)],
            ));
        }
        return Some(tf(
            "gitmsg.command_failed",
            &[("command", command), ("detail", detail)],
        ));
    }
    // `git --version が失敗しました（終了コード N）` 形式
    if let Some(code) = rest
        .strip_prefix("が失敗しました（終了コード ")
        .and_then(|r| r.strip_suffix('）'))
        && !code.is_empty()
    {
        let detail = tf("gitmsg.exit_code", &[("code", code)]);
        return Some(tf(
            "gitmsg.command_failed",
            &[("command", command), ("detail", &detail)],
        ));
    }
    if let Some(seconds) = rest
        .strip_prefix("がタイムアウトしました（")
        .and_then(|r| r.strip_suffix("秒）"))
        && !seconds.is_empty()
        && seconds.chars().all(|c| c.is_ascii_digit())
    {
        return Some(tf(
            "gitmsg.command_timeout",
            &[("command", command), ("seconds", seconds)],
        ));
    }
    None
}

/// コミット日時（gitクレートの `"2026-12-14 18:50"` 形式）を
/// 現在の言語の形式に整える。形式が違う文字列はそのまま返す。
pub fn format_commit_date(date: &str) -> String {
    let Some((ymd, hm)) = date.split_once(' ') else {
        return date.to_string();
    };
    let mut parts = ymd.split('-');
    let (Some(year), Some(month), Some(day)) = (parts.next(), parts.next(), parts.next()) else {
        return date.to_string();
    };
    let (Ok(year), Ok(month), Ok(day)) = (
        year.parse::<i32>(),
        month.parse::<u32>(),
        day.parse::<u32>(),
    ) else {
        return date.to_string();
    };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return date.to_string();
    }
    match current_language() {
        Language::Japanese => format!("{year}年{month}月{day}日 {hm}"),
        Language::SimplifiedChinese => format!("{year}年{month}月{day}日 {hm}"),
        Language::Korean => format!("{year}년 {month}월 {day}일 {hm}"),
        Language::English => {
            const MONTHS: [&str; 12] = [
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
            ];
            // 12時間表記に変換する（変換できなければそのまま）
            let time = match hm.split_once(':') {
                Some((hour, minute)) => match hour.parse::<u32>() {
                    Ok(hour) if hour < 24 => {
                        let (hour12, ampm) = match hour {
                            0 => (12, "AM"),
                            1..=11 => (hour, "AM"),
                            12 => (12, "PM"),
                            _ => (hour - 12, "PM"),
                        };
                        format!("{hour12}:{minute} {ampm}")
                    }
                    _ => hm.to_string(),
                },
                None => hm.to_string(),
            };
            format!("{} {day}, {year}, {time}", MONTHS[(month - 1) as usize])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::sync::Mutex;

    /// 現在の言語はグローバルなので、言語を切り替えるテスト同士を直列化する。
    static LANGUAGE_LOCK: Mutex<()> = Mutex::new(());

    fn placeholders(text: &str) -> BTreeSet<&str> {
        let mut set = BTreeSet::new();
        let mut rest = text;
        while let Some(open) = rest.find('{') {
            let after = &rest[open + 1..];
            let Some(close) = after.find('}') else { break };
            set.insert(&after[..close]);
            rest = &after[close + 1..];
        }
        set
    }

    #[test]
    fn all_languages_have_same_keys() {
        let reference: BTreeSet<&str> = JA.iter().map(|(key, _)| *key).collect();
        assert!(!reference.is_empty());
        for (language, table) in TABLES {
            let keys: BTreeSet<&str> = table.iter().map(|(key, _)| *key).collect();
            assert_eq!(keys, reference, "{language:?} のキー集合が日本語と違う");
            // 重複キーも検出する
            assert_eq!(table.len(), keys.len(), "{language:?} に重複キーがある");
            for (key, value) in table {
                assert!(!value.is_empty(), "{language:?} {key} が空");
            }
        }
    }

    #[test]
    fn placeholders_match_across_languages() {
        for (key, ja) in JA {
            let expected = placeholders(ja);
            for (language, table) in TABLES {
                let value = table
                    .iter()
                    .find(|(k, _)| k == key)
                    .map(|(_, v)| *v)
                    .unwrap();
                assert_eq!(
                    placeholders(value),
                    expected,
                    "{language:?} {key} のプレースホルダが日本語と違う"
                );
            }
        }
    }

    #[test]
    fn format_commit_date_per_language() {
        let _guard = LANGUAGE_LOCK.lock().unwrap();
        set_language(Language::Japanese);
        assert_eq!(
            format_commit_date("2026-12-14 18:50"),
            "2026年12月14日 18:50"
        );
        set_language(Language::English);
        assert_eq!(
            format_commit_date("2026-12-14 18:50"),
            "Dec 14, 2026, 6:50 PM"
        );
        assert_eq!(
            format_commit_date("2026-01-02 00:05"),
            "Jan 2, 2026, 12:05 AM"
        );
        set_language(Language::SimplifiedChinese);
        assert_eq!(
            format_commit_date("2026-12-14 18:50"),
            "2026年12月14日 18:50"
        );
        set_language(Language::Korean);
        assert_eq!(
            format_commit_date("2026-12-14 18:50"),
            "2026년 12월 14일 18:50"
        );
        // 形式が違うものはそのまま
        assert_eq!(format_commit_date("unknown"), "unknown");
    }

    #[test]
    fn localize_known_git_messages() {
        let _guard = LANGUAGE_LOCK.lock().unwrap();
        set_language(Language::English);
        assert_eq!(localize_git_message("変更なし"), "No changes");
        assert_eq!(
            localize_git_message("コミットしました: abc1234"),
            "Committed: abc1234"
        );
        assert_eq!(
            localize_git_message("ステージしました: src/main.rs"),
            "Staged: src/main.rs"
        );
        // 未知の文字列はそのまま
        assert_eq!(
            localize_git_message("fatal: not a git repository"),
            "fatal: not a git repository"
        );
        // コマンド名・終了コード付き失敗（git出力は英語のまま残す）
        assert_eq!(
            localize_git_message(
                "git push が失敗しました: fatal: No configured push destination.（終了コード 128）"
            ),
            "git push failed: fatal: No configured push destination. (exit code 128)"
        );
        assert_eq!(
            localize_git_message("git commit が失敗しました: 終了コード 1"),
            "git commit failed: exit code 1"
        );
        assert_eq!(
            localize_git_message("git --version が失敗しました（終了コード 1）"),
            "git --version failed: exit code 1"
        );
        assert_eq!(
            localize_git_message("git pull がタイムアウトしました（30秒）"),
            "git pull timed out (30s)"
        );
        // detail の中身も再帰的に訳す
        assert_eq!(
            localize_git_message(
                "pullに失敗しました: git pull が失敗しました: fatal: x（終了コード 128）"
            ),
            "Pull failed: git pull failed: fatal: x (exit code 128)"
        );
        // sync 成功の複数行
        assert_eq!(
            localize_git_message("pull: pullが完了しました\npush: pushが完了しました"),
            "pull: Pull complete\npush: Push complete"
        );
        // 破棄の範囲付きメッセージ
        assert_eq!(
            localize_git_message(
                "作業ツリーの変更を破棄しました（ステージ済み変更は残ります）: src/main.rs"
            ),
            "Discarded worktree changes (staged changes kept): src/main.rs"
        );
        // スタッシュ関連（成功・競合・操作中・複数行の詳細はそのまま）
        assert_eq!(
            localize_git_message("変更をスタッシュに退避しました: wip"),
            "Stashed your changes: wip"
        );
        assert_eq!(
            localize_git_message("スタッシュを適用して削除しました: stash@{0}"),
            "Applied and dropped stash: stash@{0}"
        );
        assert_eq!(
            localize_git_message(
                "競合が発生したためスタッシュを適用できませんでした。競合マーカーのあるファイルを解決してください（stash@{1}は削除されずに残っています）\nCONFLICT (content): Merge conflict in a.txt"
            ),
            "Could not apply the stash because of conflicts. Resolve the files with conflict markers (stash@{1} was not dropped and is still there)\nCONFLICT (content): Merge conflict in a.txt"
        );
        assert_eq!(
            localize_git_message(
                "マージの最中のためスタッシュを操作できません（操作を完了／中止してからにしてください）"
            ),
            "Cannot operate on stashes while a merge is in progress (finish or abort it first)"
        );
        assert_eq!(
            localize_git_message("退避する変更がありません"),
            "No changes to stash"
        );
        set_language(Language::Japanese);
        assert_eq!(localize_git_message("変更なし"), "変更なし");
    }
}
