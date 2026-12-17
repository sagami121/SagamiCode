//! テキストファイルを開く／保存するダイアログ。
//! GPUI 0.2.2 の PathPromptOptions には拡張子フィルタがないため、
//! Windows では IFileOpenDialog / IFileSaveDialog にフィルタを設定して自前で表示する。

use std::path::PathBuf;

/// ダイアログ結果。Ok(None)=キャンセル、Err=表示失敗（無言で消えない）。
pub type DialogResult = Result<Option<PathBuf>, String>;

/// フィルタ付きでテキストファイル選択ダイアログを表示する（ブロッキング）。
/// Windows以外では Err を返し、呼び出し側がGPUIのダイアログにフォールバックする。
#[cfg_attr(not(windows), allow(dead_code))]
pub fn pick_text_blocking() -> DialogResult {
    #[cfg(windows)]
    {
        windows_impl::pick()
    }
    #[cfg(not(windows))]
    {
        Err("not windows".to_string())
    }
}

/// フィルタ付きでテキストファイル保存ダイアログを表示する（ブロッキング）。
#[cfg_attr(not(windows), allow(dead_code))]
pub fn save_text_blocking(directory: PathBuf, default_name: String) -> DialogResult {
    #[cfg(windows)]
    {
        windows_impl::save(&directory, &default_name)
    }
    #[cfg(not(windows))]
    {
        let _ = (directory, default_name);
        Err("not windows".to_string())
    }
}

/// フォルダ選択ダイアログを表示する（ブロッキング）。
#[cfg_attr(not(windows), allow(dead_code))]
pub fn pick_folder_blocking() -> DialogResult {
    #[cfg(windows)]
    {
        windows_impl::pick_folder()
    }
    #[cfg(not(windows))]
    {
        Err("not windows".to_string())
    }
}

#[cfg(windows)]
mod windows_impl {
    use crate::translations::t;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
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

    fn wide_path(path: &Path) -> Vec<u16> {
        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    /// HRESULTがキャンセル（ERROR_CANCELLED）か。
    fn is_cancel(error: &windows::core::Error) -> bool {
        error.code().0 as u32 == 0x8007_04C7
    }

    fn dialog_error(error: windows::core::Error) -> String {
        format!("{} ({:#010x})", error.message(), error.code().0 as u32)
    }

    /// (フィルタ表示名, フィルタ仕様) から COMDLG_FILTERSPEC の列を作る。
    /// 返した文字列バッファは、フィルタを使う呼び出しが終わるまで生存させること。
    fn make_filters(specs: &[(&str, &str)]) -> (Vec<Vec<u16>>, Vec<COMDLG_FILTERSPEC>) {
        let strings: Vec<Vec<u16>> = specs
            .iter()
            .flat_map(|(name, spec)| [wide(name), wide(spec)])
            .collect();
        let filters = strings
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| COMDLG_FILTERSPEC {
                pszName: PCWSTR(pair[0].as_ptr()),
                pszSpec: PCWSTR(pair[1].as_ptr()),
            })
            .collect();
        (strings, filters)
    }

    pub fn pick() -> super::DialogResult {
        // SAFETY: ダイアログ用スレッドで呼ぶ前提。COM初期化と対で解除する。
        let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        let result = pick_inner();
        if initialized {
            // SAFETY: 上で成功した CoInitializeEx と対になる解除。
            unsafe { CoUninitialize() };
        }
        result
    }

    fn pick_inner() -> super::DialogResult {
        // SAFETY: COM初期化済みスレッドから呼ぶ。
        let dialog: IFileOpenDialog =
            unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }
                .map_err(dialog_error)?;

        let (_strings, filters) = make_filters(&[
            (
                t("dialog_filter.text_and_image_files"),
                "*.txt;*.md;*.log;*.csv;*.json;*.toml;*.rs;*.py;*.ini;*.xml;*.html;*.css;*.js;*.ts;*.png;*.jpg;*.jpeg;*.gif;*.webp;*.bmp;*.svg;*.ico",
            ),
            (
                t("dialog_filter.text_files"),
                "*.txt;*.md;*.log;*.csv;*.json;*.toml;*.rs;*.py;*.ini;*.xml;*.html;*.css;*.js;*.ts",
            ),
            (
                t("dialog_filter.image_files"),
                "*.png;*.jpg;*.jpeg;*.gif;*.webp;*.bmp;*.svg;*.ico",
            ),
            (t("dialog_filter.all_files"), "*.*"),
        ]);
        // SAFETY: filters とその文字列は呼び出し中生存する。
        unsafe { dialog.SetFileTypes(&filters) }.map_err(dialog_error)?;
        // SAFETY: dialog は有効な IFileOpenDialog。
        let _ = unsafe { dialog.SetFileTypeIndex(1) };
        let title = wide(t("common.open_file"));
        // SAFETY: title は呼び出し中生存するヌル終端文字列。
        let _ = unsafe { dialog.SetTitle(PCWSTR(title.as_ptr())) };

        // SAFETY: dialog は有効で、COM初期化済みスレッドから表示する。
        match unsafe { dialog.Show(None) } {
            Ok(()) => result_path(&dialog),
            Err(error) if is_cancel(&error) => Ok(None),
            Err(error) => Err(dialog_error(error)),
        }
    }

    pub fn pick_folder() -> super::DialogResult {
        // SAFETY: ダイアログ用スレッドで呼ぶ前提。COM初期化と対で解除する。
        let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        let result = pick_folder_inner();
        if initialized {
            // SAFETY: 上で成功した CoInitializeEx と対になる解除。
            unsafe { CoUninitialize() };
        }
        result
    }

    fn pick_folder_inner() -> super::DialogResult {
        // SAFETY: COM初期化済みスレッドから呼ぶ。
        let dialog: IFileOpenDialog =
            unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }
                .map_err(dialog_error)?;
        // SAFETY: dialog は有効な IFileOpenDialog。
        let options = unsafe { dialog.GetOptions() }.map_err(dialog_error)?;
        // SAFETY: dialog は有効な IFileOpenDialog。
        unsafe { dialog.SetOptions(options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM) }
            .map_err(dialog_error)?;
        let title = wide(t("common.open_folder"));
        // SAFETY: title は呼び出し中生存するヌル終端文字列。
        let _ = unsafe { dialog.SetTitle(PCWSTR(title.as_ptr())) };
        // SAFETY: dialog は有効で、COM初期化済みスレッドから表示する。
        match unsafe { dialog.Show(None) } {
            Ok(()) => result_path(&dialog),
            Err(error) if is_cancel(&error) => Ok(None),
            Err(error) => Err(dialog_error(error)),
        }
    }

    pub fn save(directory: &Path, default_name: &str) -> super::DialogResult {
        // SAFETY: ダイアログ用スレッドで呼ぶ前提。COM初期化と対で解除する。
        let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        let result = save_inner(directory, default_name);
        if initialized {
            // SAFETY: 上で成功した CoInitializeEx と対になる解除。
            unsafe { CoUninitialize() };
        }
        result
    }

    fn save_inner(directory: &Path, default_name: &str) -> super::DialogResult {
        // SAFETY: COM初期化済みスレッドから呼ぶ。
        let dialog: IFileSaveDialog =
            unsafe { CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER) }
                .map_err(dialog_error)?;

        let (_strings, filters) = make_filters(&[
            (t("dialog_filter.text_txt"), "*.txt"),
            ("Markdown (*.md)", "*.md"),
            (t("dialog_filter.all_files"), "*.*"),
        ]);
        // SAFETY: filters とその文字列は呼び出し中生存する。
        unsafe { dialog.SetFileTypes(&filters) }.map_err(dialog_error)?;
        // SAFETY: dialog は有効な IFileSaveDialog。
        let _ = unsafe { dialog.SetFileTypeIndex(1) };
        // 拡張子なしで入力されたら既定名の拡張子（なければ txt）を付ける
        let default_ext = Path::new(default_name)
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("txt");
        let default_ext_wide = wide(default_ext);
        // SAFETY: default_ext_wide は呼び出し中生存するヌル終端文字列。
        let _ = unsafe { dialog.SetDefaultExtension(PCWSTR(default_ext_wide.as_ptr())) };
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
            let directory_wide = wide_path(&directory);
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

        // SAFETY: dialog は有効で、COM初期化済みスレッドから表示する。
        match unsafe { dialog.Show(None) } {
            Ok(()) => result_path(&dialog),
            Err(error) if is_cancel(&error) => Ok(None),
            Err(error) => Err(dialog_error(error)),
        }
    }

    fn result_path<D>(dialog: &D) -> super::DialogResult
    where
        D: std::ops::Deref<Target = IFileDialog>,
    {
        // SAFETY: ダイアログ表示後も dialog は有効。
        let item = unsafe { dialog.GetResult() }.map_err(dialog_error)?;
        // SAFETY: item は GetResult が返した有効な IShellItem。
        let path_pwstr = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.map_err(dialog_error)?;
        // 非Unicodeパスを壊さないようUTF-16のまま取り出す
        // SAFETY: path_pwstr は GetDisplayName が返した有効なヌル終端文字列。
        let path = unsafe {
            let mut len = 0usize;
            while *path_pwstr.as_ptr().add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(path_pwstr.as_ptr(), len);
            PathBuf::from(std::ffi::OsString::from_wide(slice))
        };
        // SAFETY: path_pwstr は COM が確保したメモリで、ここで一度だけ解放する。
        unsafe { CoTaskMemFree(Some(path_pwstr.as_ptr() as *const core::ffi::c_void)) };
        Ok(Some(path))
    }
}
