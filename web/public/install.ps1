# tkanban 一键安装 / 升级（Windows PowerShell 5.1 / PowerShell 7）。用法：
#   & ([scriptblock]::Create((irm <看板地址>/install.ps1))) -Server <看板地址>
# 参数：
#   -Server <URL>    接入这个看板：本机还没有指向它的配置时执行 tkanban add，并询问是否注册到 Claude Code / Codex / Gemini CLI
#   -Name <名称>     tkanban add 用的服务器名称，默认 lan
#   -Version <标签>  安装指定版本（如 v2.3.0），默认取最新发布
#   -Gitea <URL>     发布包所在仓库网页地址，默认 https://github.com/longmon/tkanban（也可用环境变量 TKANBAN_GITEA）
#   -Dir <目录>      安装目录，默认 %LOCALAPPDATA%\Programs\tkanban（自动加进用户 PATH）
#   -Yes             提问一律取默认值；令牌可由环境变量 TKANBAN_TOKEN 提供
param(
  [string]$Server = "",
  [string]$Name = "lan",
  [string]$Version = "",
  [string]$Gitea = "",
  [string]$Dir = "",
  [switch]$Yes
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"  # 5.1 的进度条会让下载慢几十倍

if (-not $Gitea) { $Gitea = if ($env:TKANBAN_GITEA) { $env:TKANBAN_GITEA } else { "https://github.com/longmon/tkanban" } }
if (-not $Dir) { $Dir = Join-Path $env:LOCALAPPDATA "Programs\tkanban" }
$Gitea = $Gitea.TrimEnd("/")
$Server = $Server.TrimEnd("/")
if ($Version -and -not $Version.StartsWith("v")) { $Version = "v$Version" }

$tmp = Join-Path ([IO.Path]::GetTempPath()) ("tkanban-" + [Guid]::NewGuid().ToString("N"))
$oldEnc = [Console]::OutputEncoding
try {
  [Console]::OutputEncoding = [Text.Encoding]::UTF8  # tkanban 输出 UTF-8 中文

  $giteaUri = [Uri]$Gitea
  # 内网 IP 不走系统代理
  $direct = $giteaUri.HostNameType -eq [UriHostNameType]::IPv4
  if ($direct -and $PSVersionTable.PSVersion.Major -lt 6) { [Net.WebRequest]::DefaultWebProxy = New-Object Net.WebProxy }
  function Get-Web([string]$Url, [string]$OutFile) {
    $p = @{ Uri = $Url; UseBasicParsing = $true }
    if ($OutFile) { $p.OutFile = $OutFile }
    if ($direct -and $PSVersionTable.PSVersion.Major -ge 7) { $p.NoProxy = $true }
    Invoke-WebRequest @p
  }
  $hosts = @()
  if ($giteaUri.Host -ne "github.com") { $hosts += $giteaUri.Host }
  if ($Server) { $hosts += ([Uri]$Server).Host }
  if ($env:NO_PROXY) { $hosts += $env:NO_PROXY }
  $env:NO_PROXY = $hosts -join ","

  # ---------- 版本 ----------
  if (-not $Version) {
    $api = if ($giteaUri.Host -eq "github.com") { "https://api.github.com/repos" + $giteaUri.AbsolutePath.TrimEnd("/") }
           else { $giteaUri.GetLeftPart([UriPartial]::Authority) + "/api/v1/repos" + $giteaUri.AbsolutePath.TrimEnd("/") }
    try { $Version = (ConvertFrom-Json (Get-Web "$api/releases/latest").Content).tag_name }
    catch { throw "查询最新版本失败：$api/releases/latest（连不上仓库？可用 -Version 指定版本）" }
    if (-not $Version) { throw "没能从发布信息里读出版本号" }
  }

  # 自托管 Gitea 发布的是 windows-gnu，GitHub 发布的是 windows-msvc
  $target = if ($giteaUri.Host -eq "github.com") { "x86_64-pc-windows-msvc" } else { "x86_64-pc-windows-gnu" }
  $pkg = "tkanban-$Version-$target.zip"
  $base = "$Gitea/releases/download/$Version"

  $cur = Get-Command tkanban -ErrorAction SilentlyContinue
  if ($cur) { Write-Host "本机已装 $(& $cur.Source --version)（$($cur.Source)）" }
  Write-Host "安装 tkanban $Version（$target）到 $Dir"

  # ---------- 下载与校验 ----------
  New-Item -ItemType Directory -Path $tmp | Out-Null
  try { Get-Web "$base/SHA256SUMS.txt" (Join-Path $tmp "SHA256SUMS.txt") | Out-Null }
  catch { throw "下载校验清单失败：$base/SHA256SUMS.txt（版本 $Version 存在吗？）" }
  try { Get-Web "$base/$pkg" (Join-Path $tmp $pkg) | Out-Null }
  catch { throw "下载安装包失败：$base/$pkg" }
  $want = $null
  foreach ($line in Get-Content (Join-Path $tmp "SHA256SUMS.txt")) {
    $f = $line.Trim() -split "\s+"
    if ($f.Count -ge 2 -and $f[1].TrimStart("*") -eq $pkg) { $want = $f[0].ToLower() }
  }
  if (-not $want) { throw "校验清单里没有 $pkg" }
  $got = (Get-FileHash -Algorithm SHA256 (Join-Path $tmp $pkg)).Hash.ToLower()
  if ($want -ne $got) { throw "SHA256 不一致，安装包可能损坏或被篡改（期望 $want，实际 $got）" }
  Write-Host "SHA256 校验通过"

  Expand-Archive -Path (Join-Path $tmp $pkg) -DestinationPath (Join-Path $tmp "x") -Force
  $src = Get-ChildItem -Path (Join-Path $tmp "x") -Recurse -Filter tkanban.exe | Select-Object -First 1
  if (-not $src) { throw "安装包里没有 tkanban.exe" }

  # ---------- 安装：正在运行的 exe 不能删但能改名，先把旧文件改名挪开再放新文件 ----------
  New-Item -ItemType Directory -Path $Dir -Force | Out-Null
  $bin = Join-Path $Dir "tkanban.exe"
  $old = "$bin.old"
  Remove-Item $old -Force -ErrorAction SilentlyContinue
  if (Test-Path $bin) { Move-Item $bin $old -Force }
  try { Copy-Item $src.FullName $bin }
  catch { if (Test-Path $old) { Move-Item $old $bin -Force }; throw "无法写入 $Dir：$($_.Exception.Message)" }
  Remove-Item $old -Force -ErrorAction SilentlyContinue
  Write-Host "已安装：$(& $bin --version)  →  $bin"

  # ---------- PATH（只改用户级） ----------
  $userPath = [Environment]::GetEnvironmentVariable("Path", "User")
  $parts = @(if ($userPath) { $userPath -split ";" | Where-Object { $_ } })
  if ($parts -notcontains $Dir) {
    [Environment]::SetEnvironmentVariable("Path", (($parts + $Dir) -join ";"), "User")
    Write-Host "已把 $Dir 加进用户 PATH（新开的终端生效）"
  }
  if (($env:Path -split ";") -notcontains $Dir) { $env:Path = "$env:Path;$Dir" }

  if (-not $Server) {
    Write-Host "`n完成。接入看板：tkanban add <名称> --url <看板地址> --default"
    return
  }

  # ---------- 接入看板 ----------
  function Ask([string]$Q) {
    if ($Yes) { return $true }
    $a = Read-Host "$Q [Y/n]"
    return -not ($a -match "^[nN]")
  }
  $listed = @(& $bin list 2>$null | ForEach-Object { $_.Trim() -split "\s+" })
  Write-Host ""
  if ($listed -contains $Server -or $listed -contains "$Server/") {
    Write-Host "已配置过 $Server，跳过 tkanban add"
  } elseif (@(& $bin list 2>$null | ForEach-Object { ($_.Trim() -split "\s+" | Where-Object { $_ -ne "*" })[0] }) -contains $Name) {
    Write-Host "名称 $Name 已被别的服务器占用，跳过；换个名称：-Name <名称>"
  } else {
    $token = $env:TKANBAN_TOKEN
    if (-not $token) {
      Write-Host "接入 ${Server}：粘贴在看板「令牌」页（$Server/settings/tokens）创建的令牌（不回显）"
      $sec = Read-Host "令牌" -AsSecureString
      $ptr = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($sec)
      try { $token = [Runtime.InteropServices.Marshal]::PtrToStringBSTR($ptr) }
      finally { [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($ptr) }
    }
    $token | & $bin add $Name --url $Server --default
    $token = $null
    if ($LASTEXITCODE -ne 0) { throw "tkanban add 失败" }
  }

  foreach ($c in @(
      @{ Name = "Claude Code"; Cmd = "claude"; Add = @("mcp", "add", "team-kanban", "-s", "user", "--", $bin, "mcp") },
      @{ Name = "Codex"; Cmd = "codex"; Add = @("mcp", "add", "team-kanban", "--", $bin, "mcp") })) {
    if (-not (Get-Command $c.Cmd -ErrorAction SilentlyContinue)) { continue }
    & $c.Cmd mcp get team-kanban *> $null
    if ($LASTEXITCODE -eq 0) { Write-Host "$($c.Name) 已注册 team-kanban，跳过"; continue }
    if (Ask "注册到 $($c.Name)？") {
      & $c.Cmd @($c.Add)
      if ($LASTEXITCODE -ne 0) { Write-Host "$($c.Name) 注册失败，可稍后手动执行" }
    }
  }

  if (Get-Command gemini -ErrorAction SilentlyContinue) {
    $registered = & {
      $ErrorActionPreference = "Continue"
      gemini mcp list 2>$null |
        Select-String -CaseSensitive -Quiet -Pattern '^\s*([^\p{L}\p{N}\s]+\s+)?team-kanban( \(from [^)]*\))?:'
    }
    if ($registered) {
      Write-Host "Gemini CLI 已注册 team-kanban，跳过"
    } elseif (Ask "注册到 Gemini CLI？") {
      gemini mcp add -s user team-kanban $bin mcp
      if ($LASTEXITCODE -ne 0) { Write-Host "Gemini CLI 注册失败，可稍后手动执行" }
    }
  }

  $jsonBin = ConvertTo-Json -InputObject $bin -Compress
  Write-Host @"

手动配置 MCP 时，将下方对应的 team-kanban 条目合并到现有配置：
Cursor、Windsurf、Antigravity、Claude Desktop、Cline / Roo Code 等（客户端的 MCP 配置）
{
  "mcpServers": {
    "team-kanban": { "command": $jsonBin, "args": ["mcp"] }
  }
}

VS Code / GitHub Copilot（工作区的 .vscode/mcp.json）
{
  "servers": {
    "team-kanban": { "type": "stdio", "command": $jsonBin, "args": ["mcp"] }
  }
}

OpenCode v1（opencode.json）
{
  "mcp": {
    "team-kanban": { "type": "local", "command": [$jsonBin, "mcp"] }
  }
}

OpenCode v2（opencode.json）
{
  "mcp": {
    "servers": {
      "team-kanban": { "type": "local", "command": [$jsonBin, "mcp"] }
    }
  }
}

"@
  & $bin test
  if ($LASTEXITCODE -ne 0) { Write-Host "连通测试没通过：内网地址报 502 / 连不上时，多半是走了代理，在 MCP 配置里加环境变量 NO_PROXY=$(([Uri]$Server).Host)" }
  Write-Host "完成。重启 AI 客户端后新工具生效。"
} catch {
  Write-Host "错误：$($_.Exception.Message)" -ForegroundColor Red
} finally {
  Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
  [Console]::OutputEncoding = $oldEnc
}
