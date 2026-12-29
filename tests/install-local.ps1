param([Parameter(Mandatory=$true)][string]$Archive,[Parameter(Mandatory=$true)][string]$TestRoot)
$ErrorActionPreference="Stop"
$Archive=(Resolve-Path -LiteralPath $Archive).Path
$installer=Join-Path (Split-Path $PSScriptRoot -Parent) 'install.ps1'
$prevProfile=$env:USERPROFILE
$prevLocal=$env:LOCALAPPDATA
$prevApp=$env:APPDATA
$prevHome=$env:GXWORKS2_MCP_HOME
$prevNotice=$env:GXWORKS2_DISABLE_STAR_PROMPT
$prevLang=$env:GXWORKS2_MCP_LANG
$folder=Join-Path ([IO.Path]::GetFullPath($TestRoot)) ("install-check-"+[Guid]::NewGuid().ToString('N'))
try {
    $env:USERPROFILE=$folder
    $env:LOCALAPPDATA=Join-Path $folder 'Local'
    $env:APPDATA=Join-Path $folder 'Roaming'
    $env:GXWORKS2_MCP_HOME=Join-Path $folder 'workspace'
    $env:GXWORKS2_DISABLE_STAR_PROMPT='0'
    $env:GXWORKS2_MCP_LANG='zh-CN'
    $marker=Join-Path $env:GXWORKS2_MCP_HOME '.star-prompted'
    # A web response decoded as UTF-8 can keep a BOM that ParseFile strips.
    # Exercise that exact text as well as the disk path on both PowerShell hosts.
    $wire=[Text.Encoding]::UTF8.GetString([IO.File]::ReadAllBytes($installer))
    if($wire[0] -eq [char]0xFEFF){throw 'install.ps1 must be UTF-8 without BOM'}
    $inline=[scriptblock]::Create($wire)
    foreach($entry in @($inline,$installer)) {
        $blocked=$false
        try { & $entry -SkipOfflineCheck -NoStarPrompt }
        catch {
            if($_.Exception.Message -cne '升级必须先通过离线自检，不能跳过。'){throw}
            $blocked=$true
        }
        if(!$blocked){throw 'installer must reject skipping offline checks'}
    }
    $dir=Join-Path $folder '安装 test'
    $config=Join-Path $folder '.codex\config.toml'
    [IO.Directory]::CreateDirectory((Split-Path $config -Parent))|Out-Null
    [IO.Directory]::CreateDirectory($dir)|Out-Null
    $old=Join-Path $dir 'gxworks2-mcp.exe'
    [IO.File]::WriteAllText($old,"old")
    $start=@"
[other]
name = "keep"
[mcp_servers.gxworks2]
command = "C:/old/gxworks2-mcp.exe" # preserve
[mcp_servers.gxworks2.env]
GXWORKS2_INSTALL_ROOT = "D:/保持原值"
GXWORKS2_MCP_TOOL_PROFILE = "legacy"
[next]
name = "persist"
"@
    [IO.File]::WriteAllText($config,$start)
    $hash=(Get-FileHash -LiteralPath $Archive).Hash
    $refused=$false
    try { & $installer -Archive $Archive -Sha256 ('0'*64) -InstallDir $dir -Client codex -NoStarPrompt }
    catch { if ($_.Exception.Message -notmatch 'SHA-256') { throw }; $refused=$true }
    if (!$refused -or [IO.File]::ReadAllText($config) -cne $start) { throw "bad checksum accepted" }
    $bad=Join-Path $folder 'broken.zip'
    Compress-Archive -LiteralPath $old -DestinationPath $bad
    $refused=$false
    try { & $installer -Archive $bad -Sha256 (Get-FileHash -LiteralPath $bad).Hash -InstallDir $dir -Client codex -NoStarPrompt }
    catch { if ($_.Exception.Message -notmatch '缺少程序') { throw }; $refused=$true }
    if (!$refused -or [IO.File]::ReadAllText($config) -cne $start) { throw "incomplete bundle accepted" }
    & $installer -Archive $Archive -Sha256 $hash -InstallDir $dir -Client codex -NoStarPrompt
    $installed=@(Get-ChildItem -LiteralPath $dir -Directory)
    if($installed.Count -ne 1){throw 'unexpected directory count'}
    $exe=Join-Path $installed[0].FullName 'gxworks2-mcp.exe'
    $wanted=$start.Replace('C:/old/gxworks2-mcp.exe',$exe.Replace('\','/'))
    if ([IO.File]::ReadAllText($config) -cne $wanted -or [IO.File]::ReadAllText($old) -cne 'old') {throw 'update changed unrelated settings or old files'}
    $backup=@(Get-ChildItem -LiteralPath (Split-Path $config -Parent) -Filter '*.bak.*')
    if($backup.Count -ne 1 -or [IO.File]::ReadAllText($backup[0].FullName) -cne $start){throw 'backup mismatch'}
    $json=Join-Path $folder '.claude.json'
    [IO.File]::WriteAllText($json,'{"mcpServers":{"gxworks2":{"command":"C:/old/gxworks2-mcp.exe","env":{"KEEP":"yes"}},"other":{"command":"keep"}}}')
    & $installer -Archive $Archive -Sha256 $hash -InstallDir $dir -Client claude-code -NoStarPrompt
    $result=[IO.File]::ReadAllText($json) | ConvertFrom-Json
    if ($result.mcpServers.gxworks2.env.KEEP -cne "yes" -or $result.mcpServers.other.command -cne "keep" -or !(Test-Path -LiteralPath $result.mcpServers.gxworks2.command)) {throw 'JSON merge failed'}
    if (Test-Path -LiteralPath $marker) {throw 'disabled prompt consumed the first-run marker'}
    $custom="[mcp_servers.gxworks2]`ncommand = 'C:/tools/team-gxworks2-mcp.exe'`nargs = ['--keep']"
    [IO.File]::WriteAllText($config,$custom)
    $refused=$false
    try { & $installer -Archive $Archive -Sha256 $hash -InstallDir $dir -Client codex }
    catch { if ($_.Exception.Message -notmatch '自定义启动器') { throw }; $refused=$true }
    if (!$refused -or [IO.File]::ReadAllText($config) -cne $custom -or (Test-Path -LiteralPath $marker)) {
        throw 'custom launcher overwritten or prompted after failure'
    }
    $inlineEntry=@'
# 非 ASCII 🚀
[mcp_servers]
gxworks2 = { command = "C:/old/gxworks2-mcp.exe", args = ["keep"], env = { KEEP = "yes" } } # keep
other = { command = "keep" }
'@
    [IO.File]::WriteAllText($config,$inlineEntry)
    $receipt = & $inline -Archive $Archive -Sha256 $hash -InstallDir $dir -Client codex 6>&1 | Out-String
    $updated=[IO.File]::ReadAllText($config)
    $entry=[regex]::Match($updated,'gxworks2 = \{ command = "([^"]+)"')
    if (!$entry.Success -or ![IO.File]::Exists($entry.Groups[1].Value) -or
        $updated -cne $inlineEntry.Replace('C:/old/gxworks2-mcp.exe',$entry.Groups[1].Value)) {
        throw 'inline entry not updated in place'
    }
    if (!(Test-Path -LiteralPath $marker) -or $receipt -notmatch '⭐ Star' -or
        $receipt -notmatch 'https://github.com/Links2008/gxworks2-mcp' -or $receipt -notmatch '右上角') {
        throw 'first successful install must include the optional Star invitation and URL'
    }
    $again = & $installer -Archive $Archive -Sha256 $hash -InstallDir $dir 6>&1 | Out-String
    if ($again -match '⭐ Star' -or [IO.File]::ReadAllText($config) -cne $updated) {
        throw 'repeat install prompted again or changed an unselected client'
    }
    # Use an isolated scope for the two GitHub stubs. No network in CI.
    & {
        $versionText = [string](& $exe --version)
        if ($versionText -notmatch '^gxworks2-mcp ([0-9]+\.[0-9]+\.[0-9]+)$') {throw 'expected stable build'}
        $testVersion = $Matches[1]
        $testName = "GXWorks2-MCP-Rust-$testVersion-Windows-x64.zip"
        $testArchive = $Archive
        $testRelease = "https://github.com/Links2008/gxworks2-mcp/releases"
        $testLine = "$hash  $testName"
        $testDir = Join-Path $folder 'fallback'
        $requests = [Collections.Generic.List[string]]::new()
        function Invoke-RestMethod { throw 'GitHub API unavailable' }
        function Invoke-WebRequest {
            param([string]$Uri,[string]$OutFile,[switch]$UseBasicParsing)
            $requests.Add($Uri)
            if (!$OutFile) {return [pscustomobject]@{Content=$testContent}}
            if ($Uri -cne "$testRelease/download/v$testVersion/$testName") {throw 'unexpected ZIP URL'}
            [IO.File]::Copy($testArchive,$OutFile)
        }
        foreach ($case in @(
            @{content=($testLine+[char]10+$testLine); tag=''; reason='唯一匹配'; count=1}
            @{content="$hash  unexpected.zip"; tag=''; reason='唯一匹配'; count=1}
            @{content=$testLine; tag='v0.0.0'; reason='版本不一致'; count=1}
            @{content=('0'*64+"  $testName"); tag=''; reason='SHA-256 校验失败'; count=2}
        )) {
            $requests.Clear()
            $testContent = $case.content
            $refused = $false
            try { & $inline -Tag $case.tag -InstallDir $testDir -Client codex }
            catch { if ($_.Exception.Message -notmatch $case.reason) { throw }; $refused=$true }
            if (!$refused -or $requests.Count -ne $case.count -or (Test-Path -LiteralPath $testDir) -or
                [IO.File]::ReadAllText($config) -cne $updated) {throw 'unsafe checksum fallback'}
        }
        $requests.Clear()
        $testContent = [Text.Encoding]::UTF8.GetBytes($testLine)
        & $inline -InstallDir $testDir -NoStarPrompt
        if ($requests.Count -ne 2 -or $requests[0] -cne "$testRelease/latest/download/SHA256SUMS.txt" -or
            @(Get-ChildItem -LiteralPath $testDir -Recurse -File -Filter 'gxworks2-mcp.exe').Count -ne 1) {
            throw 'anonymous API fallback failed'
        }
        Write-Host 'PASS release checksum fallback, pinned download, duplicate, filename, version and digest checks'
    }
    Write-Host "PASS checksum, bundle, 4 offline samples, old version, backup, TOML, JSON, launcher preservation, one-time Star invitation"
} finally {
    $env:USERPROFILE=$prevProfile
    $env:LOCALAPPDATA=$prevLocal
    $env:APPDATA=$prevApp
    $env:GXWORKS2_MCP_HOME=$prevHome
    $env:GXWORKS2_DISABLE_STAR_PROMPT=$prevNotice
    $env:GXWORKS2_MCP_LANG=$prevLang
}
