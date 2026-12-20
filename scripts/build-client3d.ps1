# Compila el cliente 3D (Bevy) a wasm en Windows y genera web/pkg3d. Necesita (una vez):
#   rustup target add wasm32-unknown-unknown
#   cargo install wasm-bindgen-cli --version 0.2.130
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")
# $ErrorActionPreference no para en programas externos: se mira su código de salida.
cargo build -p client3d --profile web --target wasm32-unknown-unknown
if ($LASTEXITCODE -ne 0) { Write-Error "Falló la compilación del cliente 3D"; exit 1 }
wasm-bindgen --target web --no-typescript --out-dir web/pkg3d target/wasm32-unknown-unknown/web/client3d.wasm
if ($LASTEXITCODE -ne 0) { Write-Error "Falló wasm-bindgen"; exit 1 }
# Copia comprimida (el servidor la manda si existe: 8 MB en vez de 32 MB).
$src = "web/pkg3d/client3d_bg.wasm"
$in = [IO.File]::OpenRead($src)
$out = [IO.File]::Create("$src.gz")
$gz = New-Object IO.Compression.GZipStream($out, [IO.Compression.CompressionLevel]::Optimal)
$in.CopyTo($gz); $gz.Dispose(); $out.Dispose(); $in.Dispose()
Get-ChildItem web/pkg3d
