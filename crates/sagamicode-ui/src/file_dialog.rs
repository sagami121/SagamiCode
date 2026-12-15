//! テキストファイルを開く／保存するダイアログ。
//! GPUI 0.2.2 の PathPromptOptions には拡張子フィルタがないため、
//! Windows では IFileOpenDialog / IFileSaveDialog にフィルタを設定して自前で表示する。

use std::path::PathBuf;

/// フィルタ付きでテキストファイル選択ダイアログを表示する（ブロッキング）。
/// Windows以外では None を返し、呼び出し側がGPUIのダイアログにフォールバックする。
/// Windowsではキャンセル時も Some(None) を返し、フォールバックが開かないようにする。
#[cfg_attr(not(windows), allow(dead_code))]
pub fn pick_text_blocking() -> Option<Option<PathBuf>> {
    #[cfg(windows)]
    {
        Some(windows_impl::pick())
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// フィルタ付きでテキストファイル保存ダイアログを表示する（ブロッキング）。
/// `directory` を初期フォルダ、`default_name` を既定ファイル名にする。
/// 拡張子の補正は行わず、入力されたファイル名のまま返す。
/// Windows以外では None を返し、呼び出し側がGPUIのダイアログにフォールバックする。
/// Windowsではキャンセル時も Some(None) を返し、フォールバックが開かないようにする。
#[cfg_attr(not(windows), allow(dead_code))]
pub fn save_text_blocking(directory: PathBuf, default_name: String) -> Option<Option<PathBuf>> {
    #[cfg(windows)]
    {
        Some(windows_impl::save(&directory, &default_name))
    }
    #[cfg(not(windows))]
    {
        let _ = (directory, default_name);
        None
    }
}

/// フォルダ選択ダイアログを表示する（ブロッキング）。契約は pick_text_blocking と同じ。
#[cfg_attr(not(windows), allow(dead_code))]
pub fn pick_folder_blocking() -> Option<Option<PathBuf>> {
    #[cfg(windows)]
    {
        Some(windows_impl::pick_folder())
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(windows)]
mod windows_impl {
    use crate::translations::t;
    use std::path::{Path, PathBuf};
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize, IBindCtx,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, FileSaveDialog, IFileDialog,
        IFileOpenDialog, IFileSaveDialog, IShellItem, SHCreateItemFromParsingName,
        SIGDN_FILESYSPATH,
    };
    use windows::core::PCWSTR;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// (フィルタ表示名, フィルタ仕様) から COMDLG_FILTERSPEC の列を作る。
    /// 返した文字列バッファは、フィルタを使う呼び出しが終わるまで生存させること。
    fn make_filters(specs: &[(&str, &str)]) -> (Vec<Vec<u16>>, Vec<COMDLG_FILTERSPEC>) {
        let strings: Vec<Vec<u16>> = specs
            .iter()
            .flat_map(|(name, spec)| [wide(name), wide(spec)])
            .collect();
        let filters = strings
            .chunks_exact(2)
            .map(|pair| COMDLG_FILTERSPEC {
                pszName: PCWSTR(pair[0].as_ptr()),
                pszSpec: PCWSTR(pair[1].as_ptr()),
            })
            .collect();
        (strings, filters)
    }

    pub fn pick() -> Option<PathBuf> {
        // SAFETY: ダイアログ用スレッドで呼ぶ前提。COM初期化と対で解除する。
        let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        let result = pick_inner();
        if initialized {
            // SAFETY: 上で成功した CoInitializeEx と対になる解除。
            unsafe { CoUninitialize() };
        }
        result
    }

    fn pick_inner() -> Option<PathBuf> {
        // SAFETY: COM初期化済みスレッドから呼ぶ。
        let dialog: IFileOpenDialog =
            unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }.ok()?;

        let (_strings, filters) = make_filters(&[
            (
                t("dialog_filter.text_files"),
                "*.txt;*.md;*.log;*.csv;*.json;*.toml;*.rs;*.py;*.ini;*.xml;*.html;*.css;*.js;*.ts",
            ),
            (t("dialog_filter.all_files"), "*.*"),
        ]);
        // SAFETY: filters とその文字列は呼び出し中生存する。
        unsafe { dialog.SetFileTypes(&filters) }.ok()?;
        // SAFETY: dialog は有効な IFileOpenDialog。
        let _ = unsafe { dialog.SetFileTypeIndex(1) };
        let title = wide(t("dialog_filter.open_text"));
        // SAFETY: title は呼び出し中生存するヌル終端文字列。
        let _ = unsafe { dialog.SetTitle(PCWSTR(title.as_ptr())) };

        // キャンセルは Err になる
        // SAFETY: dialog は有効で、COM初期化済みスレッドから表示する。
        unsafe { dialog.Show(None) }.ok()?;
        result_path(&dialog)
    }

    pub fn pick_folder() -> Option<PathBuf> {
        // SAFETY: ダイアログ用スレッドで呼ぶ前提。COM初期化と対で解除する。
        let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        let result = pick_folder_inner();
        if initialized {
            // SAFETY: 上で成功した CoInitializeEx と対になる解除。
            unsafe { CoUninitialize() };
        }
        result
    }

    fn pick_folder_inner() -> Option<PathBuf> {
        // SAFETY: COM初期化済みスレッドから呼ぶ。
        let dialog: IFileOpenDialog =
            unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }.ok()?;
        // SAFETY: dialog は有効な IFileOpenDialog。
        let options = unsafe { dialog.GetOptions() }.ok()?;
        // SAFETY: dialog は有効な IFileOpenDialog。
        unsafe { dialog.SetOptions(options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM) }.ok()?;
        let title = wide(t("common.open_folder"));
        // SAFETY: title は呼び出し中生存するヌル終端文字列。
        let _ = unsafe { dialog.SetTitle(PCWSTR(title.as_ptr())) };
        // キャンセルは Err になる
        // SAFETY: dialog は有効で、COM初期化済みスレッドから表示する。
        unsafe { dialog.Show(None) }.ok()?;
        result_path(&dialog)
    }

    pub fn save(directory: &Path, default_name: &str) -> Option<PathBuf> {
        // SAFETY: ダイアログ用スレッドで呼ぶ前提。COM初期化と対で解除する。
        let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        let result = save_inner(directory, default_name);
        if initialized {
            // SAFETY: 上で成功した CoInitializeEx と対になる解除。
            unsafe { CoUninitialize() };
        }
        result
    }

    fn save_inner(directory: &Path, default_name: &str) -> Option<PathBuf> {
        // SAFETY: COM初期化済みスレッドから呼ぶ。
        let dialog: IFileSaveDialog =
            unsafe { CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER) }.ok()?;

        let (_strings, filters) = make_filters(&[
            (t("dialog_filter.text_txt"), "*.txt"),
            ("Markdown (*.md)", "*.md"),
            (t("dialog_filter.all_files"), "*.*"),
        ]);
        // SAFETY: filters とその文字列は呼び出し中生存する。
        unsafe { dialog.SetFileTypes(&filters) }.ok()?;
        // SAFETY: dialog は有効な IFileSaveDialog。
        let _ = unsafe { dialog.SetFileTypeIndex(1) };
        if !default_name.is_empty() {
            let default_name_wide = wide(default_name);
            // SAFETY: default_name_wide は呼び出し中生存するヌル終端文字列。
            let _ = unsafe { dialog.SetFileName(PCWSTR(default_name_wide.as_ptr())) };
        }
        let title = wide(t("common.save_as"));
        // SAFETY: title は呼び出し中生存するヌル終端文字列。
        let _ = unsafe { dialog.SetTitle(PCWSTR(title.as_ptr())) };

        // 初期フォルダ。設定できなくても表示は続ける。
        // canonicalize は \\?\ 形式になりシェルが解釈できない場合があるため使わない。
        let directory = if directory.is_absolute() {
            directory.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|current| current.join(directory))
                .unwrap_or_else(|_| directory.to_path_buf())
        };
        {
            let directory_wide = wide(&directory.to_string_lossy());
            // SAFETY: directory_wide は呼び出し中生存するヌル終端文字列。
            let item = unsafe {
                SHCreateItemFromParsingName::<_, Option<&IBindCtx>, IShellItem>(
                    PCWSTR(directory_wide.as_ptr()),
                    None,
                )
            };
            if let Ok(item) = item {
                // SAFETY: item は有効な IShellItem。
                let _ = unsafe { dialog.SetFolder(&item) };
            }
        }

        // キャンセルは Err になる。拡張子の補正はせず、入力通りのパスを返す。
        // SAFETY: dialog は有効で、COM初期化済みスレッドから表示する。
        unsafe { dialog.Show(None) }.ok()?;
        result_path(&dialog)
    }

    fn result_path<D>(dialog: &D) -> Option<PathBuf>
    where
        D: std::ops::Deref<Target = IFileDialog>,
    {
        // SAFETY: ダイアログ表示後も dialog は有効。
        let item = unsafe { dialog.GetResult() }.ok()?;
        // SAFETY: item は GetResult が返した有効な IShellItem。
        let path_pwstr = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.ok()?;
        // SAFETY: path_pwstr は GetDisplayName が返した有効なヌル終端文字列。
        let path = unsafe { path_pwstr.to_string() }.ok();
        // SAFETY: path_pwstr は COM が確保したメモリで、ここで一度だけ解放する。
        unsafe { CoTaskMemFree(Some(path_pwstr.as_ptr() as *const core::ffi::c_void)) };
        path.map(PathBuf::from)
    }
}
