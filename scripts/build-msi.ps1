# 설치 파일(MSI)을 만든다. WiX 5가 필요하다:
#   dotnet tool install --global wix --version 5.0.2
param(
    # onedocs.exe, LICENSE, README.md, THIRD-PARTY-LICENSES.txt가 있는 폴더
    [Parameter(Mandatory)][string]$Stage,
    [Parameter(Mandatory)][string]$Out,
    [Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$Version,
    # wix 실행 파일 경로
    [string]$Wix = 'wix'
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$stagePath = (Resolve-Path -LiteralPath $Stage).Path
foreach ($name in 'onedocs.exe', 'LICENSE', 'README.md', 'THIRD-PARTY-LICENSES.txt') {
    if (-not (Test-Path -LiteralPath (Join-Path $stagePath $name))) { throw "$name 이(가) 없습니다" }
}

& $Wix build (Join-Path $root 'installer\onedocs.wxs') -arch x64 `
    -d "Version=$Version" -d "Root=$root" -d "Stage=$stagePath" `
    -pdbtype none -o $Out
if ($LASTEXITCODE) { throw "wix build 실패 ($LASTEXITCODE)" }
"만든 설치 파일: $Out (버전 $Version)"
