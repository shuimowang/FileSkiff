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
$artifact = Get-Item -LiteralPath $destination
# The size goal applies to the portable EXE before any download compression.
if ($artifact.Length -ge 30MB) {
    Write-Warning ('FileSkiff.exe is {0:N2} MiB. Check the release profile and new dependencies against the 30 MiB goal.' -f ($artifact.Length / 1MB))
}
$artifact
