# Compiles the 3D client (Bevy) to wasm on Windows and generates web/pkg3d. Requires (once):
#   rustup target add wasm32-unknown-unknown
#   cargo install wasm-bindgen-cli --version 0.2.130
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")
# $ErrorActionPreference does not stop on external programs: check their exit code.
cargo build -p client3d --profile web --target wasm32-unknown-unknown
if ($LASTEXITCODE -ne 0) { Write-Error "The 3D client failed to compile"; exit 1 }
wasm-bindgen --target web --no-typescript --out-dir web/pkg3d target/wasm32-unknown-unknown/web/client3d.wasm
if ($LASTEXITCODE -ne 0) { Write-Error "wasm-bindgen failed"; exit 1 }
# Compressed copy (the server sends it if present: 8 MB instead of 32 MB).
$src = "web/pkg3d/client3d_bg.wasm"
$in = [IO.File]::OpenRead($src)
$out = [IO.File]::Create("$src.gz")
$gz = New-Object IO.Compression.GZipStream($out, [IO.Compression.CompressionLevel]::Optimal)
$in.CopyTo($gz); $gz.Dispose(); $out.Dispose(); $in.Dispose()
Get-ChildItem web/pkg3d
