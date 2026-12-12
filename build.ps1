param(
    [string]$Cargo = "cargo",
    [string]$OutputDirectory = (Join-Path $PSScriptRoot 'dist')
)

$ErrorActionPreference = 'Stop'
$manifest = Join-Path $PSScriptRoot 'Cargo.toml'
& $Cargo build --locked --release --manifest-path $manifest
if ($LASTEXITCODE -ne 0) { throw "FileSkiff build failed ($LASTEXITCODE)" }

$targetDir = if ($env:CARGO_TARGET_DIR) {
    $env:CARGO_TARGET_DIR
} else {
    (& $Cargo metadata --locked --format-version 1 --no-deps --manifest-path $manifest |
        ConvertFrom-Json).target_directory
}
$exe = Join-Path $targetDir 'release\fileskiff.exe'
[void][IO.Directory]::CreateDirectory($OutputDirectory)
$destination = Join-Path $OutputDirectory 'FileSkiff.exe'
Copy-Item -LiteralPath $exe -Destination $destination
Get-Item -LiteralPath $destination
