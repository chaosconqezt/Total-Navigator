$ErrorActionPreference = "Stop"

function Invoke-CargoTest([string]$Label, [string[]]$Arguments) {
    Write-Host "`n=== $Label ==="
    # PowerShell 5.1 превращает stderr cargo в ErrorRecord, а `$ErrorActionPreference = Stop`
    # делает из него остановку ещё до проверки кода возврата. `Start-Process` отдаёт потоки
    # консоли как есть и возвращает настоящий ExitCode.
    $process = Start-Process -FilePath "cargo" -ArgumentList $Arguments -NoNewWindow -Wait -PassThru
    if ($process.ExitCode -ne 0) {
        throw "cargo $($Arguments -join ' ') failed with exit code $($process.ExitCode)"
    }
}

# Windows runtime checks for core/filesystem/platform code and the headless protocol.
# Deliberately excludes tn-ui, tn-app and tn-gui-tests: this runner does not build GUI.
Invoke-CargoTest "Core models and protocol types" @("test", "--locked", "-p", "tn-core")
Invoke-CargoTest "Filesystem (includes Windows-only no-replace/name tests)" @("test", "--locked", "-p", "tn-fs")
Invoke-CargoTest "Platform APIs" @("test", "--locked", "-p", "tn-platform")
Invoke-CargoTest "Shell behavior" @("test", "--locked", "-p", "tn-shell")
Invoke-CargoTest "TUI protocol, menus, keyboard routes" @("test", "--locked", "-p", "tn-tui")

Write-Host "`nHeadless Windows test targets passed. This does not certify GUI rendering or the deferred Recycle Bin check."
