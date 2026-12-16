# MSIインストーラー

WiX v4/v5（dotnet tool）でビルドします。リポジトリルートで実行してください
（`SagamiCode.wxs` 内の相対パスはルート基準です）。

```powershell
dotnet tool install --global wix
cargo build --release -p sagamicode-ui
wix build installer/SagamiCode.wxs -arch x64 `
  -d Version=0.1.0 `
  -d ExePath=target\release\sagami-code.exe `
  -o SagamiCode-v0.1.0-windows-x64.msi
```

- インストール先: `C:\Program Files\SagamiCode`
- スタートメニューにショートカットを作成（デスクトップは任意フィーチャ）
- 新しいバージョンを入れると旧バージョンは自動で置き換わります（MajorUpgrade）
- アンインストールは「設定 > アプリ」から。設定ファイル（`%APPDATA%\SagamiCode`）は残ります

GitHub Actions（`.github/workflows/release.yml`）では、タグ `v*` のpushで
zipとMSIの両方をビルドしてReleaseに添付します。
