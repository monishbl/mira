<#
.SYNOPSIS
  Builds every Windows download of Mira in one go:
    dist\Mira-Setup-<version>-x64.exe   (Inno Setup 6 wizard, packaging\windows\mira.iss)
    dist\Mira-<version>-x64.msi         (WiX Toolset v5, packaging\windows\mira.wxs)
    dist\mira-windows-<version>-x64.zip (folder with install.ps1, from build-windows.ps1)
    dist\SHA256SUMS-windows.txt

.DESCRIPTION
  Needs, besides what build-windows.ps1 needs (Rust MSVC, VS Build Tools,
  pnpm unless -NoAdmin):
    - Inno Setup 6 (https://jrsoftware.org/isinfo.php; ISCC.exe),
    - WiX Toolset v5 CLI (https://github.com/wixtoolset/wix/releases,
      wix-cli-x64.msi, or `dotnet tool install --global wix --version 5.*`)
      with its extensions:
        wix extension add -g WixToolset.Firewall.wixext/5.0.2
        wix extension add -g WixToolset.Util.wixext/5.0.2
        wix extension add -g WixToolset.UI.wixext/5.0.2
  The version comes from Cargo.toml ([workspace.package] version).
  Nothing is signed: Windows SmartScreen warns on first download/run
  ("Windows protected your PC" > More info > Run anyway).

.PARAMETER NoAdmin
  Don't rebuild the admin panel (use admin\build as it is).

.PARAMETER NoBuild
  Package what build-windows.ps1 staged last time (dist\mira-windows-<version>-x64).

.PARAMETER Adb
  Folder with adb.exe + its DLLs to bundle (see build-windows.ps1).
#>
param(
    [switch]$NoAdmin,
    [switch]$NoBuild,
    [string]$Adb = ""
)
$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Set-Location $root

$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
# MSI versions are numeric (major.minor.build); 1.21.0-beta.1 -> 1.21.0.
$msiVersion = ($version -split '[-+]')[0]
$dist = Join-Path $root "dist"
$stage = Join-Path $dist "mira-windows-$version-x64"
$zip = "$stage.zip"
$exe = Join-Path $dist "Mira-Setup-$version-x64.exe"
$msi = Join-Path $dist "Mira-$version-x64.msi"

if (-not $NoBuild) {
    $a = @{ NoAdmin = $NoAdmin }
    if ($Adb) { $a.Adb = $Adb }
    & (Join-Path $PSScriptRoot "build-windows.ps1") @a
}
foreach ($f in "mirad.exe", "mira_vcam.dll", "LICENSE") {
    if (-not (Test-Path (Join-Path $stage $f))) { throw "$stage\$f missing: run without -NoBuild" }
}
$hasAdb = if (Test-Path (Join-Path $stage "adb.exe")) { 1 } else { 0 }

# ---- VB-CABLE (phone as microphone) ------------------------------------------
# VB-Audio's donationware virtual cable, bundled as is (their licensing page
# allows it with credit: www.vb-cable.com, "VB-CABLE is a donationware, all
# participations are welcome"). Pinned by checksum.
$cableUrl = "https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack46.zip"
$cableSha = "bc44e8974191a5a2427d6c979e2dab08dbb09925f3f435dfa2f0ba3e45b6eb90"
$cableZip = Join-Path $dist "VBCABLE_Driver_Pack46.zip"
if (-not (Test-Path $cableZip) -or (Get-FileHash $cableZip -Algorithm SHA256).Hash.ToLower() -ne $cableSha) {
    Invoke-WebRequest -UseBasicParsing $cableUrl -OutFile $cableZip
}
if ((Get-FileHash $cableZip -Algorithm SHA256).Hash.ToLower() -ne $cableSha) { throw "VB-CABLE download doesn't match its checksum" }
$cableDir = Join-Path $stage "vbcable"
if (Test-Path $cableDir) { Remove-Item -Recurse -Force $cableDir }
Expand-Archive -Force $cableZip $cableDir
Set-Content -Path (Join-Path $cableDir "ABOUT.txt") -Value "VB-CABLE Virtual Audio Device by VB-Audio Software - www.vb-cable.com`r`nVB-CABLE is a donationware, all participations are welcome.`r`nMira installs it so your phone can be a microphone on this PC."

# ---- Setup .exe (Inno Setup 6) ------------------------------------------------
$iscc = @(
    (Get-Command ISCC.exe -ErrorAction SilentlyContinue | ForEach-Object Source),
    "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
    "$env:ProgramFiles\Inno Setup 6\ISCC.exe",
    "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
) | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
if (-not $iscc) { throw "Inno Setup 6 (ISCC.exe) not found" }
Write-Host "==> $exe"
& $iscc /Q "/DAppVersion=$version" "/DSourceDir=$stage" "/DOutputDir=$dist" packaging\windows\mira.iss
if ($LASTEXITCODE -ne 0) { throw "ISCC failed ($LASTEXITCODE)" }

# ---- MSI (WiX v5) -------------------------------------------------------------
$wix = Get-Command wix.exe -ErrorAction SilentlyContinue | ForEach-Object Source
if (-not $wix -and (Test-Path "$env:ProgramFiles\WiX Toolset v5.0\bin\wix.exe")) { $wix = "$env:ProgramFiles\WiX Toolset v5.0\bin\wix.exe" }
if (-not $wix) { throw "WiX Toolset v5 (wix.exe) not found" }

# WixUI's license page wants RTF: the plain GPL text, one paragraph per line.
$obj = Join-Path $dist "obj-windows"
New-Item -ItemType Directory -Force $obj | Out-Null
$rtf = Join-Path $obj "LICENSE.rtf"
$sb = New-Object System.Text.StringBuilder
[void]$sb.Append("{\rtf1\ansi\ansicpg1252\deff0{\fonttbl{\f0\fmodern Consolas;}}\fs16`r`n")
foreach ($line in Get-Content LICENSE) {
    $esc = $line.Replace('\', '\\').Replace('{', '\{').Replace('}', '\}')
    [void]$sb.Append($esc).Append("\par`r`n")
}
[void]$sb.Append("}")
[IO.File]::WriteAllText($rtf, $sb.ToString(), [Text.Encoding]::ASCII)

Write-Host "==> $msi"
Push-Location packaging\windows
try {
    & $wix build -arch x64 -nologo `
        -ext WixToolset.Firewall.wixext -ext WixToolset.Util.wixext -ext WixToolset.UI.wixext `
        -d "AppVersion=$msiVersion" -d "SourceDir=$stage" -d "HasAdb=$hasAdb" -d "LicenseRtf=$rtf" `
        -intermediatefolder (Join-Path $obj "wix") -o $msi mira.wxs
    if ($LASTEXITCODE -ne 0) { throw "wix build failed ($LASTEXITCODE)" }
} finally { Pop-Location }
Remove-Item ([IO.Path]::ChangeExtension($msi, ".wixpdb")) -ErrorAction SilentlyContinue
Remove-Item -Recurse -Force $obj -ErrorAction SilentlyContinue

# ---- checksums ----------------------------------------------------------------
$sums = foreach ($f in $exe, $msi, $zip) {
    "{0}  {1}" -f (Get-FileHash $f -Algorithm SHA256).Hash.ToLower(), (Split-Path $f -Leaf)
}
$sums | Set-Content -Encoding ASCII (Join-Path $dist "SHA256SUMS-windows.txt")
Write-Host ""
foreach ($f in $exe, $msi, $zip) { "{0,10:N0}  {1}" -f (Get-Item $f).Length, (Split-Path $f -Leaf) }
Write-Host ""
$sums
