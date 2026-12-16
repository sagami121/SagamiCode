//! 初回起動セットアップ（ウェルカムウィザード）の状態と遷移。
//!
//! 表示判定は `config.setup_completed`（設定ファイルが無い初回起動だけ
//! false。既存ユーザーは読み込み時に true になる。詳細は
//! sagamicode-config 側のコメント）。完了・スキップ・閉じる（×／Esc／
//! 背景クリック）のいずれでも true にして保存し、二度と出さない。
//! 設定画面の「セットアップを再表示」からいつでも開き直せる。
//! 描画は ui.rs の `render_setup`。

use crate::NoteApp;

/// ウィザードのステップ。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SetupStep {
    /// ようこそ＋言語選択
    Welcome,
    /// テーマ＋フォントサイズ
    Appearance,
    /// 折り返し・ミニマップ・行番号
    Editor,
    /// GitHubログイン（任意）
    Github,
    /// ファイル関連付け（Windowsのみ・任意）
    #[cfg(windows)]
    FileAssoc,
    /// 完了
    Done,
}

/// 表示するステップ一覧（ファイル関連付けは Windows のみ）。
pub fn setup_steps() -> &'static [SetupStep] {
    #[cfg(windows)]
    {
        &[
            SetupStep::Welcome,
            SetupStep::Appearance,
            SetupStep::Editor,
            SetupStep::Github,
            SetupStep::FileAssoc,
            SetupStep::Done,
        ]
    }
    #[cfg(not(windows))]
    {
        &[
            SetupStep::Welcome,
            SetupStep::Appearance,
            SetupStep::Editor,
            SetupStep::Github,
            SetupStep::Done,
        ]
    }
}

/// ウィザード表示中の状態（現在のステップ番号）。
pub struct SetupState {
    pub step: usize,
}

impl SetupState {
    pub fn new() -> Self {
        Self { step: 0 }
    }

    pub fn current(&self) -> SetupStep {
        let steps = setup_steps();
        steps[self.step.min(steps.len() - 1)]
    }

    pub fn total(&self) -> usize {
        setup_steps().len()
    }

    pub fn is_first(&self) -> bool {
        self.step == 0
    }

    pub fn is_last(&self) -> bool {
        self.step + 1 >= self.total()
    }
}

impl NoteApp {
    /// セットアップを開く（初回起動時／設定画面からの再表示）。
    pub fn open_setup(&mut self) {
        self.setup = Some(SetupState::new());
    }

    /// セットアップを閉じる。完了・スキップ・×・Esc・背景クリック共通で、
    /// 完了扱いにして保存する（二度と自動表示しない）。
    /// GitHubログインの承認待ち中でも、ポーリング自体は止めない
    /// （完了すれば設定画面のGitHubカードに反映される）。
    pub fn close_setup(&mut self) {
        if self.setup.take().is_some() {
            self.config.setup_completed = true;
            self.save_config();
        }
    }

    /// 次のステップへ（最終ステップでは完了して閉じる）。
    pub fn setup_next(&mut self) {
        let Some(state) = &mut self.setup else {
            return;
        };
        if state.is_last() {
            self.close_setup();
        } else {
            state.step += 1;
        }
    }

    /// 前のステップへ。
    pub fn setup_back(&mut self) {
        if let Some(state) = &mut self.setup {
            state.step = state.step.saturating_sub(1);
        }
    }
}
