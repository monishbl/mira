<#
.SYNOPSIS
  Removes Mira: start at login, the virtual camera source, the firewall
  rule and %ProgramFiles%\Mira. Your settings (%APPDATA%\mira) stay.
#>
param([switch]$Machine)
$ErrorActionPreference = "Stop"
$dest = Join-Path $env:ProgramFiles "Mira"
$exe = Join-Path $dest "mirad.exe"
$dll = Join-Path $dest "mira_vcam.dll"

if ($Machine) {
    if (Test-Path $dll) {
        Start-Process regsvr32.exe -ArgumentList "/u", "/s", "`"$dll`"" -Wait | Out-Null
    }
    Get-NetFirewallRule -DisplayName "Mira (phones over Wi-Fi)" -ErrorAction SilentlyContinue | Remove-NetFirewallRule
    # Copy this script out first: it lives in the folder being removed.
    Remove-Item -Recurse -Force $dest -ErrorAction SilentlyContinue
    if (Test-Path $dest) { Write-Warning "$dest is still in use (a camera app has the virtual camera open?); remove it after a restart" }
    exit 0
}

if (Test-Path $exe) { & $exe autostart off }
Get-Process mirad -ErrorAction SilentlyContinue |
    Where-Object { $_.Path -and ($_.Path -ieq $exe) } |
    Stop-Process -Force -ErrorAction SilentlyContinue
$tmp = Join-Path $env:TEMP "mira-uninstall.ps1"
Copy-Item $PSCommandPath $tmp -Force
$p = Start-Process powershell.exe -Verb RunAs -Wait -PassThru `
    -ArgumentList "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "`"$tmp`"", "-Machine"
Remove-Item $tmp -ErrorAction SilentlyContinue
if ($p.ExitCode -eq 0) { Write-Host "Mira removed. Settings kept in $env:APPDATA\mira." }
