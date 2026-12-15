#Requires -Version 7.2
param(
    [Parameter(Mandatory)][string]$File,
    [string]$Program = 'fileskiff.exe',
    [string]$IndexRoot
)
$ErrorActionPreference = 'Stop'
if (-not [IO.Path]::IsPathFullyQualified($File)) { throw 'Pass an absolute path' }
$id = [guid]::NewGuid().ToString('N')
$start = [Diagnostics.ProcessStartInfo]::new($Program)
$start.UseShellExecute = $false
$start.CreateNoWindow = $true
$start.RedirectStandardOutput = $true
$start.RedirectStandardError = $true
$start.StandardOutputEncoding = [Text.Encoding]::UTF8
$start.StandardErrorEncoding = [Text.Encoding]::UTF8
$argv = @('--select', $File, '--reuse', '--wait-ready', '--timeout-ms', '5000',
          '--json', '--no-dialog', '--request-id', $id)
if ($IndexRoot) { $argv += @('--index-root', $IndexRoot) }
foreach ($argument in $argv) { $start.ArgumentList.Add($argument) }
$process = [Diagnostics.Process]::Start($start)
try {
    $stdout = $process.StandardOutput.ReadToEndAsync()
    $stderr = $process.StandardError.ReadToEndAsync()
    if (-not $process.WaitForExit(10000)) { throw 'Outcome unknown. Do not retry.' }
    $result = $stdout.GetAwaiter().GetResult() | ConvertFrom-Json
    if ($result.requestId -cne $id) { throw 'Response ID mismatch' }
    if ($process.ExitCode -ne 0 -or $result.ok -ne $true -or $result.status -ne 'ready') {
        $safe = $process.ExitCode -ne 0 -and $result.ok -eq $false -and
                $result.safeToRetry -is [bool] -and $result.safeToRetry
        throw "$($result.error) safeToRetry=$safe"
    }
    $result
} finally {
    $process.Dispose()
}
