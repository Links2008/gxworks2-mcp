<#
.SYNOPSIS
    一键下载、校验、安装并配置 GX Works2 MCP (Windows x64 Rust 便携版)。
.EXAMPLE
    irm https://raw.githubusercontent.com/Links2008/gxworks2-mcp/main/install.ps1 | iex
.EXAMPLE
    .\install.ps1 -InstallDir "C:\Apps\GXWorks2-MCP" -Client codex
#>
[CmdletBinding()]
param(
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA 'GXWorks2-MCP'),
    [ValidateSet('none', 'codex', 'claude-code', 'cursor', 'claude-desktop', 'antigravity')]
    [string]$Client = 'none',
    [string]$Tag = '',
    [string]$Archive = '',
    [string]$Sha256 = '',
    [switch]$SkipOfflineCheck,
    [switch]$NoStarPrompt
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)

$Repo = 'Links2008/gxworks2-mcp'
$RepoUrl = "https://github.com/$Repo"

function Test-PreferChinese {
    foreach ($k in @('GXWORKS2_MCP_LANG', 'LANG')) {
        $v = [Environment]::GetEnvironmentVariable($k)
        if ($v) {
            if ($v.ToLowerInvariant().StartsWith('zh')) { return $true }
            if (-not $v.ToLowerInvariant().StartsWith('c')) { return $false }
        }
    }
    return [Globalization.CultureInfo]::CurrentUICulture.Name.StartsWith('zh', [StringComparison]::OrdinalIgnoreCase)
}

function Show-FirstInstallStarPrompt {
    if ($NoStarPrompt -or $env:GXWORKS2_DISABLE_STAR_PROMPT -eq '1') { return }
    $markerDir = Join-Path $env:LOCALAPPDATA 'GXWorks2-MCP'
    New-Item -ItemType Directory -Force -Path $markerDir | Out-Null
    $marker = Join-Path $markerDir '.star-prompted'
    try {
        $fs = [IO.File]::Open($marker, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
        $fs.Dispose()
    } catch {
        return
    }
    Write-Host ''
    if (Test-PreferChinese) {
        Write-Host '✅ GX Works2 MCP 已成功安装！' -ForegroundColor Green
        Write-Host '如果这个开源项目对你有所帮助，欢迎给原作者点一颗 ⭐ Star，你的支持是我持续更新的动力！'
        Write-Host "👉 前往 GitHub 支持作者: $RepoUrl" -ForegroundColor Cyan
    } else {
        Write-Host '✅ GX Works2 MCP has been installed successfully!' -ForegroundColor Green
        Write-Host 'If this open-source project helps you, please consider giving it a ⭐ Star on GitHub — your support keeps updates coming!'
        Write-Host "👉 Support the author on GitHub: $RepoUrl" -ForegroundColor Cyan
    }
}

function Get-ReleaseAsset {
    $headers = @{ 'User-Agent' = 'gxworks2-mcp-installer' }
    if ($Tag) {
        $rel = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/tags/$Tag" -Headers $headers
        $candidates = @($rel)
    } else {
        $candidates = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases?per_page=10" -Headers $headers
    }
    foreach ($r in $candidates) {
        if ($r.draft -or (!$Tag -and $r.prerelease)) { continue }
        $asset = $r.assets | Where-Object { $_.name -match '^GXWorks2-MCP-Rust-.*-Windows-x64\.zip$' } | Select-Object -First 1
        if ($asset) {
            return [pscustomobject]@{
                Tag  = $r.tag_name
                Name = $asset.name
                Url  = $asset.browser_download_url
                Digest = [string]$asset.digest
                Sums = ($r.assets | Where-Object { $_.name -match '^SHA256SUMS(\.txt)?$' } | Select-Object -First 1).browser_download_url
            }
        }
    }
    throw '未在 GitHub Releases 中找到 Windows x64 Rust 便携包。'
}

function Write-GxConfig([string]$Path, [string]$Text, [string]$Previous) {
    $full = [IO.Path]::GetFullPath($Path)
    $temp = "$full.tmp.$([guid]::NewGuid().ToString('N'))"
    try {
        [IO.File]::WriteAllText($temp, $Text, [Text.UTF8Encoding]::new($false))
        if ([IO.File]::Exists($full)) {
            if ([IO.File]::ReadAllText($full) -cne $Previous) { throw '配置已被并发修改，保留原配置。' }
            $backup = "$full.bak.$([guid]::NewGuid().ToString('N'))"
            [IO.File]::Replace($temp,$full,$backup)
            Write-Host "原配置备份：$backup"
        } else {
            [IO.File]::Move($temp,$full)
        }
    } finally {
        if ([IO.File]::Exists($temp)) { [IO.File]::Delete($temp) }
    }
}

function Merge-JsonMcpConfig([string]$ConfigPath, [string]$ExePath) {
    [IO.Directory]::CreateDirectory((Split-Path -Parent $ConfigPath)) | Out-Null
    $raw = if ([IO.File]::Exists($ConfigPath)) { [IO.File]::ReadAllText($ConfigPath) } else { '' }
    $obj = if ($raw.Trim()) { $raw | ConvertFrom-Json } else { [pscustomobject]@{} }
    if (-not $obj.PSObject.Properties['mcpServers']) {
        $obj | Add-Member -NotePropertyName mcpServers -NotePropertyValue ([pscustomobject]@{})
    }
    $entry = $obj.mcpServers.gxworks2
    if (-not $entry) {
        $entry = [pscustomobject]@{command='';args=@();env=[pscustomobject]@{GXWORKS2_MCP_TRANSPORT='stdio'}}
        $obj.mcpServers | Add-Member -NotePropertyName gxworks2 -NotePropertyValue $entry
    } elseif ($entry.command -notmatch '(?i)(^|[\\/])gxworks2-mcp(\.exe)?$') {
        throw '现有条目使用自定义启动器，未覆盖。'
    }
    $entry.command = $ExePath.Replace('\','/')
    $new = $obj | ConvertTo-Json -Depth 100 -WarningAction Stop
    if (($new | ConvertFrom-Json).mcpServers.gxworks2.command -cne $entry.command) { throw '配置读回失败' }
    Write-GxConfig $ConfigPath $new $raw
}

function Merge-CodexToml([string]$ConfigPath, [string]$ExePath) {
    [IO.Directory]::CreateDirectory((Split-Path -Parent $ConfigPath)) | Out-Null
    $raw = if ([IO.File]::Exists($ConfigPath)) { [IO.File]::ReadAllText($ConfigPath) } else { '' }
    $norm = $ExePath.Replace('\','/')
    $sections = [regex]::Matches($raw,'(?ms)^[ \t]*\[mcp_servers\.gxworks2\][ \t]*(?:#[^\n]*)?\r?\n.*?(?=^[ \t]*\[|\z)')
    if ($sections.Count -eq 1) {
        $sec = $sections[0]
        $cmd = [regex]::Matches($sec.Value,'(?m)^[ \t]*command[ \t]*=[ \t]*(?<path>["''][^"''\r\n]*gxworks2-mcp(?:\.exe)?["''])[ \t]*(?:#[^\r\n]*)?\r?$')
        if ($cmd.Count -ne 1) { throw '无法确定现有启动命令，未改动配置。' }
        $part = $cmd[0].Groups['path']
        $offset = $sec.Index + $part.Index
        $new = $raw.Substring(0,$offset) + '"' + $norm + '"' + $raw.Substring($offset+$part.Length)
    } elseif ($raw -match '(?m)^\s*\[.*mcp_servers.*gxworks2') {
        throw '配置结构不明确，未覆盖已有设置。'
    } else {
        $new = $raw + @"

[mcp_servers.gxworks2]
command = "$norm"
args = []

[mcp_servers.gxworks2.env]
GXWORKS2_MCP_TRANSPORT = "stdio"
"@
    }
    Write-GxConfig $ConfigPath $new $raw
}

function Get-GxAssetHash($Asset) {
    if ($Asset.Digest -match '^sha256:([a-fA-F0-9]{64})$') { return $Matches[1] }
    if (!$Asset.Sums) { throw '找不到该 ZIP 的 SHA-256，安装已中止。' }
    $body = (Invoke-WebRequest -Uri $Asset.Sums -UseBasicParsing).Content
    if ($body -is [byte[]]) { $body = [Text.Encoding]::UTF8.GetString($body) }
    $pattern = '(?im)^([a-f0-9]{64})[ \t]+\*?' + [regex]::Escape($Asset.Name) + '[ \t]*\r?$'
    $rows = [regex]::Matches($body,$pattern)
    if ($rows.Count -ne 1) { throw 'SHA256SUMS 中没有唯一匹配的文件名。' }
    return $rows[0].Groups[1].Value
}

if ($SkipOfflineCheck) { throw '升级必须先通过离线自检，不能跳过。' }
$base = [IO.Path]::GetFullPath($InstallDir)
$nonce = [guid]::NewGuid().ToString('N')
$tmpRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$tmpDir = Join-Path $tmpRoot "gxworks2-mcp-install-$nonce"
[IO.Directory]::CreateDirectory($tmpDir) | Out-Null
try {
    $zipPath = Join-Path $tmpDir 'package.zip'
    if ($Archive) {
        if ($Sha256 -notmatch '^[a-fA-F0-9]{64}$') { throw '本地安装必须指定 -Sha256。' }
        $expected = $Sha256
        Copy-Item -LiteralPath $Archive -Destination $zipPath
    } else {
        $asset = Get-ReleaseAsset
        $expected = Get-GxAssetHash $asset
        Invoke-WebRequest -Uri $asset.Url -OutFile $zipPath -UseBasicParsing
    }
    $actual = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash
    if ($expected -ne $actual) { throw 'ZIP SHA-256 校验失败，保留旧版本。' }
    $stageDir = Join-Path $tmpDir 'extract'
    Expand-Archive -LiteralPath $zipPath -DestinationPath $stageDir
    foreach ($file in @('gxworks2-mcp.exe','gxworks2-native-bridge.exe','gxworks2-simulator-worker.exe','gxworks2-diagnose.exe')) {
        if (![IO.File]::Exists((Join-Path $stageDir $file))) { throw "缺少程序 $file" }
    }
    $staged = Join-Path $stageDir 'gxworks2-mcp.exe'
    $version = [string](& $staged --version)
    if ($LASTEXITCODE -ne 0 -or $version -notmatch '^gxworks2-mcp ([a-zA-Z0-9._+-]+)$') { throw '新版无法返回有效版本号。' }
    $build = $Matches[1]
    if (!$Archive -and $asset.Tag -match '^v([0-9]+\.[0-9]+(?:\.[0-9]+)?)$') {
        $tagVersion = $Matches[1]
        if ($tagVersion.Split('.').Count -eq 2) { $tagVersion += '.0' }
        if ($build -ne $tagVersion) { throw '发布标签与程序版本不一致。' }
    }
    $reportDir = Join-Path $tmpDir 'reports'
    [IO.Directory]::CreateDirectory($reportDir) | Out-Null
    & $staged compat-test --offline --report-dir $reportDir
    if ($LASTEXITCODE -ne 0) { throw '新版离线自检失败，保留旧版本。' }
    $reports = @(Get-ChildItem -LiteralPath $reportDir -File -Filter 'GX-compat-*.json')
    if ($reports.Count -ne 1) { throw '未返回唯一的四样本报告。' }
    $report = [IO.File]::ReadAllText($reports[0].FullName) | ConvertFrom-Json
    if ($report.suite -ne 'gxw2-compat-4' -or $report.finished -ne $true -or $report.cases.Count -ne 4 -or
        @($report.cases | Where-Object { $_.result -ne 'offline_pass' }).Count -ne 0) { throw '自检报告未全部通过。' }
    $targetDir = Join-Path $base "$build-$($actual.Substring(0,12))-$($nonce.Substring(0,8))"
    if (Test-Path -LiteralPath $targetDir) { throw '候选目录已存在，不覆盖。' }
    [IO.Directory]::CreateDirectory($base) | Out-Null
    Copy-Item -LiteralPath $stageDir -Destination $targetDir -Recurse
    foreach ($file in (Get-ChildItem -LiteralPath $stageDir -File -Filter '*.exe')) {
        $copy = Join-Path $targetDir $file.Name
        if ((Get-FileHash -LiteralPath $copy).Hash -ne (Get-FileHash -LiteralPath $file.FullName).Hash) { throw '程序副本校验失败。' }
    }
    $mainExe = Join-Path $targetDir 'gxworks2-mcp.exe'
    Write-Host "已核验 $build，旧版保留。新路径 $mainExe"
    switch ($Client) {
        'codex'          { Merge-CodexToml (Join-Path $env:USERPROFILE '.codex\config.toml') $mainExe }
        'claude-code'    { Merge-JsonMcpConfig (Join-Path $env:USERPROFILE '.claude.json') $mainExe }
        'cursor'         { Merge-JsonMcpConfig (Join-Path $env:USERPROFILE '.cursor\mcp.json') $mainExe }
        'claude-desktop' { Merge-JsonMcpConfig (Join-Path $env:APPDATA 'Claude\claude_desktop_config.json') $mainExe }
        'antigravity'    { Merge-JsonMcpConfig (Join-Path $env:USERPROFILE '.gemini\antigravity\mcp_config.json') $mainExe }
        'none' {
            Write-Host ''
            Write-Host '下一步：将以下路径配置到你的 MCP 客户端（Codex / Claude Code / Cursor / Antigravity）：' -ForegroundColor Yellow
            Write-Host "  command = `"$($mainExe.Replace('\', '/'))`""
            Write-Host '若需在其他 GX Works2 版本上启用隔离编辑器编译，请关闭 GX Works2 后运行：'
            Write-Host "  `"$mainExe`" compat-test"
        }
    }

    try { Show-FirstInstallStarPrompt } catch { Write-Warning "安装完成，引导提示不可用。" }
} finally {
    if (([IO.Path]::GetFullPath($tmpDir) -ceq (Join-Path $tmpRoot "gxworks2-mcp-install-$nonce")) -and
        (Test-Path -LiteralPath $tmpDir -PathType Container)) {
        Remove-Item -LiteralPath $tmpDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
