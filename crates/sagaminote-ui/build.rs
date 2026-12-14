fn main() {
    // Windows exe にアイコンを埋め込む（ビルドホストがWindowsのときだけ）
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon/icon.ico");
        if let Err(error) = res.compile() {
            println!("cargo:warning=アイコンの埋め込みに失敗: {error}");
        }
    }
    println!("cargo:rerun-if-changed=assets/icon/icon.ico");
}
