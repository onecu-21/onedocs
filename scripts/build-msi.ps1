# 설치 파일(MSI)을 만든다. WiX 5가 필요하다:
#   dotnet tool install --global wix --version 5.0.2
param(
    # onedocs.exe, LICENSE, README.md, THIRD-PARTY-LICENSES.txt가 있는 폴더
    [Parameter(Mandatory)][string]$Stage,
    [Parameter(Mandatory)][string]$Out,
    [Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$Version,
    # 설치 파일의 대상 CPU: x64 또는 arm64(Windows on ARM)
    [ValidateSet('x64', 'arm64')][string]$Arch = 'x64',
    # wix 실행 파일 경로
    [string]$Wix = 'wix'
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$stagePath = (Resolve-Path -LiteralPath $Stage).Path
foreach ($name in 'onedocs.exe', 'LICENSE', 'README.md', 'THIRD-PARTY-LICENSES.txt') {
    if (-not (Test-Path -LiteralPath (Join-Path $stagePath $name))) { throw "$name 이(가) 없습니다" }
}

# Util: 실행 중인 앱을 닫는 CloseApplication. UI: 설치 화면(진행, 완료, 오류)과 한국어 문구.
$installed = & $Wix extension list -g | Out-String
foreach ($extension in 'WixToolset.Util.wixext', 'WixToolset.UI.wixext') {
    if ($installed -notmatch [regex]::Escape($extension)) {
        & $Wix extension add -g "$extension/5.0.2"
        if ($LASTEXITCODE) { throw "wix extension add 실패 ($LASTEXITCODE)" }
    }
}

& $Wix build (Join-Path $root 'installer\onedocs.wxs') -arch $Arch `
    -ext WixToolset.Util.wixext -ext WixToolset.UI.wixext -culture ko-KR `
    -d "Version=$Version" -d "Root=$root" -d "Stage=$stagePath" `
    -pdbtype none -o $Out
if ($LASTEXITCODE) { throw "wix build 실패 ($LASTEXITCODE)" }
"만든 설치 파일: $Out (버전 $Version, $Arch)"
