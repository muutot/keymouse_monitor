param(
    [string]$Exe = (Join-Path $PSScriptRoot '..\target\release\keymouse-desktop.exe'),
    [switch]$AfterUi
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$exePath = (Resolve-Path -LiteralPath $Exe).Path
$build = Join-Path $root 'build'
New-Item -ItemType Directory -Path $build -Force | Out-Null
$name = if ($AfterUi) { 'after-ui' } else { 'native-tray' }
$stderr = Join-Path $build "resource-$name.stderr.log"
$stdout = Join-Path $build "resource-$name.stdout.log"
$oldTemp = $env:TEMP
$oldTmp = $env:TMP
$tempDir = Join-Path $build 'resource-tmp'
New-Item -ItemType Directory -Path $tempDir -Force | Out-Null
$env:TEMP = $tempDir
$env:TMP = $tempDir
$oldResource = $env:KEYMOUSE_RESOURCE_TEST
if ($AfterUi) { $env:KEYMOUSE_RESOURCE_TEST = '1' }
$argument = if ($AfterUi) { '--smoke-test' } else { '--resource-test' }
$process = Start-Process -FilePath $exePath -ArgumentList $argument -WorkingDirectory $root -WindowStyle Hidden -PassThru -RedirectStandardError $stderr -RedirectStandardOutput $stdout
try {
    $marker = if ($AfterUi) { 'Smoke tray mode entered' } else { 'Resource test ready' }
    $deadline = [DateTime]::UtcNow.AddSeconds(25)
    while ((Get-Content -LiteralPath $stderr -Raw -ErrorAction SilentlyContinue) -notmatch $marker) {
        if ($process.HasExited -or [DateTime]::UtcNow -gt $deadline) { throw "Test did not reach tray state: $(Get-Content -LiteralPath $stderr -Raw)" }
        Start-Sleep -Milliseconds 250
        $process.Refresh()
    }
    # Allow WebView2 teardown and startup work to settle before sampling.
    Start-Sleep -Seconds 3
    if (-not $AfterUi) {
        $captureLog = Get-Content -LiteralPath $stdout -Raw
        if ($captureLog -notmatch 'keyboard Raw Input armed' -or $captureLog -notmatch 'mouse Raw Input armed') {
            throw "Native keyboard/mouse Raw Input registration not confirmed: $captureLog"
        }
    }
    $process.Refresh()
    $cpuStart = $process.TotalProcessorTime.TotalSeconds
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $samples = @()
    for ($i = 0; $i -lt 6; $i++) {
        Start-Sleep -Milliseconds 1000
        $process.Refresh()
        $samples += [ordered]@{
            working_set_mib = [Math]::Round($process.WorkingSet64 / 1MB, 2)
            private_commit_mib = [Math]::Round($process.PrivateMemorySize64 / 1MB, 2)
            threads = $process.Threads.Count
        }
    }
    $seconds = $watch.Elapsed.TotalSeconds
    $cpuSeconds = $process.TotalProcessorTime.TotalSeconds - $cpuStart
    $all = @(Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId, Name)
    $parents = @($process.Id)
    $children = @()
    do {
        $next = @($all | Where-Object { $_.ParentProcessId -in $parents -and $_.ProcessId -ne $process.Id })
        $children += $next
        $parents = @($next | ForEach-Object { $_.ProcessId })
    } while ($parents.Count -gt 0)
    $result = [ordered]@{
        mode = $name
        native_capture_enabled = -not [bool]$AfterUi
        sample_seconds = [Math]::Round($seconds, 3)
        cpu_seconds = [Math]::Round($cpuSeconds, 6)
        cpu_percent_machine = [Math]::Round(100 * $cpuSeconds / $seconds / [Environment]::ProcessorCount, 4)
        cpu_percent_one_core = [Math]::Round(100 * $cpuSeconds / $seconds, 4)
        descendants = @($children)
        samples = $samples
    }
    $path = Join-Path $build "resource-$name.json"
    $result | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $path -Encoding UTF8
    $process.WaitForExit(25000) | Out-Null
    if (-not $process.HasExited) { throw 'Test did not shut down gracefully' }
    if ($AfterUi) {
        $smoke = Join-Path $tempDir "keymouse-smoke-$($process.Id)\result.json"
        $verification = Get-Content -LiteralPath $smoke -Raw | ConvertFrom-Json
        if (-not $verification.ok) { throw "Smoke verification failed: $($verification | ConvertTo-Json -Depth 2 -Compress)" }
    }
    $result | ConvertTo-Json -Depth 6
    Write-Output "Evidence: $path"
} finally {
    $env:KEYMOUSE_RESOURCE_TEST = $oldResource
    $env:TEMP = $oldTemp
    $env:TMP = $oldTmp
    if (-not $process.HasExited) { Stop-Process -InputObject $process }
}
