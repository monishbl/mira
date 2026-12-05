<#
.SYNOPSIS
  Installs Mira from this folder (made by scripts\build-windows.ps1).

  As you:            start at login (HKCU Run key, headless conhost) and start Mira.
  As administrator:  (one UAC prompt, -Machine) copy to %ProgramFiles%\Mira,
                     register the virtual camera source, firewall rules:
                     TCP 7701 allowed on private networks, blocked on
                     public ones (so Windows doesn't ask).
#>
param(
    [switch]$Machine,
    [string]$From = $PSScriptRoot
)
$ErrorActionPreference = "Stop"
$dest = Join-Path $env:ProgramFiles "Mira"
$exe = Join-Path $dest "mirad.exe"
$dll = Join-Path $dest "mira_vcam.dll"
$rule = "Mira (phones over Wi-Fi)"
$publicRule = "Mira (not on public networks)"

function Stop-InstalledMira {
    # adb too: the server mirad started keeps the bundled adb.exe locked.
    Get-Process mirad, adb -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -and ($_.Path -like "$dest\*") } |
        Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 500
}

if ($Machine) {
    try {
        New-Item -ItemType Directory -Force $dest | Out-Null
        Stop-InstalledMira
        foreach ($f in Get-ChildItem $From -File) {
            $target = Join-Path $dest $f.Name
            try {
                Copy-Item $f.FullName $target -Force
            } catch {
                # The Frame Server keeps the camera DLL loaded while an app
                # uses the camera: a loaded DLL can be renamed, not replaced.
                $old = "$target.old-$(Get-Date -Format yyyyMMddHHmmss)"
                Rename-Item $target $old
                Copy-Item $f.FullName $target -Force
            }
        }
        Get-ChildItem $dest -File | Unblock-File
        Get-ChildItem $dest -Filter "*.old-*" | Remove-Item -ErrorAction SilentlyContinue

        if (Test-Path $dll) {
            $p = Start-Process regsvr32.exe -ArgumentList "/s", "`"$dll`"" -Wait -PassThru
            if ($p.ExitCode -ne 0) { Write-Warning "registering the virtual camera failed (regsvr32 exit $($p.ExitCode))" }
        }

        Get-NetFirewallRule -DisplayName $rule, $publicRule -ErrorAction SilentlyContinue | Remove-NetFirewallRule
        New-NetFirewallRule -DisplayName $rule -Direction Inbound -Action Allow -Protocol TCP -LocalPort 7701 `
            -Profile Private -Program $exe | Out-Null
        # On a Public network no rule above applies, so Windows would ask
        # "allow public and private networks?" when Mira starts listening,
        # and "Allow" would open it on public Wi-Fi too. Say no up front.
        New-NetFirewallRule -DisplayName $publicRule -Direction Inbound -Action Block -Profile Public `
            -Program $exe | Out-Null
        exit 0
    } catch {
        Write-Error $_
        Read-Host "Install failed. Press Enter to close"
        exit 1
    }
}

# --- as the user --------------------------------------------------------------
Write-Host "Installing Mira to $dest (Windows asks for administrator rights once)..."
$elevArgs = @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "`"$PSCommandPath`"", "-Machine", "-From", "`"$From`"")
$p = Start-Process powershell.exe -Verb RunAs -ArgumentList $elevArgs -Wait -PassThru
if ($p.ExitCode -ne 0) { throw "the administrator part failed (exit $($p.ExitCode))" }

& $exe autostart on
Stop-InstalledMira
Start-Process (Join-Path $env:SystemRoot "System32\conhost.exe") -ArgumentList "--headless", "`"$exe`""
Write-Host ""
Write-Host "Mira is running (tray icon). Admin panel: http://127.0.0.1:7700"
Write-Host "Wi-Fi: phones on a network Windows calls Private can connect; on a Public one, use USB or switch the network to Private."
