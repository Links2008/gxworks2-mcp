param([Parameter(Mandatory=$true)][string]$Archive,[Parameter(Mandatory=$true)][string]$TestRoot)
$ErrorActionPreference="Stop"
$Archive=(Resolve-Path -LiteralPath $Archive).Path
$installer=Join-Path (Split-Path $PSScriptRoot -Parent) 'install.ps1'
$prevProfile=$env:USERPROFILE
$prevLocal=$env:LOCALAPPDATA
$prevApp=$env:APPDATA
$folder=Join-Path ([IO.Path]::GetFullPath($TestRoot)) ("install-check-"+[Guid]::NewGuid().ToString('N'))
try {
    $env:USERPROFILE=$folder
    $env:LOCALAPPDATA=Join-Path $folder 'Local'
    $env:APPDATA=Join-Path $folder 'Roaming'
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
    Write-Host "PASS checksum, incomplete bundle, 4 offline samples, old version, config backup, TOML and JSON merge"
} finally {
    $env:USERPROFILE=$prevProfile
    $env:LOCALAPPDATA=$prevLocal
    $env:APPDATA=$prevApp
}
