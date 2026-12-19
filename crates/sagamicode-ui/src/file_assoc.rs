//! Windows のファイル関連付け（HKCU への登録、管理者権限不要）。
//!
//! 設定画面のトグル ON で、テキスト系拡張子を「プログラムから開く」の
//! 候補に追加する。既定アプリは強制変更しない（Windows の仕様上、
//! 既定の変更はユーザー自身が選ぶ必要がある）。代わりに
//! `RegisteredApplications` + `Capabilities` も登録し、Windows の
//! 「既定のアプリ」設定画面に SagamiCode が並ぶようにする。
//!
//! OFF では自分が登録したものだけを外す。`OpenWithProgids` はキーごと
//! 消さず自分の値だけを消す（他アプリの候補を消さないため。
//! SagamiArchive で学んだ教訓）。拡張子キーの既定値（他アプリの
//! 関連付け）には一切触れない。同名 exe の他アプリが使っている
//! `Applications` キーや、同名の `RegisteredApplications` 値も
//! 上書きしない。登録が途中で失敗したら書いた分を巻き戻す。

// 非Windowsでは登録計画（定数・純関数）はテストでのみ使う。
#![cfg_attr(not(windows), allow(dead_code))]

/// 登録する ProgID。
pub const PROG_ID: &str = "SagamiCode.Text";

/// 「プログラムから開く」候補に追加する拡張子。
/// シンタックスハイライト対応言語＋一般的なテキスト形式。
pub const EXTENSIONS: &[&str] = &[
    ".txt",
    ".text",
    ".md",
    ".markdown",
    ".rs",
    ".toml",
    ".json",
    ".jsonc",
    ".py",
    ".js",
    ".mjs",
    ".cjs",
    ".ts",
    ".tsx",
    ".jsx",
    ".html",
    ".htm",
    ".css",
    ".scss",
    ".yaml",
    ".yml",
    ".sh",
    ".bash",
    ".ps1",
    ".bat",
    ".cmd",
    ".lua",
    ".c",
    ".h",
    ".cpp",
    ".hpp",
    ".cs",
    ".java",
    ".go",
    ".rb",
    ".php",
    ".xml",
    ".csv",
    ".tsv",
    ".log",
    ".ini",
    ".cfg",
    ".conf",
    ".gitignore",
    ".gitattributes",
    ".editorconfig",
];

const CLASSES: &str = r"Software\Classes";
const CAPABILITIES_KEY: &str = r"Software\SagamiCode\Capabilities";

/// レジストリへ書く値ひとつ分（登録計画。テストで中身を検証できるよう
/// 実際の書き込みと分けてある）。
#[derive(Debug, Clone, PartialEq, Eq)]
struct RegValue {
    subkey: String,
    /// None はキーの既定値。
    name: Option<String>,
    value: String,
}

fn reg(subkey: String, name: Option<&str>, value: &str) -> RegValue {
    RegValue {
        subkey,
        name: name.map(str::to_string),
        value: value.to_string(),
    }
}

/// exe パスからファイル名部分を取り出す（Applications キー名用）。
fn exe_file_name(exe: &str) -> &str {
    exe.rsplit(['\\', '/'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or("sagami-code.exe")
}

/// エクスプローラーのアドレスバー／「ファイル名を指定して実行」から
/// `sagami .` で起動できるようにする App Paths のコマンド名。
/// `sagami-code` でも起動できるよう両方登録する。
pub const APP_PATH_NAMES: &[&str] = &["sagami.exe", "sagami-code.exe"];

const APP_PATHS_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\App Paths";

/// App Paths へ書く値の一覧（既定値=exeフルパス、Path=exeのあるフォルダ）。
fn app_path_values(exe: &str) -> Vec<RegValue> {
    let dir = exe
        .rsplit_once(['\\', '/'])
        .map(|(dir, _)| dir.to_string())
        .unwrap_or_default();
    let mut values = Vec::new();
    for name in APP_PATH_NAMES {
        let key = format!(r"{APP_PATHS_KEY}\{name}");
        values.push(reg(key.clone(), None, exe));
        if !dir.is_empty() {
            values.push(reg(key, Some("Path"), &dir));
        }
    }
    values
}

/// 既存の App Paths 登録を上書きしてよいか。
/// 未登録・自分の旧インストール先（sagami-code.exe）・存在しないパスは
/// 上書きする。実在する別プログラムを指している場合は奪わない。
fn should_register_app_path(existing: Option<&str>, existing_exists: bool) -> bool {
    match existing {
        None => true,
        Some(path) => {
            !existing_exists
                || exe_file_name(path).eq_ignore_ascii_case("sagami-code.exe")
                || exe_file_name(path).eq_ignore_ascii_case("sagami.exe")
        }
    }
}

/// 登録時に書く値の一覧。拡張子キーの既定値は書かない
/// （既定アプリを強制変更しない）。
fn registration_values(exe: &str, type_name: &str, app_description: &str) -> Vec<RegValue> {
    let prog_key = format!(r"{CLASSES}\{PROG_ID}");
    let command = format!("\"{exe}\" \"%1\"");
    let icon = format!("\"{exe}\",0");
    let app_key = format!(r"{CLASSES}\Applications\{}", exe_file_name(exe));
    let mut values = vec![
        // ProgID 本体（表示名・アイコン・開くコマンド）
        reg(prog_key.clone(), None, type_name),
        reg(prog_key.clone(), Some("FriendlyTypeName"), type_name),
        reg(format!(r"{prog_key}\DefaultIcon"), None, &icon),
        reg(
            format!(r"{prog_key}\shell\open"),
            Some("FriendlyAppName"),
            "SagamiCode",
        ),
        reg(format!(r"{prog_key}\shell\open\command"), None, &command),
        // Applications 登録（「プログラムから開く」一覧の表示用）
        reg(app_key.clone(), Some("FriendlyAppName"), "SagamiCode"),
        reg(format!(r"{app_key}\DefaultIcon"), None, &icon),
        reg(format!(r"{app_key}\shell\open\command"), None, &command),
        // 「既定のアプリ」設定画面に並べるための Capabilities 登録
        reg(
            CAPABILITIES_KEY.to_string(),
            Some("ApplicationName"),
            "SagamiCode",
        ),
        reg(
            CAPABILITIES_KEY.to_string(),
            Some("ApplicationDescription"),
            app_description,
        ),
        reg(
            r"Software\RegisteredApplications".to_string(),
            Some("SagamiCode"),
            CAPABILITIES_KEY,
        ),
    ];
    for ext in EXTENSIONS {
        // 「プログラムから開く」候補へ追加（既定値は変えない）
        values.push(reg(
            format!(r"{CLASSES}\{ext}\OpenWithProgids"),
            Some(PROG_ID),
            "",
        ));
        values.push(reg(format!(r"{app_key}\SupportedTypes"), Some(ext), ""));
        values.push(reg(
            format!(r"{CAPABILITIES_KEY}\FileAssociations"),
            Some(ext),
            PROG_ID,
        ));
    }
    values
}

/// 解除時に `OpenWithProgids` から消す自分の値の置き場所一覧。
fn open_with_progids_keys() -> Vec<String> {
    EXTENSIONS
        .iter()
        .map(|ext| format!(r"{CLASSES}\{ext}\OpenWithProgids"))
        .collect()
}

/// ファイル関連付けを登録／解除する。`type_name` はエクスプローラーで
/// 表示されるファイルの種類名、`app_description` は「既定のアプリ」
/// 画面での説明（どちらも現在の UI 言語で渡す）。
pub fn set_enabled(enabled: bool, type_name: &str, app_description: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows_impl::set(enabled, type_name, app_description)
    }
    #[cfg(not(windows))]
    {
        let _ = (enabled, type_name, app_description);
        Err("file associations are only supported on Windows".to_string())
    }
}

/// App Paths へ `sagami` / `sagami-code` コマンドを登録する。
/// エクスプローラーのアドレスバーで `sagami .` と打つと、そのフォルダを
/// プロジェクトルートとして起動できる（`code .` と同じ使い方）。
/// exe 移動に追従するため起動のたびに呼ぶ。実在する別プログラムの
/// 登録は上書きしない。
pub fn register_app_paths() -> Result<(), String> {
    #[cfg(windows)]
    {
        windows_impl::register_app_paths()
    }
    #[cfg(not(windows))]
    {
        Err("app paths are only supported on Windows".to_string())
    }
}

/// Windows の「既定のアプリ」設定画面を開く（SagamiCode の項目へ直接）。
pub fn open_default_apps_settings() -> Result<(), String> {
    #[cfg(windows)]
    {
        windows_impl::open_default_apps_settings()
    }
    #[cfg(not(windows))]
    {
        Err("default apps settings are only available on Windows".to_string())
    }
}

#[cfg(windows)]
mod windows_impl {
    use super::{CAPABILITIES_KEY, CLASSES, PROG_ID, exe_file_name, open_with_progids_keys};
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
        RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW,
        RegQueryValueExW, RegSetValueExW,
    };
    use windows_sys::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn set_value(subkey: &str, name: Option<&str>, value: &str) -> Result<(), String> {
        // SAFETY: ポインタはすべて呼び出し中だけ生きるローカルバッファを指す。
        unsafe {
            let mut key: HKEY = std::ptr::null_mut();
            let subkey_w = wide(subkey);
            let status = RegCreateKeyExW(
                HKEY_CURRENT_USER,
                subkey_w.as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                std::ptr::null(),
                &mut key,
                std::ptr::null_mut(),
            );
            if status != 0 {
                return Err(format!("レジストリ作成に失敗しました ({status})"));
            }
            let data = wide(value);
            let name_w = name.map(wide);
            let status = RegSetValueExW(
                key,
                name_w.as_ref().map_or(std::ptr::null(), |n| n.as_ptr()),
                0,
                REG_SZ,
                data.as_ptr() as *const u8,
                (data.len() * 2) as u32,
            );
            RegCloseKey(key);
            if status != 0 {
                return Err(format!("レジストリ書き込みに失敗しました ({status})"));
            }
            Ok(())
        }
    }

    fn read_value(subkey: &str, name: Option<&str>) -> Option<String> {
        // SAFETY: ポインタはすべて呼び出し中だけ生きるローカルバッファを指す。
        unsafe {
            let mut key: HKEY = std::ptr::null_mut();
            let subkey_w = wide(subkey);
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey_w.as_ptr(),
                0,
                KEY_QUERY_VALUE,
                &mut key,
            ) != 0
            {
                return None;
            }
            let name_w = name.map(wide);
            let name_ptr = name_w.as_ref().map_or(std::ptr::null(), |n| n.as_ptr());
            let mut size: u32 = 0;
            RegQueryValueExW(
                key,
                name_ptr,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut size,
            );
            let mut buffer = vec![0u16; (size as usize).div_ceil(2)];
            let status = RegQueryValueExW(
                key,
                name_ptr,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                buffer.as_mut_ptr() as *mut u8,
                &mut size,
            );
            RegCloseKey(key);
            if status != 0 {
                return None;
            }
            let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
            Some(String::from_utf16_lossy(&buffer[..len]))
        }
    }

    /// ERROR_FILE_NOT_FOUND。消す対象が無いのは成功扱いにする。
    const NOT_FOUND: u32 = 2;

    fn key_exists(subkey: &str) -> bool {
        // SAFETY: subkey_w は呼び出し中だけ生きるローカルバッファ。
        unsafe {
            let mut key: HKEY = std::ptr::null_mut();
            let subkey_w = wide(subkey);
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey_w.as_ptr(),
                0,
                KEY_QUERY_VALUE,
                &mut key,
            ) == 0
            {
                RegCloseKey(key);
                true
            } else {
                false
            }
        }
    }

    /// 値ひとつだけを消す。キー自体は消さない
    /// （OpenWithProgids には他アプリの登録も入っているため）。
    fn delete_value(subkey: &str, name: Option<&str>) -> Result<(), String> {
        // SAFETY: ポインタはすべて呼び出し中だけ生きるローカルバッファを指す。
        unsafe {
            let mut key: HKEY = std::ptr::null_mut();
            let subkey_w = wide(subkey);
            let status = RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey_w.as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut key,
            );
            if status == NOT_FOUND {
                return Ok(());
            }
            if status != 0 {
                return Err(format!("レジストリを開けませんでした ({status})"));
            }
            let name_w = name.map(wide);
            let status = RegDeleteValueW(
                key,
                name_w.as_ref().map_or(std::ptr::null(), |n| n.as_ptr()),
            );
            RegCloseKey(key);
            if status == 0 || status == NOT_FOUND {
                Ok(())
            } else {
                Err(format!("レジストリ削除に失敗しました ({status})"))
            }
        }
    }

    fn delete_tree(subkey: &str) -> Result<(), String> {
        // SAFETY: subkey_w は呼び出し中だけ生きるローカルバッファ。
        let status = unsafe {
            let subkey_w = wide(subkey);
            RegDeleteTreeW(HKEY_CURRENT_USER, subkey_w.as_ptr())
        };
        if status == 0 || status == NOT_FOUND {
            Ok(())
        } else {
            Err(format!("レジストリ削除に失敗しました ({status})"))
        }
    }

    /// エクスプローラーへ関連付けの変更を通知する（アイコン等の即時反映用）。
    fn notify_assoc_changed() {
        // SAFETY: SHCNE_ASSOCCHANGED は item ポインタを使わない。
        unsafe {
            SHChangeNotify(
                SHCNE_ASSOCCHANGED as i32,
                SHCNF_IDLIST,
                std::ptr::null(),
                std::ptr::null(),
            );
        }
    }

    fn app_key(exe: &str) -> String {
        format!(r"{CLASSES}\Applications\{}", exe_file_name(exe))
    }

    /// Applications キーが自分の登録か（同名 exe の他アプリと区別する）。
    fn applications_is_ours(exe: &str) -> bool {
        let key = app_key(exe);
        let friendly = read_value(&key, Some("FriendlyAppName"));
        let command = read_value(&format!(r"{key}\shell\open\command"), None);
        friendly.as_deref() == Some("SagamiCode")
            || command
                .as_deref()
                .is_some_and(|c| c.to_lowercase().contains(&exe.to_lowercase()))
    }

    /// 解除: 自分が登録したものだけを外す。途中で失敗しても
    /// 残りは試み、最初のエラーを返す（設定をONのままにして
    /// 再試行できるようにするため）。
    fn unregister(exe: &str) -> Result<(), String> {
        let mut first_error: Option<String> = None;
        let mut note = |result: Result<(), String>| {
            if first_error.is_none() {
                first_error = result.err();
            }
        };
        for key in open_with_progids_keys() {
            // 自分が書いた空文字の値だけ消す
            if read_value(&key, Some(PROG_ID)).as_deref() == Some("") {
                note(delete_value(&key, Some(PROG_ID)));
            }
        }
        // ProgIDツリーはコマンドが自exeを指す（または無い）ときだけ消す。
        // 別インストール先のSagamiCode登録を消さないため。
        let prog_command = read_value(&format!(r"{CLASSES}\{PROG_ID}\shell\open\command"), None);
        let prog_is_ours = match &prog_command {
            None => true,
            Some(command) => command.to_lowercase().contains(&exe.to_lowercase()),
        };
        if prog_is_ours {
            note(delete_tree(&format!(r"{CLASSES}\{PROG_ID}")));
        }
        // Applications キーは自分のものと確認できたときだけ消す
        // （同名 exe の他アプリの登録を消さないため）。
        if applications_is_ours(exe) {
            note(delete_tree(&app_key(exe)));
        }
        // RegisteredApplications は自分の Capabilities を指しているときだけ消す。
        if read_value(r"Software\RegisteredApplications", Some("SagamiCode")).as_deref()
            == Some(CAPABILITIES_KEY)
        {
            note(delete_value(
                r"Software\RegisteredApplications",
                Some("SagamiCode"),
            ));
        }
        if read_value(CAPABILITIES_KEY, Some("ApplicationName")).as_deref() == Some("SagamiCode") {
            note(delete_tree(CAPABILITIES_KEY));
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    pub fn set(enabled: bool, type_name: &str, app_description: &str) -> Result<(), String> {
        let exe = std::env::current_exe()
            .map_err(|e| e.to_string())?
            .to_string_lossy()
            .into_owned();
        if !enabled {
            let result = unregister(&exe);
            notify_assoc_changed();
            return result;
        }
        // 同名 exe の他アプリが Applications を使っていたら上書きしない
        // （OpenWithProgids 経由の候補登録はそのまま行う）。
        let skip_applications = key_exists(&app_key(&exe)) && !applications_is_ours(&exe);
        // 同名の他アプリが RegisteredApplications を使っていたら上書きしない。
        let skip_registered = matches!(
            read_value(r"Software\RegisteredApplications", Some("SagamiCode")),
            Some(existing) if existing != CAPABILITIES_KEY
        );
        let app_prefix = format!(r"{}\", app_key(&exe));
        // 失敗時の巻き戻し用に、書く前の値と書いた値を記録する。
        // 以前から正常に登録されていた値を unregister で全消ししない。
        let mut written: Vec<(super::RegValue, Option<String>)> = Vec::new();
        for value in super::registration_values(&exe, type_name, app_description) {
            if skip_applications
                && (value.subkey == app_key(&exe) || value.subkey.starts_with(&app_prefix))
            {
                continue;
            }
            if skip_registered
                && value.subkey == r"Software\RegisteredApplications"
                && value.name.as_deref() == Some("SagamiCode")
            {
                continue;
            }
            let previous = read_value(&value.subkey, value.name.as_deref());
            if let Err(error) = set_value(&value.subkey, value.name.as_deref(), &value.value) {
                // 自分が書いた値だけを元に戻す（既存の正常登録は保持する）
                for (written_value, previous) in written.iter().rev() {
                    if read_value(&written_value.subkey, written_value.name.as_deref()).as_deref()
                        != Some(written_value.value.as_str())
                    {
                        continue;
                    }
                    match previous {
                        Some(previous) => {
                            let _ = set_value(
                                &written_value.subkey,
                                written_value.name.as_deref(),
                                previous,
                            );
                        }
                        None => {
                            let _ =
                                delete_value(&written_value.subkey, written_value.name.as_deref());
                        }
                    }
                }
                notify_assoc_changed();
                return Err(error);
            }
            written.push((value, previous));
        }
        notify_assoc_changed();
        Ok(())
    }

    pub fn register_app_paths() -> Result<(), String> {
        let exe = std::env::current_exe()
            .map_err(|e| e.to_string())?
            .to_string_lossy()
            .into_owned();
        for name in super::APP_PATH_NAMES {
            let key = format!(r"{}\{name}", super::APP_PATHS_KEY);
            let existing = read_value(&key, None);
            let existing_exists = existing
                .as_deref()
                .is_some_and(|path| std::path::Path::new(path).exists());
            if !super::should_register_app_path(existing.as_deref(), existing_exists) {
                continue;
            }
            for value in super::app_path_values(&exe)
                .into_iter()
                .filter(|v| v.subkey == key)
            {
                set_value(&value.subkey, value.name.as_deref(), &value.value)?;
            }
        }
        Ok(())
    }

    pub fn open_default_apps_settings() -> Result<(), String> {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        // Windows 11 では registeredAppUser で SagamiCode の項目へ直接開ける。
        // 対応していない環境では既定のアプリ画面のトップが開く。
        // ShellExecuteW は内部でメッセージをポンプすることがあり、
        // GPUI のイベント処理中（RefCell 借用中）に呼ぶと再入で
        // パニック／クラッシュする。別スレッドで実行する。
        std::thread::spawn(|| {
            let uri = wide("ms-settings:defaultapps?registeredAppUser=SagamiCode");
            let verb = wide("open");
            // SAFETY: uri / verb は呼び出し中だけ生きるローカルバッファ。
            unsafe {
                ShellExecuteW(
                    std::ptr::null_mut(),
                    verb.as_ptr(),
                    uri.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    SW_SHOWNORMAL,
                );
            }
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_are_unique_and_dotted() {
        let mut seen = std::collections::HashSet::new();
        for ext in EXTENSIONS {
            assert!(ext.starts_with('.'), "{ext}");
            // レジストリは大文字小文字を区別しないため小文字で統一する
            assert_eq!(*ext, ext.to_ascii_lowercase(), "{ext}");
            assert!(seen.insert(ext), "duplicate: {ext}");
        }
        for required in [".txt", ".md", ".rs", ".toml", ".json", ".py", ".html"] {
            assert!(EXTENSIONS.contains(&required), "{required}");
        }
    }

    #[test]
    fn registration_never_sets_extension_default() {
        let values = registration_values(r"C:\dev\sagami-code.exe", "Text", "desc");
        for ext in EXTENSIONS {
            // 拡張子キーの既定値（既定アプリ）には触れない
            assert!(
                !values
                    .iter()
                    .any(|v| v.subkey == format!(r"Software\Classes\{ext}") && v.name.is_none()),
                "{ext}"
            );
            // 「プログラムから開く」候補には入る
            assert!(values.iter().any(|v| {
                v.subkey == format!(r"Software\Classes\{ext}\OpenWithProgids")
                    && v.name.as_deref() == Some(PROG_ID)
            }));
        }
    }

    #[test]
    fn registration_has_command_icon_and_capabilities() {
        let values = registration_values(
            r"C:\Program Files\SagamiCode\sagami-code.exe",
            "Text",
            "desc",
        );
        let command = values
            .iter()
            .find(|v| v.subkey == r"Software\Classes\SagamiCode.Text\shell\open\command")
            .expect("open command");
        assert_eq!(
            command.value,
            r#""C:\Program Files\SagamiCode\sagami-code.exe" "%1""#
        );
        let icon = values
            .iter()
            .find(|v| v.subkey == r"Software\Classes\SagamiCode.Text\DefaultIcon")
            .expect("default icon");
        assert_eq!(
            icon.value,
            r#""C:\Program Files\SagamiCode\sagami-code.exe",0"#
        );
        assert!(values.iter().any(|v| {
            v.subkey == r"Software\RegisteredApplications"
                && v.name.as_deref() == Some("SagamiCode")
                && v.value == CAPABILITIES_KEY
        }));
        assert!(values.iter().any(|v| {
            v.subkey == format!(r"{CAPABILITIES_KEY}\FileAssociations")
                && v.name.as_deref() == Some(".rs")
                && v.value == PROG_ID
        }));
        assert!(values.iter().any(|v| {
            v.subkey == r"Software\Classes\Applications\sagami-code.exe\SupportedTypes"
                && v.name.as_deref() == Some(".md")
        }));
    }

    #[test]
    fn app_paths_register_sagami_command() {
        let values = app_path_values(r"C:\Program Files\SagamiCode\sagami-code.exe");
        for name in ["sagami.exe", "sagami-code.exe"] {
            let key = format!(r"Software\Microsoft\Windows\CurrentVersion\App Paths\{name}");
            assert!(values.iter().any(|v| {
                v.subkey == key
                    && v.name.is_none()
                    && v.value == r"C:\Program Files\SagamiCode\sagami-code.exe"
            }));
            assert!(values.iter().any(|v| {
                v.subkey == key
                    && v.name.as_deref() == Some("Path")
                    && v.value == r"C:\Program Files\SagamiCode"
            }));
        }
    }

    #[test]
    fn app_path_overwrite_policy() {
        // 未登録・旧インストール先・消えたパスは上書きする
        assert!(should_register_app_path(None, false));
        assert!(should_register_app_path(
            Some(r"C:\old\sagami-code.exe"),
            true
        ));
        assert!(should_register_app_path(Some(r"C:\gone\other.exe"), false));
        // 実在する別プログラムの登録は奪わない
        assert!(!should_register_app_path(Some(r"C:\tools\other.exe"), true));
    }

    #[test]
    fn exe_file_name_extraction() {
        assert_eq!(exe_file_name(r"C:\dev\sagami-code.exe"), "sagami-code.exe");
        assert_eq!(exe_file_name("sagami-code.exe"), "sagami-code.exe");
        assert_eq!(exe_file_name(""), "sagami-code.exe");
    }
}
