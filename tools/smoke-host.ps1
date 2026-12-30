param([string]$Executable = (Join-Path $PSScriptRoot '../target/release/KikitaWoWAddonManager.exe'))

$ErrorActionPreference = 'Stop'
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class KikitaSmokeWin32 {
    [DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr parent, int id);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] public static extern IntPtr SendMessageTimeoutW(IntPtr window, uint msg, UIntPtr w, IntPtr l, uint flags, uint timeout, out UIntPtr result);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr window, uint msg, UIntPtr w, IntPtr l);
}
'@

$exe = (Resolve-Path -LiteralPath $Executable).Path
$sandbox = Join-Path (Split-Path -Parent (Split-Path -Parent $exe)) ('smoke-' + [guid]::NewGuid().ToString('N'))
$null = New-Item -ItemType Directory -Path $sandbox
$copy = Join-Path $sandbox 'KikitaWoWAddonManager.exe'
Copy-Item -LiteralPath $exe -Destination $copy
$marker = Join-Path $sandbox 'KikitaWoWModules/voice-input'
$null = New-Item -ItemType Directory -Path $marker -Force
Copy-Item -LiteralPath (Join-Path $PSScriptRoot '../vendor/voice/modules/voice-input.json') -Destination (Join-Path $marker 'module.json')
$data = Join-Path $sandbox 'data'
$null = New-Item -ItemType Directory -Path $data
$start = [System.Diagnostics.ProcessStartInfo]::new($copy)
$start.UseShellExecute = $false
$start.Environment['LOCALAPPDATA'] = $data
$start.Environment['KIKITA_WOW_VOICE_HOME'] = $data
$process = [System.Diagnostics.Process]::Start($start)
try {
    $window = [IntPtr]::Zero
    for ($i = 0; $i -lt 100; $i++) {
        Start-Sleep -Milliseconds 100
        $process.Refresh()
        if ($process.HasExited) { throw "Программа завершилась с кодом $($process.ExitCode)" }
        $window = $process.MainWindowHandle
        if ($window -ne [IntPtr]::Zero) { break }
    }
    if ($window -eq [IntPtr]::Zero) { throw 'Окно не появилось' }
    function Assert-Visible([int]$Id) {
        $control = [KikitaSmokeWin32]::GetDlgItem($window, $Id)
        if ($control -eq [IntPtr]::Zero -or ![KikitaSmokeWin32]::IsWindowVisible($control)) { throw "Элемент $Id не виден" }
    }
    function Click-Control([int]$Id) {
        Assert-Visible $Id
        $control = [KikitaSmokeWin32]::GetDlgItem($window, $Id)
        $result = [UIntPtr]::Zero
        if ([KikitaSmokeWin32]::SendMessageTimeoutW($control, 0xF5, [UIntPtr]::Zero, [IntPtr]::Zero, 2, 5000, [ref]$result) -eq [IntPtr]::Zero) { throw "Кнопка $Id не ответила" }
        Start-Sleep -Milliseconds 300
    }
    Assert-Visible 11
    Click-Control 21
    Assert-Visible 30
    Click-Control 22
    Assert-Visible 40
    Click-Control 20
    Assert-Visible 11
    if (![KikitaSmokeWin32]::PostMessageW($window, 0x10, [UIntPtr]::Zero, [IntPtr]::Zero)) { throw 'Не удалось закрыть окно' }
    if (!$process.WaitForExit(10000)) { throw 'Программа не завершилась' }
    if ($process.ExitCode -ne 0) { throw "Код завершения $($process.ExitCode)" }
    if (Test-Path -LiteralPath (Join-Path $data 'model')) { throw 'Модель создана без установки' }
    Write-Output 'Проверены запуск, вкладки и закрытие без активации Voice.'
} finally {
    if (!$process.HasExited) {
        if ($window -ne [IntPtr]::Zero) { $null = [KikitaSmokeWin32]::PostMessageW($window, 0x10, [UIntPtr]::Zero, [IntPtr]::Zero) }
        if (!$process.WaitForExit(5000)) { $process.Kill(); $process.WaitForExit() }
    }
    $process.Dispose()
    $resolved = (Resolve-Path -LiteralPath $sandbox).Path
    $parent = (Resolve-Path -LiteralPath (Split-Path -Parent $sandbox)).Path
    if ((Split-Path -Parent $resolved) -eq $parent -and (Split-Path -Leaf $resolved) -match '^smoke-[0-9a-f]{32}$') {
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
