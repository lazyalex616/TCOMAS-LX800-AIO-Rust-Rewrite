# LumaArc Desktop

Windows 构建会调用 prepare.ps1，生成 Rust 播放引擎并打包三套内置素材。开发模式首次运行前也要执行一次 prepare.ps1。安装版的个人设置和素材目录位于 %LOCALAPPDATA%\io.github.lazyalex616.lumaarc。便携版将 lumaarc-desktop.exe 放在同版 LumaArc.exe 旁边即可复用原目录。

Windows builds run prepare.ps1 to compile the Rust engine and stage the three bundled clips. Run it once before development. The installed app uses its local app data directory. Portable builds look for the matching LumaArc.exe next to lumaarc-desktop.exe.

## GitHub Releases

在签名环境中设置 TAURI_SIGNING_PRIVATE_KEY 和 TAURI_SIGNING_PRIVATE_KEY_PASSWORD，使用与配置公钥匹配的密钥。以下命令在 desktop 目录下执行。将生成的安装包文件名中的空格替换成点，与 latest.json 中的 URL 保持一致。将安装包和 dist/latest.json 一起上传到相应版本的 GitHub Release。

Set TAURI_SIGNING_PRIVATE_KEY and TAURI_SIGNING_PRIVATE_KEY_PASSWORD in the signing environment. The key must match the updater public key. From desktop, run the following commands for the Windows x64 build.

```powershell
npm ci
npx tauri build --bundles nsis
$installer = Get-ChildItem src-tauri/target/release/bundle/nsis/*_1.3.0_x64-setup.exe
node release.mjs "LumaArc Desktop 1.3.0" "windows-x86_64=$($installer.FullName)"
```

The manifest generator verifies each adjacent .sig and embeds it in dist/latest.json. It accepts additional platform=path arguments. Replace spaces in the installer name with periods to match the generated URL. Attach that file and latest.json to the matching GitHub release tag (v1.3.0 for this build). The updater checks on startup and every six hours while the panel is open. Manual checks and installation are under Settings.
