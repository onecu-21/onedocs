# 배포하는 실행 파일에 들어간 라이브러리의 라이선스 고지를 한 파일로 모은다.
param([Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'

$metadata = cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc | ConvertFrom-Json
if ($LASTEXITCODE) { throw 'cargo metadata 실패' }
$used = @{}
foreach ($node in $metadata.resolve.nodes) { $used[$node.id] = $true }
$packages = $metadata.packages |
    Where-Object { $used[$_.id] -and $_.id -ne $metadata.resolve.root } |
    Sort-Object name, version

# 같은 본문은 한 번만 싣는다.
$texts = [ordered]@{}
function Add-Text([string]$text, [string]$package) {
    $key = ($text -replace '\s+', ' ').Trim()
    if (-not $texts.Contains($key)) {
        $texts[$key] = @{ Text = $text.TrimEnd(); Packages = [Collections.Generic.List[string]]::new() }
    }
    if (-not $texts[$key].Packages.Contains($package)) { $texts[$key].Packages.Add($package) }
}

$list = foreach ($package in $packages) {
    $label = "$($package.name) $($package.version)"
    $directory = Split-Path $package.manifest_path
    $files = Get-ChildItem -LiteralPath $directory -File |
        Where-Object { $_.Name -match '^(LICEN[CS]E|COPYING|COPYRIGHT|NOTICE|UNLICENSE)' }
    foreach ($file in $files) {
        $text = Get-Content -LiteralPath $file.FullName -Raw
        if (-not $text) { continue }
        # Windows에서 받은 심볼릭 링크는 대상 경로만 적힌 파일이 된다.
        if ($text.Length -lt 200 -and $text -notmatch "`n.*`n") {
            $target = Join-Path $directory $text.Trim()
            if (Test-Path -LiteralPath $target -PathType Leaf) { $text = Get-Content -LiteralPath $target -Raw }
        }
        Add-Text $text $label
    }
    "$label — $($package.license)$(if ($package.repository) { " — $($package.repository)" })"
}

$report = [Text.StringBuilder]::new()
[void]$report.AppendLine('onedocs에 포함된 외부 라이브러리 (Third-party libraries)')
[void]$report.AppendLine()
foreach ($line in $list) { [void]$report.AppendLine($line) }
foreach ($entry in $texts.Values) {
    [void]$report.AppendLine()
    [void]$report.AppendLine('=' * 78)
    [void]$report.AppendLine("적용 대상: $($entry.Packages -join ', ')")
    [void]$report.AppendLine('=' * 78)
    [void]$report.AppendLine($entry.Text)
}
Set-Content -LiteralPath $Out -Value $report.ToString() -Encoding utf8
"라이브러리 $($packages.Count)개, 라이선스 본문 $($texts.Count)개"
