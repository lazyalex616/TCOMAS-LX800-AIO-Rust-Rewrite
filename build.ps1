# Build a redistributable folder from a clean checkout. No user profile is copied.
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$env:CARGO_TARGET_DIR = Join-Path $PSScriptRoot 'target'
cargo build --release --locked
if ($LASTEXITCODE) { throw 'Build failed' }
$dest = Join-Path $PSScriptRoot 'dist\LumaArc'
foreach ($folder in @($dest, "$dest\built-in", "$dest\thumbs")) {
    New-Item -ItemType Directory -Path $folder -Force | Out-Null
}
Copy-Item -LiteralPath 'target\release\lx800-studio.exe' -Destination "$dest\LumaArc.exe"
foreach ($name in @('晨曦微澜','极夜山岚','流光海岸')) {
    Copy-Item -LiteralPath "built-in\$name.mp4" -Destination "$dest\built-in"
    Copy-Item -LiteralPath "thumbs\$name.jpg" -Destination "$dest\thumbs"
}
Copy-Item -LiteralPath 'thumbs\Clock.jpg' -Destination "$dest\thumbs"
Copy-Item -LiteralPath 'README.md','README.en.md' -Destination $dest
Write-Output "$dest\LumaArc.exe"
