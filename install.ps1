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
        $candidates = @(Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases?per_page=10" -Headers $headers)
    }
    foreach ($r in $candidates) {
        $asset = $r.assets | Where-Object { $_.name -match '^GXWorks2-MCP-Rust-.*-Windows-x64\.zip$' } | Select-Object -First 1
        if ($asset) {
            return [pscustomobject]@{
                Tag  = $r.tag_name
                Name = $asset.name
                Url  = $asset.browser_download_url
                Body = [string]$r.body
            }
        }
    }
    throw '未在 GitHub Releases 中找到 Windows x64 Rust 便携包。'
}

function Merge-JsonMcpConfig([string]$ConfigPath, [string]$ExePath) {
    $dir = Split-Path -Parent $ConfigPath
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    if (Test-Path -LiteralPath $ConfigPath) {
        Copy-Item -LiteralPath $ConfigPath -Destination "$ConfigPath.bak.$(Get-Date -Format 'yyyyMMddHHmmss')" -Force
        $raw = Get-Content -LiteralPath $ConfigPath -Raw -Encoding UTF8
        $obj = if ([string]::IsNullOrWhiteSpace($raw)) { [pscustomobject]@{} } else { $raw | ConvertFrom-Json }
    } else {
        $obj = [pscustomobject]@{}
    }
    if (-not $obj.PSObject.Properties['mcpServers']) {
        $obj | Add-Member -NotePropertyName 'mcpServers' -NotePropertyValue ([pscustomobject]@{})
    }
    $entry = [pscustomobject]@{
        command = $ExePath.Replace('\', '/')
        args    = @()
        env     = [pscustomobject]@{ GXWORKS2_MCP_TRANSPORT = 'stdio' }
    }
    if ($obj.mcpServers.PSObject.Properties['gxworks2']) {
        $obj.mcpServers.gxworks2 = $entry
    } else {
        $obj.mcpServers | Add-Member -NotePropertyName 'gxworks2' -NotePropertyValue $entry
    }
    [IO.File]::WriteAllText($ConfigPath, ($obj | ConvertTo-Json -Depth 12), [Text.UTF8Encoding]::new($false))
    Write-Host "已写入 MCP 配置：$ConfigPath" -ForegroundColor Green
}

function Merge-CodexToml([string]$ConfigPath, [string]$ExePath) {
    $dir = Split-Path -Parent $ConfigPath
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    $norm = $ExePath.Replace('\', '/')
    $block = @"

[mcp_servers.gxworks2]
command = "$norm"
args = []

[mcp_servers.gxworks2.env]
GXWORKS2_MCP_TRANSPORT = "stdio"
"@
    if (Test-Path -LiteralPath $ConfigPath) {
        $raw = Get-Content -LiteralPath $ConfigPath -Raw -Encoding UTF8
        if ($raw -match '\[mcp_servers\.gxworks2\]') {
            Write-Host "检测到 $ConfigPath 已包含 [mcp_servers.gxworks2]，跳过覆写；请核对路径为：$norm" -ForegroundColor Yellow
            return
        }
        Copy-Item -LiteralPath $ConfigPath -Destination "$ConfigPath.bak.$(Get-Date -Format 'yyyyMMddHHmmss')" -Force
        [IO.File]::WriteAllText($ConfigPath, ($raw.TrimEnd() + "`r`n" + $block.TrimStart()), [Text.UTF8Encoding]::new($false))
    } else {
        [IO.File]::WriteAllText($ConfigPath, $block.TrimStart(), [Text.UTF8Encoding]::new($false))
    }
    Write-Host "已写入 Codex 配置：$ConfigPath" -ForegroundColor Green
}

Write-Host '正在查询 GX Works2 MCP 最新 Windows x64 便携包...' -ForegroundColor Cyan
$asset = Get-ReleaseAsset
Write-Host "准备下载：$($asset.Tag) / $($asset.Name)"

$tmpDir = Join-Path ([IO.Path]::GetTempPath()) ('gxworks2-mcp-install-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $tmpDir | Out-Null
try {
    $zipPath = Join-Path $tmpDir $asset.Name
    Invoke-WebRequest -Uri $asset.Url -OutFile $zipPath -UseBasicParsing

    # 若 Release 说明中包含该文件的 64 位 SHA-256，则进行完整性核验
    $actualHash = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($asset.Body -match '(?<hash>[0-9a-fA-F]{64})') {
        $matchesAll = [regex]::Matches($asset.Body, '[0-9a-fA-F]{64}') | ForEach-Object { $_.Value.ToLowerInvariant() }
        if ($matchesAll -and -not ($matchesAll -contains $actualHash)) {
            throw "SHA-256 核验未匹配 Release 说明中的摘要（实际：$actualHash），已中止安装。"
        }
        Write-Host "SHA-256 核验通过：$actualHash" -ForegroundColor Green
    }

    $stageDir = Join-Path $tmpDir 'extract'
    Expand-Archive -LiteralPath $zipPath -DestinationPath $stageDir -Force
    foreach ($exe in @('gxworks2-mcp.exe', 'gxworks2-native-bridge.exe', 'gxworks2-simulator-worker.exe', 'gxworks2-diagnose.exe')) {
        if (-not (Test-Path -LiteralPath (Join-Path $stageDir $exe))) {
            throw "压缩包缺少必要程序：$exe"
        }
    }

    $targetDir = [IO.Path]::GetFullPath($InstallDir)
    New-Item -ItemType Directory -Force -Path $targetDir | Out-Null
    Copy-Item -Path (Join-Path $stageDir '*') -Destination $targetDir -Recurse -Force

    $mainExe = Join-Path $targetDir 'gxworks2-mcp.exe'
    Write-Host "已解压至：$targetDir" -ForegroundColor Green

    if (-not $SkipOfflineCheck) {
        Write-Host '正在执行内置四项样本离线自检...' -ForegroundColor Cyan
        $reportDir = Join-Path $tmpDir 'reports'
        New-Item -ItemType Directory -Force -Path $reportDir | Out-Null
        & $mainExe compat-test --offline --report-dir $reportDir
        if ($LASTEXITCODE -ne 0) {
            throw "离线自检返回退出码 $LASTEXITCODE"
        }
    }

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

    Show-FirstInstallStarPrompt
} finally {
    if (Test-Path -LiteralPath $tmpDir) {
        Remove-Item -LiteralPath $tmpDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
