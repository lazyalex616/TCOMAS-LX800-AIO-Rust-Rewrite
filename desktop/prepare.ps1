$ErrorActionPreference="Stop"
Push-Location $PSScriptRoot
try {
  cargo build --manifest-path ../Cargo.toml --locked --release --jobs 2 --target-dir ../target
  if ($LASTEXITCODE) { throw 'Engine build failed' }
  $dir='src-tauri/engine'
  New-Item -ItemType Directory -Force "$dir/built-in","$dir/thumbs" | Out-Null
  Copy-Item -LiteralPath ../target/release/lx800-studio.exe -Destination "$dir/LumaArc.exe" -Force
  foreach ($name in '晨曦微澜','极夜山岚','流光海岸') {
    Copy-Item -LiteralPath "../built-in/$name.mp4" -Destination "$dir/built-in"
    Copy-Item -LiteralPath "../thumbs/$name.jpg" -Destination "$dir/thumbs"
  }
} finally { Pop-Location }
