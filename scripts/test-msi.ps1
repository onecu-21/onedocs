# 설치 파일을 실제로 설치하고 제거해 본다. 시험용 컴퓨터(CI)에서만 실행한다.
param([Parameter(Mandatory)][string]$Msi)
$ErrorActionPreference = 'Stop'
$msiPath = (Resolve-Path -LiteralPath $Msi).Path
$folder = Join-Path $env:LOCALAPPDATA 'Programs\onedocs'
$shortcut = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\onedocs.lnk'
$command = 'HKCU:\Software\Classes\onedocs.pdf\shell\open\command'

function Invoke-Installer([string[]]$arguments, [string]$log) {
    $process = Start-Process msiexec.exe -ArgumentList ($arguments + @('/qn', '/norestart', '/l*v', "`"$log`"")) -Wait -PassThru
    if ($process.ExitCode -ne 0) {
        Get-Content $log -Tail 60
        throw "msiexec 종료 코드 $($process.ExitCode)"
    }
}

function Assert([bool]$condition, [string]$what) {
    if (-not $condition) { throw "확인 실패: $what" }
    "확인: $what"
}

$log = Join-Path ([IO.Path]::GetTempPath()) 'onedocs-msi.log'
Invoke-Installer @('/i', "`"$msiPath`"") $log
Assert (Test-Path (Join-Path $folder 'onedocs.exe')) '실행 파일 설치'
Assert (Test-Path (Join-Path $folder 'THIRD-PARTY-LICENSES.txt')) '라이선스 고지 설치'
Assert (Test-Path $shortcut) '시작 메뉴 바로가기'
$open = (Get-ItemProperty -LiteralPath $command).'(default)'
Assert ($open -eq "`"$folder\onedocs.exe`" `"%1`"") "연결 프로그램 명령 ($open)"

Invoke-Installer @('/x', "`"$msiPath`"") $log
Assert (-not (Test-Path $folder)) '제거 후 설치 폴더 없음'
Assert (-not (Test-Path $shortcut)) '제거 후 바로가기 없음'
Assert (-not (Test-Path 'HKCU:\Software\Classes\onedocs.pdf')) '제거 후 연결 정보 없음'
