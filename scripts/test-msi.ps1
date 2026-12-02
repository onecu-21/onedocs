# 설치 파일을 실제로 설치, 업데이트, 제거해 본다. 시험용 컴퓨터(CI)에서만 실행한다.
# -OldMsi: 더 낮은 버전의 설치 파일. 있으면 그 위에 -Msi를 덮어 설치하는 업데이트도 시험한다.
param(
    [Parameter(Mandatory)][string]$Msi,
    [string]$OldMsi
)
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

# 설치된 onedocs의 (이름, 버전) 목록.
function Get-Installed {
    # 관리자 권한으로 설치하면 HKLM에, 아니면 HKCU에 기록된다.
    $roots = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall',
        'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall',
        'HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall'
    $roots |
        ForEach-Object { Get-ChildItem $_ -ErrorAction SilentlyContinue } |
        ForEach-Object { Get-ItemProperty $_.PSPath } |
        Where-Object { $_.DisplayName -eq 'onedocs' } |
        ForEach-Object { $_.DisplayVersion }
}

function Get-Default([string]$extension) {
    (Get-ItemProperty -LiteralPath "HKCU:\Software\Classes\$extension" -ErrorAction SilentlyContinue).'(default)'
}

$log = Join-Path ([IO.Path]::GetTempPath()) 'onedocs-msi.log'

if ($OldMsi) {
    # 옛 버전이 깔려 있는 PC에 새 버전을 덮어 설치하면 하나만 남고 새 버전이 되어야 한다.
    $oldPath = (Resolve-Path -LiteralPath $OldMsi).Path
    Invoke-Installer @('/i', "`"$oldPath`"") $log
    $before = @(Get-Installed)
    Assert ($before.Count -eq 1) "옛 버전 설치 ($before)"
    Invoke-Installer @('/i', "`"$msiPath`"") $log
    $after = @(Get-Installed)
    Assert ($after.Count -eq 1) "업데이트 뒤에도 설치는 하나 ($after)"
    Assert ([version]$after[0] -gt [version]$before[0]) "업데이트로 버전이 올라감 ($($before[0]) -> $($after[0]))"
} else {
    Invoke-Installer @('/i', "`"$msiPath`"") $log
}

Assert (Test-Path (Join-Path $folder 'onedocs.exe')) '실행 파일 설치'
Assert (Test-Path (Join-Path $folder 'THIRD-PARTY-LICENSES.txt')) '라이선스 고지 설치'
Assert (Test-Path $shortcut) '시작 메뉴 바로가기'
$open = (Get-ItemProperty -LiteralPath $command).'(default)'
Assert ($open -eq "`"$folder\onedocs.exe`" `"%1`"") "연결 프로그램 명령 ($open)"

# 기본 앱: 설정 목록에 나타나는 등록과, 비어 있던 확장자의 기본 연결.
$registered = (Get-ItemProperty 'HKCU:\Software\RegisteredApplications').onedocs
Assert ($registered -eq 'Software\onedocs\Capabilities') "기본 앱 목록에 등록 ($registered)"
$associations = Get-ItemProperty 'HKCU:\Software\onedocs\Capabilities\FileAssociations'
foreach ($pair in @('.docx=onedocs.docx', '.pdf=onedocs.pdf', '.hwp=onedocs.hwp', '.hwpx=onedocs.hwp')) {
    $extension, $progid = $pair -split '='
    Assert ($associations.$extension -eq $progid) "기본 앱 기능 $extension"
    Assert ((Get-Default $extension) -eq $progid) "기본 연결 $extension"
}

Invoke-Installer @('/x', "`"$msiPath`"") $log
Assert (-not (Test-Path $folder)) '제거 후 설치 폴더 없음'
Assert (-not (Test-Path $shortcut)) '제거 후 바로가기 없음'
Assert (-not (Test-Path 'HKCU:\Software\Classes\onedocs.pdf')) '제거 후 연결 정보 없음'
Assert (-not (Test-Path 'HKCU:\Software\onedocs')) '제거 후 기본 앱 등록 정보 없음'
Assert (-not (Get-ItemProperty 'HKCU:\Software\RegisteredApplications' -ErrorAction SilentlyContinue).onedocs) '제거 후 기본 앱 목록에서 빠짐'
foreach ($extension in '.docx', '.pdf', '.hwp', '.hwpx') {
    $left = Get-Default $extension
    Assert ($left -notlike 'onedocs.*') "제거 후 기본 연결 $extension 없음 ($left)"
}
Assert (@(Get-Installed).Count -eq 0) '제거 후 설치 목록에 없음'

# 설치 화면에서 "기본 앱으로 사용"을 끈 것과 같다(SET_DEFAULT="").
# 기본 앱 목록에는 등록하지만 확장자의 기본 연결은 건드리지 않는다.
Invoke-Installer @('/i', "`"$msiPath`"", 'SET_DEFAULT=""') $log
Assert ((Get-ItemProperty 'HKCU:\Software\RegisteredApplications').onedocs -eq 'Software\onedocs\Capabilities') '끈 경우에도 기본 앱 목록에 등록'
foreach ($extension in '.docx', '.pdf', '.hwp', '.hwpx') {
    $left = Get-Default $extension
    Assert ($left -notlike 'onedocs.*') "끈 경우 기본 연결 $extension 그대로 ($left)"
}
Invoke-Installer @('/x', "`"$msiPath`"") $log
Assert (@(Get-Installed).Count -eq 0) '끈 경우도 제거 후 설치 목록에 없음'
