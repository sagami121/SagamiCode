# MSIインストーラー

WiX 5.0.2（dotnet tool）でビルドします。リポジトリルートで実行してください
（`SagamiCode.wxs` 内の相対パスはルート基準です）。

```powershell
dotnet tool install --global wix --version 5.0.2
wix extension add --global WixToolset.UI.wixext/5.0.2
cargo build --release -p sagamicode-ui
wix build installer/SagamiCode.wxs -arch x64 `
  -ext WixToolset.UI.wixext `
  -d Version=0.1.0 `
  -d ExePath=target\release\sagami-code.exe `
  -o SagamiCode-0.1.0-Windows-Setup.msi
```

- インストール先: `C:\Program Files\SagamiCode`
- スタートメニューにショートカットを作成（デスクトップは任意フィーチャ）
- 新しいバージョンを入れると旧バージョンは自動で置き換わります（MajorUpgrade）
- アンインストールは「設定 > アプリ」から。設定ファイル（`%APPDATA%\SagamiCode`）は残ります

GitHub Actions（`.github/workflows/release.yml`）では、タグ `v*` のpushで
WiX 5.0.2を使ってzipとMSIの両方をビルドしてReleaseに添付します。
