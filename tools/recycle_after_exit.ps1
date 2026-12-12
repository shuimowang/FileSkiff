# Only the confirmed parent executable goes to the Windows Recycle Bin.
# No paths, script fragments or file lists are accepted from the UI.
$ErrorActionPreference = 'Stop'
$sourceId = [int][Console]::ReadLine()
$expected = [Console]::ReadLine()
if ($expected -notmatch '^[A-Fa-f0-9]{64}$') { exit 1 }
$process = [Diagnostics.Process]::GetProcessById($sourceId)
$null = $process.Handle
$file = $process.MainModule.FileName
Add-Type -AssemblyName Microsoft.VisualBasic
Add-Type -AssemblyName System.Windows.Forms
function Test-FileSkiffImage {
    $item = [IO.FileInfo]::new($file)
    if (!$item.Exists -or $item.Attributes -band [IO.FileAttributes]::ReparsePoint) { return $false }
    $parent = $item.Directory
    while ($parent) {
        if ($parent.Attributes -band [IO.FileAttributes]::ReparsePoint) { return $false }
        $parent = $parent.Parent
    }
    $stream = $item.Open([IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
    $hasher = [Security.Cryptography.SHA256]::Create()
    try {
        $actual = [BitConverter]::ToString($hasher.ComputeHash($stream)).Replace('-', '')
        return $actual -eq $expected
    } finally { $hasher.Dispose(); $stream.Dispose() }
}
if (!(Test-FileSkiffImage)) { exit 2 }
[Console]::WriteLine('READY')
if ([Console]::ReadLine() -ne 'RECYCLE') { exit 0 }
$ok = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String([Console]::ReadLine()))
$failed = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String([Console]::ReadLine()))
$result = $failed
$icon = [Windows.Forms.MessageBoxIcon]::Warning
try {
    if ($process.WaitForExit(20000) -and (Test-FileSkiffImage)) {
        [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile($file,
            [Microsoft.VisualBasic.FileIO.UIOption]::OnlyErrorDialogs,
            [Microsoft.VisualBasic.FileIO.RecycleOption]::SendToRecycleBin,
            [Microsoft.VisualBasic.FileIO.UICancelOption]::ThrowException)
        if (![IO.File]::Exists($file)) {
            $result = $ok
            $icon = [Windows.Forms.MessageBoxIcon]::Information
        }
    }
} catch { $result = $failed }
$null = [Windows.Forms.MessageBox]::Show($result + [Environment]::NewLine + $file,
    'FileSkiff', [Windows.Forms.MessageBoxButtons]::OK, $icon)
