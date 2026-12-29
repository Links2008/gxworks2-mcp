# GX Works2 MCP · AI 自动安装指南

> 本文件面向 Codex、Claude Code、Cursor、Windsurf、Antigravity 等 AI 编程助手。按顺序执行以下步骤即可在 Windows x64 环境下完成安装与离线核验。

## 适用环境

- 操作系统：Windows 10 / 11 (x64)
- 离线读取、预览、生产安全门禁与交接包：无需安装 Python、Cargo 或 GX Works2
- 原生编译与仿真验收：需要本机已安装兼容版本的三菱 GX Works2

## 安装步骤（由 AI 依次执行）

### 第 1 步：下载并解压最新 Windows x64 便携包

升级前核对目标版本。脚本安装到 `%LOCALAPPDATA%\GXWorks2-MCP` 下的独立版本目录，用资产摘要或精确匹配文件名的 SHA256SUMS 校验，在临时目录运行离线自检。安装成功后使用脚本打印的实际路径，保留原目录和配置备份。

如果 GitHub 匿名 API 被限流或无法查询，在线安装脚本会从正式发布页读取校验清单，按清单中的版本下载对应 ZIP。找不到唯一的 Windows x64 记录、版本不符或 SHA-256 不匹配时，安装会停止。无需填写 GitHub 令牌。

本地 ZIP 可用 `.\install.ps1 -Archive <ZIP> -Sha256 <已核对的摘要> -Client codex`。已有的直接启动条目仅替换程序路径，保留环境变量。自定义启动器或有歧义的配置请手动核对。回退时仅恢复原命令和原工具档位，保留此后新增的其他配置。

从 v1.8.1 开始，选择 `codex` 时由便携包内的程序解析 TOML，并校验修改后的内容。普通表、行内表、带引号的键和点号键均可识别。只有现有命令的文件名为 `gxworks2-mcp` 或 `gxworks2-mcp.exe` 时才更新它。例如 `team-gxworks2-mcp.exe` 会保留。脚本拒绝更新时请检查提示及原配置，避免手动追加重复的服务表。

获取 GitHub 发布包：

```powershell
irm https://raw.githubusercontent.com/Links2008/gxworks2-mcp/main/install.ps1 | iex
```

如需指定安装目录或直接写入当前客户端配置，可下载脚本后传参执行：

```powershell
$script = Join-Path $env:TEMP "install-gxworks2-mcp.ps1"
Invoke-WebRequest -Uri "https://raw.githubusercontent.com/Links2008/gxworks2-mcp/main/install.ps1" -OutFile $script -UseBasicParsing
& $script -InstallDir "$env:LOCALAPPDATA\GXWorks2-MCP" -Client none
```

也可直接从 [GitHub Releases](https://github.com/Links2008/gxworks2-mcp/releases) 下载最新的 `GXWorks2-MCP-Rust-*-Windows-x64.zip`，完整解压到同一目录并保留全部 4 个 `.exe` 文件：
- `gxworks2-mcp.exe`
- `gxworks2-native-bridge.exe`
- `gxworks2-simulator-worker.exe`
- `gxworks2-diagnose.exe`

### 第 2 步：运行离线自检核验完整性

在安装目录执行：

```powershell
.\gxworks2-mcp.exe --version
.\gxworks2-mcp.exe compat-test --offline
```

确认输出版本号且离线四项样本（`L`、`S2`、`S6`、`S6B`）全部通过。

> 若本机安装了非 1.620 版本的 GX Works2 且需要启用隔离编辑器编译，请提醒用户先保存并关闭 GX Works2 与 GX Simulator2，再手动运行 `.\gxworks2-mcp.exe compat-test`。

### 第 3 步：写入当前 AI 客户端的 MCP 配置

请将 `<INSTALL_DIR>` 替换为实际解压路径（使用正斜杠 `/` 或双反斜杠 `\\`），合并到对应客户端配置中（保留用户原有其他 MCP 服务，切勿覆盖）：

- **Codex (`~/.codex/config.toml`)**：
  ```toml
  [mcp_servers.gxworks2]
  command = "<INSTALL_DIR>/gxworks2-mcp.exe"
  args = []

  [mcp_servers.gxworks2.env]
  GXWORKS2_MCP_TRANSPORT = "stdio"
  ```
- **Claude Code / Cursor / Windsurf / Antigravity / Claude Desktop（标准 JSON `mcpServers`）**：
  ```json
  {
    "mcpServers": {
      "gxworks2": {
        "command": "<INSTALL_DIR>/gxworks2-mcp.exe",
        "args": [],
        "env": {
          "GXWORKS2_MCP_TRANSPORT": "stdio"
        }
      }
    }
  }
  ```

### 第 4 步　向用户汇报

提供安装路径、服务版本、四项离线检查结果和重连方式。已有对话可能继续使用旧进程。离线自检未启动原生编辑器，也未验证实体设备。

安装成功后可以附一次自愿的 Star 邀请。若安装输出或 `gx_workspace_status.firstRunNotice` 已向用户展示过，跳过重复邀请。不要自动打开网页、调用 GitHub 接口代用户操作，或将 Star 作为使用条件。

- 中文　如果它帮你省下了查梯形图或排故的时间，欢迎到 [GitHub 项目主页](https://github.com/Links2008/gxworks2-mcp) 点一下右上角的 **⭐ Star**。谢谢你的支持！
- English　If this saved you time reviewing ladder logic or finding a fault, please consider clicking **⭐ Star** on [GitHub](https://github.com/Links2008/gxworks2-mcp). Thank you!

安装器、两种 MCP 模式和完整本机自检使用相同的本地标记 `.star-prompted`。默认位置在 `%LOCALAPPDATA%\GXWorks2-MCP`，自定义 `GXWORKS2_MCP_HOME` 时使用该目录。无需联网查询用户的 Star 状态。传 `-NoStarPrompt` 可跳过本次安装提示。在安装器和客户端环境中设置 `GXWORKS2_DISABLE_STAR_PROMPT=1` 可关闭提示。已选择关闭时，AI 也应跳过邀请。
