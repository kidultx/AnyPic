#Requires -Version 7.0
[CmdletBinding()]
param([Parameter(Mandatory)][string]$ExecutablePath)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (-not $IsWindows -or $env:GITHUB_ACTIONS -ne 'true') {
    throw 'This smoke test is restricted to the Windows GitHub Actions runner, not a user desktop.'
}
$executable = (Resolve-Path -LiteralPath $ExecutablePath).Path
if (-not [Environment]::UserInteractive) {
    Write-Output 'SKIPPED: runner session is non-interactive; native GUI/capture/clipboard acceptance was not performed.'
    return
}

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class AnyPicSmokeNative {
    [DllImport("user32.dll", SetLastError = true)]
    public static extern IntPtr OpenInputDesktop(uint flags, bool inherit, uint access);
    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool CloseDesktop(IntPtr desktop);
    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool IsHungAppWindow(IntPtr window);
}
'@
$desktop = [AnyPicSmokeNative]::OpenInputDesktop(0, $false, 1) # DESKTOP_READOBJECTS; no desktop switch
if ($desktop -eq [IntPtr]::Zero) {
    $code = [Runtime.InteropServices.Marshal]::GetLastWin32Error()
    Write-Output "SKIPPED: runner input desktop is unavailable (Win32 $code); no GUI/capture/clipboard acceptance."
    return
}
if (-not [AnyPicSmokeNative]::CloseDesktop($desktop)) {
    throw 'Could not close the input-desktop probe handle.'
}

$scratch = Join-Path ([IO.Path]::GetTempPath()) ('anypic-windows-smoke-' + [Guid]::NewGuid().ToString('N'))
if (Test-Path -LiteralPath $scratch) { throw 'Smoke scratch directory already exists.' }
[void][IO.Directory]::CreateDirectory($scratch)
$process = $null
$started = $false
try {
    $appdata = Join-Path $scratch 'appdata'
    $settings = Join-Path $appdata 'AnyPic'
    [void][IO.Directory]::CreateDirectory($settings)
    [IO.File]::WriteAllText((Join-Path $settings 'settings.json'),
        '{"shot_shortcut":false,"shot_copy_to_clipboard":false}', [Text.UTF8Encoding]::new($false))
    # A generated opaque 2x2 RGBA PNG, not a desktop screenshot or private input.
    [byte[]]$png = 137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 2, 8, 6, 0, 0, 0, 114, 182, 13, 36, 0, 0, 0, 27, 73, 68, 65, 84, 120, 156, 99, 240, 119, 123, 250, 255, 246, 171, 127, 255, 25, 222, 125, 250, 255, 95, 94, 211, 252, 63, 0, 107, 108, 11, 152, 12, 70, 199, 0, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130
    $source = Join-Path $scratch 'synthetic input.png'
    [IO.File]::WriteAllBytes($source, $png)

    $process = [Diagnostics.Process]::new()
    $process.StartInfo.FileName = $executable
    $process.StartInfo.UseShellExecute = $false
    $process.StartInfo.WorkingDirectory = $scratch
    $process.StartInfo.ArgumentList.Add($source)
    $process.StartInfo.Environment['APPDATA'] = $appdata
    $process.StartInfo.RedirectStandardOutput = $true
    $process.StartInfo.RedirectStandardError = $true
    $started = $process.Start()
    if (-not $started) { throw 'The extracted executable did not start.' }
    $stdout = $process.StandardOutput.ReadToEndAsync()
    $stderr = $process.StandardError.ReadToEndAsync()
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $window = [IntPtr]::Zero
    while ($clock.Elapsed.TotalSeconds -lt 20) {
        $process.Refresh()
        if ($process.HasExited) {
            throw "GUI exited before creating a window (exit $($process.ExitCode)): $($stderr.GetAwaiter().GetResult())"
        }
        $candidate = $process.MainWindowHandle
        if ($candidate -ne [IntPtr]::Zero -and $process.MainWindowTitle -eq 'AnyPic' -and
            [AnyPicSmokeNative]::IsWindowVisible($candidate)) {
            $window = $candidate
            break
        }
        Start-Sleep -Milliseconds 100
    }
    if ($window -eq [IntPtr]::Zero) { throw 'No visible AnyPic window appeared within 20 seconds.' }
    Start-Sleep -Milliseconds 500
    $process.Refresh()
    if ($process.HasExited -or [AnyPicSmokeNative]::IsHungAppWindow($window)) {
        throw 'The extracted GUI exited or became unresponsive after window creation.'
    }
    # WM_CLOSE is directed only to the process created by this test, without global input.
    if (-not $process.CloseMainWindow()) { throw 'The test window did not accept normal close.' }
    if (-not $process.WaitForExit(5000)) { throw 'The GUI did not exit after normal close.' }
    if ($process.ExitCode -ne 0) {
        throw "GUI returned exit $($process.ExitCode): $($stderr.GetAwaiter().GetResult())"
    }
    $diagnostic = $stderr.GetAwaiter().GetResult()
    if ($diagnostic) { Write-Host $diagnostic }
    [void]$stdout.GetAwaiter().GetResult()
    Write-Output 'PASSED: extracted GUI created a visible AnyPic window, stayed responsive and closed with exit 0; synthetic PNG supplied. Startup evidence only, not capture/clipboard/full UI acceptance.'
}
finally {
    if ($null -ne $process) {
        try {
            if ($started -and -not $process.HasExited) {
                $process.Kill($true)
                [void]$process.WaitForExit(5000)
            }
        }
        finally { $process.Dispose() }
    }
    # This invocation created the uniquely named directory and all of its test files.
    Remove-Item -LiteralPath $scratch -Recurse -Force
}
