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

# Keep the file BOM-free: Invoke-RestMethod can preserve U+FEFF before param.
# Windows PowerShell 5.1 opens BOM-free files in the system code page. Keep
# non-ASCII messages in a literal data block and recover only this data as UTF-8.
$gxMessages = @'
InstalledZh=✅ GX Works2 MCP 已成功安装！
StarZh=如果它帮你省下了查梯形图或排故的时间，欢迎到 GitHub 点一下右上角的 ⭐ Star。谢谢你的支持！
LinkZh=项目主页 {0}
InstalledEn=✅ GX Works2 MCP has been installed successfully!
StarEn=If this saved you time reviewing ladder logic or finding a fault, please consider clicking ⭐ Star on GitHub. Thank you!
LinkEn=Project page {0}
NoRelease=未在 GitHub Releases 中找到 Windows x64 Rust 便携包。
Changed=配置已被并发修改，保留原配置。
Backup=原配置备份：{0}
Launcher=现有条目使用自定义启动器，未覆盖。
Readback=配置读回失败
Command=无法确定现有启动命令，未改动配置。
Config=配置结构不明确，未覆盖已有设置。
NoHash=找不到该 ZIP 的 SHA-256，安装已中止。
NoFilename=SHA256SUMS 中没有唯一匹配的文件名。
Required=升级必须先通过离线自检，不能跳过。
NeedHash=本地安装必须指定 -Sha256。
HashMismatch=ZIP SHA-256 校验失败，保留旧版本。
MissingExe=缺少程序 {0}
InvalidVersion=新版无法返回有效版本号。
TagMismatch=发布标签与程序版本不一致。
SelfCheckFailed=新版离线自检失败，保留旧版本。
ReportCount=未返回唯一的四样本报告。
SamplesFailed=自检报告未全部通过。
Exists=候选目录已存在，不覆盖。
CopyFailed=程序副本校验失败。
Verified=已核验 {0}，旧版保留。新路径 {1}
Configure=下一步：将以下路径配置到你的 MCP 客户端（Codex / Claude Code / Cursor / Antigravity）：
RunCheck=若需在其他 GX Works2 版本上启用隔离编辑器编译，请关闭 GX Works2 后运行：
PromptFailed=安装完成，引导提示不可用。
# ASCII guard for DBCS readers that consume the final line break.
'@
if ($PSVersionTable.PSVersion.Major -lt 6 -and
    $MyInvocation.MyCommand -is [System.Management.Automation.ExternalScriptInfo]) {
    $sourceText = [IO.File]::ReadAllText($MyInvocation.MyCommand.Path, [Text.Encoding]::UTF8)
    $messages = [regex]::Match($sourceText, '(?ms)^\$gxMessages = @''\r?\n(.*?)^''@')
    if ($messages.Success) { $gxMessages = $messages.Groups[1].Value }
}
$gxText = ConvertFrom-StringData -StringData $gxMessages

$Repo = 'Links2008/gxworks2-mcp'
$RepoUrl = "https://github.com/$Repo"

function Test-PreferChinese {
    foreach ($k in @('GXWORKS2_MCP_LANG', 'LC_ALL', 'LANG')) {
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
    if ($env:GXWORKS2_MCP_HOME) { $markerDir = $env:GXWORKS2_MCP_HOME }
    [IO.Directory]::CreateDirectory($markerDir) | Out-Null
    $marker = Join-Path $markerDir '.star-prompted'
    try {
        $fs = [IO.File]::Open($marker, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
        $fs.Dispose()
    } catch {
        return
    }
    Write-Host ''
    if (Test-PreferChinese) {
        Write-Host $gxText.InstalledZh -ForegroundColor Green
        Write-Host $gxText.StarZh
        Write-Host ($gxText.LinkZh -f $RepoUrl) -ForegroundColor Cyan
    } else {
        Write-Host $gxText.InstalledEn -ForegroundColor Green
        Write-Host $gxText.StarEn
        Write-Host ($gxText.LinkEn -f $RepoUrl) -ForegroundColor Cyan
    }
}

function Get-GxChecksumRow([string]$Url, [string]$NamePattern) {
    $body = (Invoke-WebRequest -Uri $Url -UseBasicParsing).Content
    if ($body -is [byte[]]) { $body = [Text.Encoding]::UTF8.GetString($body) }
    $pattern = '(?m)^([a-fA-F0-9]{64})[ \t]+\*?(' + $NamePattern + ')[ \t]*\r?$'
    $rows = [regex]::Matches($body, $pattern)
    if ($rows.Count -ne 1) { throw $gxText.NoFilename }
    return $rows[0]
}

function Get-GxReleaseFromChecksums {
    # Public downloads remain available when the anonymous GitHub API is
    # rate-limited. Pin the download to the version in this exact checksum
    # row, even if Latest changes between the two requests.
    $route = if ($Tag) { "download/$Tag" } else { 'latest/download' }
    $sums = "$RepoUrl/releases/$route/SHA256SUMS.txt"
    $row = Get-GxChecksumRow $sums 'GXWorks2-MCP-Rust-([0-9]+\.[0-9]+\.[0-9]+)-Windows-x64\.zip'
    $name = $row.Groups[2].Value
    $pinned = 'v' + $row.Groups[3].Value
    if ($Tag -and $Tag -cne $pinned) { throw $gxText.TagMismatch }
    return [pscustomobject]@{
        Tag = $pinned
        Name = $name
        Url = "$RepoUrl/releases/download/$pinned/$name"
        Digest = 'sha256:' + $row.Groups[1].Value
        Sums = $sums
    }
}

function Get-ReleaseAsset {
    $headers = @{ 'User-Agent' = 'gxworks2-mcp-installer' }
    try {
        if ($Tag) {
            $rel = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/tags/$Tag" -Headers $headers
            $candidates = @($rel)
        } else {
            $candidates = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases?per_page=10" -Headers $headers
        }
    } catch {
        if ($Tag -and $Tag -cnotmatch '\Av[0-9]+\.[0-9]+\.[0-9]+\z') { throw }
        Write-Verbose 'GitHub API unavailable. Checking the official release checksum file.'
        return Get-GxReleaseFromChecksums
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
    throw $gxText.NoRelease
}

function Write-GxConfig([string]$Path, [string]$Text, [string]$Previous) {
    $full = [IO.Path]::GetFullPath($Path)
    $temp = "$full.tmp.$([guid]::NewGuid().ToString('N'))"
    try {
        [IO.File]::WriteAllText($temp, $Text, [Text.UTF8Encoding]::new($false))
        if ([IO.File]::Exists($full)) {
            if (![string]::Equals([IO.File]::ReadAllText($full),$Previous,[StringComparison]::Ordinal)) { throw $gxText.Changed }
            $backup = "$full.bak.$([guid]::NewGuid().ToString('N'))"
            [IO.File]::Replace($temp,$full,$backup)
            Write-Host ($gxText.Backup -f $backup)
        } else {
            if ($Previous.Length) { throw $gxText.Changed }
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
        throw $gxText.Launcher
    }
    $entry.command = $ExePath.Replace('\','/')
    $new = $obj | ConvertTo-Json -Depth 100 -WarningAction Stop
    if (($new | ConvertFrom-Json).mcpServers.gxworks2.command -cne $entry.command) { throw $gxText.Readback }
    Write-GxConfig $ConfigPath $new $raw
}

function Merge-CodexToml([string]$ConfigPath, [string]$ExePath, [string]$Version) {
    [IO.Directory]::CreateDirectory((Split-Path -Parent $ConfigPath)) | Out-Null
    $raw = if ([IO.File]::Exists($ConfigPath)) { [IO.File]::ReadAllText($ConfigPath) } else { '' }
    $norm = $ExePath.Replace('\','/')
    # New releases parse TOML and return only a verified one-token edit.
    # This also handles inline, dotted and quoted keys without reformatting the file.
    if ($Version -match '^([0-9]+\.[0-9]+\.[0-9]+)' -and [version]$Matches[1] -ge [version]'1.8.1') {
        $plan = & $ExePath --codex-config-plan $ConfigPath $norm | ConvertFrom-Json
        if ($LASTEXITCODE -ne 0 -or $plan.ok -ne $true) {
            if ($plan.code -eq 'launcher') { throw $gxText.Launcher }
            if ($plan.code -eq 'command') { throw $gxText.Command }
            throw $gxText.Config
        }
        $new = $raw.Remove([int]$plan.start,[int]$plan.length).Insert([int]$plan.start,$plan.replacement)
        $sha = [Security.Cryptography.SHA256]::Create()
        try { $digest = [BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($new))).Replace('-','') }
        finally { $sha.Dispose() }
        if ($digest -ne $plan.sha256) { throw $gxText.Readback }
        Write-GxConfig $ConfigPath $new $raw
        return
    }
    # Older ZIPs do not have the planner. Refuse alternate TOML shapes.
    if ($raw -match '"""|''''''|(?im)^[ \t]*(?:["'']?mcp_servers["'']?[ \t]*[.=]|["'']?gxworks2["'']?[ \t]*[.=])') {
        throw $gxText.Config
    }
    $sections = [regex]::Matches($raw,'(?ms)^[ \t]*\[mcp_servers\.gxworks2\][ \t]*(?:#[^\n]*)?\r?\n.*?(?=^[ \t]*\[|\z)')
    if ($sections.Count -eq 1) {
        $sec = $sections[0]
        $cmd = [regex]::Matches($sec.Value,'(?m)^[ \t]*command[ \t]*=[ \t]*(?<path>(?<quote>["''])(?<exe>[^"''\r\n]*)\k<quote>)[ \t]*(?:#[^\r\n]*)?\r?$')
        if ($cmd.Count -ne 1) { throw $gxText.Command }
        if ($cmd[0].Groups['exe'].Value -notmatch '(?i)(^|[\\/])gxworks2-mcp(\.exe)?$') { throw $gxText.Launcher }
        $part = $cmd[0].Groups['path']
        $offset = $sec.Index + $part.Index
        $new = $raw.Substring(0,$offset) + '"' + $norm + '"' + $raw.Substring($offset+$part.Length)
    } elseif ($raw -match '(?m)^\s*\[.*mcp_servers.*gxworks2') {
        throw $gxText.Config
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
    if (!$Asset.Sums) { throw $gxText.NoHash }
    $row = Get-GxChecksumRow $Asset.Sums ([regex]::Escape($Asset.Name))
    return $row.Groups[1].Value
}

if ($SkipOfflineCheck) { throw $gxText.Required }
$base = [IO.Path]::GetFullPath($InstallDir)
$nonce = [guid]::NewGuid().ToString('N')
$tmpRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$tmpDir = Join-Path $tmpRoot "gxworks2-mcp-install-$nonce"
[IO.Directory]::CreateDirectory($tmpDir) | Out-Null
try {
    $zipPath = Join-Path $tmpDir 'package.zip'
    if ($Archive) {
        if ($Sha256 -notmatch '^[a-fA-F0-9]{64}$') { throw $gxText.NeedHash }
        $expected = $Sha256
        Copy-Item -LiteralPath $Archive -Destination $zipPath
    } else {
        $asset = Get-ReleaseAsset
        $expected = Get-GxAssetHash $asset
        Invoke-WebRequest -Uri $asset.Url -OutFile $zipPath -UseBasicParsing
    }
    $actual = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash
    if ($expected -ne $actual) { throw $gxText.HashMismatch }
    $stageDir = Join-Path $tmpDir 'extract'
    Expand-Archive -LiteralPath $zipPath -DestinationPath $stageDir
    foreach ($file in @('gxworks2-mcp.exe','gxworks2-native-bridge.exe','gxworks2-simulator-worker.exe','gxworks2-diagnose.exe')) {
        if (![IO.File]::Exists((Join-Path $stageDir $file))) { throw ($gxText.MissingExe -f $file) }
    }
    $staged = Join-Path $stageDir 'gxworks2-mcp.exe'
    $version = [string](& $staged --version)
    if ($LASTEXITCODE -ne 0 -or $version -notmatch '^gxworks2-mcp ([a-zA-Z0-9._+-]+)$') { throw $gxText.InvalidVersion }
    $build = $Matches[1]
    if (!$Archive -and $asset.Tag -match '^v([0-9]+\.[0-9]+(?:\.[0-9]+)?)$') {
        $tagVersion = $Matches[1]
        if ($tagVersion.Split('.').Count -eq 2) { $tagVersion += '.0' }
        if ($build -ne $tagVersion) { throw $gxText.TagMismatch }
    }
    $reportDir = Join-Path $tmpDir 'reports'
    [IO.Directory]::CreateDirectory($reportDir) | Out-Null
    & $staged compat-test --offline --report-dir $reportDir
    if ($LASTEXITCODE -ne 0) { throw $gxText.SelfCheckFailed }
    $reports = @(Get-ChildItem -LiteralPath $reportDir -File -Filter 'GX-compat-*.json')
    if ($reports.Count -ne 1) { throw $gxText.ReportCount }
    $report = [IO.File]::ReadAllText($reports[0].FullName) | ConvertFrom-Json
    if ($report.suite -ne 'gxw2-compat-4' -or $report.finished -ne $true -or $report.cases.Count -ne 4 -or
        @($report.cases | Where-Object { $_.result -ne 'offline_pass' }).Count -ne 0) { throw $gxText.SamplesFailed }
    $targetDir = Join-Path $base "$build-$($actual.Substring(0,12))-$($nonce.Substring(0,8))"
    if (Test-Path -LiteralPath $targetDir) { throw $gxText.Exists }
    [IO.Directory]::CreateDirectory($base) | Out-Null
    Copy-Item -LiteralPath $stageDir -Destination $targetDir -Recurse
    foreach ($file in (Get-ChildItem -LiteralPath $stageDir -File -Filter '*.exe')) {
        $copy = Join-Path $targetDir $file.Name
        if ((Get-FileHash -LiteralPath $copy).Hash -ne (Get-FileHash -LiteralPath $file.FullName).Hash) { throw $gxText.CopyFailed }
    }
    $mainExe = Join-Path $targetDir 'gxworks2-mcp.exe'
    Write-Host ($gxText.Verified -f $build, $mainExe)
    switch ($Client) {
        'codex'          { Merge-CodexToml (Join-Path $env:USERPROFILE '.codex\config.toml') $mainExe $build }
        'claude-code'    { Merge-JsonMcpConfig (Join-Path $env:USERPROFILE '.claude.json') $mainExe }
        'cursor'         { Merge-JsonMcpConfig (Join-Path $env:USERPROFILE '.cursor\mcp.json') $mainExe }
        'claude-desktop' { Merge-JsonMcpConfig (Join-Path $env:APPDATA 'Claude\claude_desktop_config.json') $mainExe }
        'antigravity'    { Merge-JsonMcpConfig (Join-Path $env:USERPROFILE '.gemini\antigravity\mcp_config.json') $mainExe }
        'none' {
            Write-Host ''
            Write-Host $gxText.Configure -ForegroundColor Yellow
            Write-Host "  command = `"$($mainExe.Replace('\', '/'))`""
            Write-Host $gxText.RunCheck
            Write-Host "  `"$mainExe`" compat-test"
        }
    }

    try { Show-FirstInstallStarPrompt } catch { Write-Warning $gxText.PromptFailed }
} finally {
    if (([IO.Path]::GetFullPath($tmpDir) -ceq (Join-Path $tmpRoot "gxworks2-mcp-install-$nonce")) -and
        (Test-Path -LiteralPath $tmpDir -PathType Container)) {
        Remove-Item -LiteralPath $tmpDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
