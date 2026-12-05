<#
.SYNOPSIS
  Builds Mira for Windows into dist\mira-windows-<version>-x64\ and a .zip of it.
  scripts\package-windows.ps1 runs this and also makes the Setup .exe and .msi.
  No installer framework: the folder carries install.ps1 / uninstall.ps1.

.DESCRIPTION
  Run on Windows 10/11 x64 with Rust (MSVC toolchain + Visual Studio Build
  Tools), and pnpm for the admin panel. Then on the target PC, from the
  unzipped folder:

      powershell -ExecutionPolicy Bypass -File .\install.ps1

  install.ps1 asks for administrator rights once (UAC) to:
    - copy everything to %ProgramFiles%\Mira (the camera's media source must
      live where Windows' Frame Server service can read it: not in a user
      profile),
    - register the virtual camera's media source (regsvr32, HKLM: the Frame
      Server loads it, so per-user registration can't work; no driver and
      no signing involved),
    - allow inbound TCP 7701 (phones over Wi-Fi) on private networks only,
  and then, as you, turns on start at login (HKCU Run key, headless) and
  starts Mira.

.PARAMETER NoAdmin
  Skip building the admin panel (use admin\build as it is).

.PARAMETER Adb
  Folder with adb.exe, AdbWinApi.dll and AdbWinUsbApi.dll to bundle (default:
  found on PATH or under %LOCALAPPDATA%\Android\Sdk\platform-tools). Without
  one, USB needs adb installed separately; Wi-Fi works regardless.
#>
param(
    [switch]$NoAdmin,
    [string]$Adb = ""
)
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")

$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$out = "dist\mira-windows-$version-x64"
Write-Host "==> Mira $version for Windows -> $out"
if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force $out | Out-Null

if (-not $NoAdmin) {
    Write-Host "==> admin panel"
    Push-Location admin
    pnpm install --frozen-lockfile | Out-Null
    pnpm build | Out-Null
    Pop-Location
}

Write-Host "==> mirad + virtual camera source"
cargo build --release -p mira-daemon -p mira-vcam
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
Copy-Item target\release\mirad.exe $out
Copy-Item target\release\mira_vcam.dll $out

# adb, so USB works without the Android SDK.
if (-not $Adb) {
    $onPath = Get-Command adb.exe -ErrorAction SilentlyContinue
    if ($onPath) { $Adb = Split-Path $onPath.Source }
    elseif (Test-Path "$env:LOCALAPPDATA\Android\Sdk\platform-tools\adb.exe") { $Adb = "$env:LOCALAPPDATA\Android\Sdk\platform-tools" }
}
if ($Adb) {
    foreach ($f in "adb.exe", "AdbWinApi.dll", "AdbWinUsbApi.dll") {
        if (Test-Path (Join-Path $Adb $f)) { Copy-Item (Join-Path $Adb $f) $out }
    }
    Write-Host "    bundled adb from $Adb"
} else {
    Write-Warning "no adb found: USB will need adb on PATH (Wi-Fi works without it)"
}

Copy-Item scripts\windows\install.ps1, scripts\windows\uninstall.ps1 $out
Copy-Item LICENSE $out
@"
Mira $version for Windows

Install:   right-click install.ps1 > Run with PowerShell
           (or: powershell -ExecutionPolicy Bypass -File .\install.ps1)
Uninstall: powershell -ExecutionPolicy Bypass -File "$env:ProgramFiles\Mira\uninstall.ps1"

Admin panel: http://127.0.0.1:7700 (also from the tray icon).
Phone mic as a PC microphone needs a virtual audio cable
(VB-CABLE, or VirtualDrivers' Virtual-Audio-Driver); the Audio page says
which one Mira found.
"@ | Set-Content -Encoding UTF8 (Join-Path $out "README.txt")

$sha = Get-ChildItem $out -File | ForEach-Object { "{0}  {1}" -f (Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLower(), $_.Name }
$sha | Set-Content -Encoding ASCII (Join-Path $out "SHA256SUMS")

$zip = "$out.zip"
if (Test-Path $zip) { Remove-Item $zip }
Compress-Archive -Path "$out\*" -DestinationPath $zip
Copy-Item "$out\mirad.exe" dist\mirad.exe -Force   # for build-release.sh's latest.json
Write-Host "==> $zip"
