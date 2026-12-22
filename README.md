# GX Works2 MCP

[![Rust Offline CI](https://github.com/Links2008/gxworks2-mcp/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Links2008/gxworks2-mcp/actions/workflows/ci.yml)
[![Windows x64](https://img.shields.io/badge/Windows-x64-0078D4)](https://github.com/Links2008/gxworks2-mcp/releases)
[![MIT License](https://img.shields.io/badge/license-MIT-475569)](LICENSE)
[![GitHub Stars](https://img.shields.io/github/stars/Links2008/gxworks2-mcp?style=social)](https://github.com/Links2008/gxworks2-mcp)

在 Codex、Claude Code、Cursor、Windsurf、Antigravity 等 MCP 客户端中直接读取、编写、静态审查和仿真验收三菱 GXW 工程。Windows 零依赖 Rust 便携版，无需安装 Python 或 Cargo，支持梯形图原生编译、已有 SFC 定向修改、Q 系列 ST 读回、生产级静态安全门禁、可打印 HTML 验收报告和 GX Simulator2 虚拟验收。

---

## 30 秒快速安装

### 方式一：让 AI 自动安装（推荐）

复制下面这句话直接发送给你的 AI 编程助手（Codex / Claude Code / Cursor / Windsurf / Antigravity），AI 会自动下载、校验 SHA-256、解压、完成离线自检并配置 MCP：

```text
帮我安装并配置 GX Works2 MCP：https://raw.githubusercontent.com/Links2008/gxworks2-mcp/main/docs/install.md
```

### 方式二：PowerShell 一键安装

在 Windows PowerShell 中直接运行（默认解压到 `%LOCALAPPDATA%\GXWorks2-MCP` 并执行离线自检）：

```powershell
irm https://raw.githubusercontent.com/Links2008/gxworks2-mcp/main/install.ps1 | iex
```

如需一步写入指定客户端配置（支持 `codex` / `claude-code` / `cursor` / `claude-desktop` / `antigravity`）：

```powershell
$s = Join-Path $env:TEMP "install-gxworks2-mcp.ps1"
irm https://raw.githubusercontent.com/Links2008/gxworks2-mcp/main/install.ps1 -OutFile $s
& $s -InstallDir "C:\Apps\GXWorks2-MCP" -Client codex
```

### 方式三：手动下载便携 ZIP / 网页配置生成器

- **[下载 v1.0 便携包 · Windows x64](https://github.com/Links2008/gxworks2-mcp/releases/tag/v1.0)** · [发布说明与历史版本](https://github.com/Links2008/gxworks2-mcp/releases) · [离线安装向导页](docs/site/index.html)
- 将 ZIP 完整解压到新目录并保留全部 4 个 `.exe` 程序，运行 `.\gxworks2-mcp.exe --version` 或 `.\gxworks2-mcp.exe compat-test --offline` 验证。

> 💡 如果这个开源项目对你的工控开发有所帮助，欢迎顺手点击页面右上角给原作者点一颗 ⭐ Star，你的支持是持续迭代与适配更多 GX Works2 版本的动力！

---

## 接入主流 AI 客户端

### Codex (`~/.codex/config.toml`)

```toml
[mcp_servers.gxworks2]
command = "C:/Apps/GXWorks2-MCP/gxworks2-mcp.exe"
args = []

[mcp_servers.gxworks2.env]
GXWORKS2_MCP_TRANSPORT = "stdio"
# GXWORKS2_INSTALL_ROOT = "C:/PLC/GXWorks2"
```

### Claude Code / Cursor / Windsurf / Antigravity / Claude Desktop

```json
{
  "mcpServers": {
    "gxworks2": {
      "command": "C:/Apps/GXWorks2-MCP/gxworks2-mcp.exe",
      "args": [],
      "env": {
        "GXWORKS2_MCP_TRANSPORT": "stdio"
      }
    }
  }
}
```

当前 Rust 服务默认提供 **23 个核心工具**（含新增生产级静态安全门禁 `gx_safety_audit`、电气 I/O 点表核验 `gx_io_table_check` 与防篡改基线比对 `gx_baseline_drift`），以 `.gxw` 路径工作。既有 61 工具工作流可设置 `GXWORKS2_MCP_TOOL_PROFILE = "legacy"`。修改路径或档位后重连 MCP 即可生效。

---

## 工作路径与本机自检

| 需要做什么 | 使用路径 | 核验方式 |
|---|---|---|
| 离线读取、分析、安全门禁与预览 | 无需启动 GX Works2 | 只处理能识别的 CPU、程序格式和图形。可读不代表可写 |
| 编译与另存 | 已匹配简中组件使用 `direct-dll`。其他合格安装通过本机四项自检后使用 `isolated-editor` | `gx_workspace_status` 中的 `nativeCompile.compileBackend` 显示实际路径 |
| 仿真验证 | 默认 `builtin` 仅限已核验的 1.620 引擎。已安装 32 位 MX Component 可显式设置 `GXWORKS2_SIMULATOR_BACKEND=mx` | 核对注册安装、仿真窗口与开关，再用 `M8000` 读回确认。不会自动切换后端 |
| 暂时不能编译 | `gx_build_ladder` 显式传 `compile_native=false`，另存待转换的 FX3U 单 MAIN 源码副本 | 在目标 GX Works2 中转换、检查和保存。此方式不覆盖任意 SFC 编辑 |

### 在用户电脑上自检

先保存并关闭 GX Works2 与模拟器，在解压目录打开 PowerShell（四个测试样本已内置在主程序中）：

```powershell
.\gxworks2-mcp.exe compat-test
```

程序目录只读时可加 `--report-dir .\reports` 指定可写目录；只想验证离线解析可加 `--offline`。看到 `summary.editorBackendVerified=true` 后，使用同一个 Windows 用户重启 MCP。无论通过打卡还是遇到失败，欢迎检查本地脱敏 `GX-compat-*.json` 后通过 [兼容实测反馈模板](https://github.com/Links2008/gxworks2-mcp/issues/new?template=compat-report.yml) 提交。[自检原理、参数与反馈](rust/compat/README.md)

<details>
<summary>历史预览版（alpha.4 / beta.2）升级必读提醒</summary>

- **32 位常量核对**：`alpha.4` 和早期本地候选包生成的单 MAIN 工程可能出现 32 位常量截断。即使编译成功，也请在 GX Works2 中与原始 IL 逐项核对。`beta.1+` 已修复编码并以 `literalWarnings` 拦截旧风险工程。
- **凭据版本变更**：使用隔离编辑器的用户请重新运行 `compat-test` 生成第 4 版自检凭据，`beta.2` 的第 3 版凭据不能直接复用。
- **旧版 SFC 跳转核对**：旧版生成或改接过跳转的 FX SFC 工程，请按工艺核对每个跳转指向的实际 S 状态号（尤其是初始步不为 S0 的块）。

</details>

---

## 从预览、安全门禁到仿真与交付

1. **预览并生成梯形图**：向 `gx_build_ladder` 传入回路或 IL 预览，确认后设 `dry_run=false`、`confirm=true` 并提供新 `path`。
   ```json
   {"cpu":"FX3U","dry_run":true,"rungs":[{"out":"M20","logic":{"and":["X0","X1"]}}]}
   ```
2. **生产级静态安全门禁（`gx_safety_audit`）、电气 I/O 点表核验（`gx_io_table_check`）与防篡改基线比对（`gx_baseline_drift`）**：
   - `gx_safety_audit`：下载前扫描双字/位组隐式写重叠、互斥输出常闭互锁（防并联支路旁路）、急停全路径串联覆盖、孤儿 `SET` 锁存与 STL 死步以及未注释物理 I/O；
   - `gx_io_table_check`：将电气图纸 CSV 点表与 GXW 工程双向核对，一键查出漏登物理 I/O、方向冲突、注释不一致与宽度超限，并生成可直接导入的 `suggestedDeviceComments`；
   - `gx_baseline_drift`：对比受控归档基线与现场回读 GXW，自动揪出新增 `M8000` 旁路、删减常闭互锁、新增物理输出与私改定时/计数器预设值。
   ```json
   {"path":"D:/PLC/line1.gxw","mutex_pairs":[["Y0","Y1"]],"estop_devices":["X7"]}
   ```
3. **修改已有工程**：用 `gx_project_read` 核对程序，再用 `gx_gxw_patch` 或 `gx_sfc_write` 先预览、再带 `source_sha256`、`preview_id` 与新输出路径确认另存。
4. **虚拟 CPU 仿真验收与不动作诊断**：用 `gx_simulator_session` 启动并切到 RUN，用 `gx_simulator_verify` 校验输入输出及保持时长，用 `gx_diagnose_output` 定位未满足条件。
5. **可追溯交付与可打印 HTML 验收报告**：同一会话调用 `gx_handover_export`，自动打包程序、I/O 清单、静态安全门禁、匹配版本的诊断/影响分析证据及独立可打印的 **`验收交付报告.html`**（带 SAT 勾选与签字栏），交付前用 `gx_handover_verify` 核对 ZIP 与源 GXW 指纹。

---

## 读回和维护已有程序

### SFC 预览与修改

`gx_sfc_write` 的 `dry_run` 默认开启。用 `spec` 预览新顺控图，或以 `action_edit` / `transition_edit` 定向维护已有 2–6 块工程。

```mermaid
flowchart TD
  S0["S0 · 初始"]
  S20["S20"]
  S0 -->|"1 · LD X0"| S20
  S20 -->|"1 · LD X2"| S0
```

### Q 系列 ST

用 `gx_project_read` 读取 Q03UDV / Q06UDV 的 ST（支持 `mode="identifier"` 与 `query` 翻页搜索），两个工程行级对比使用 `gx_gxw_st_compare`。

---

## 支持范围

| 能力 | 已验收范围 |
|---|---|
| 梯形图原生编译 | GX Works2 1.620.0.1 简体中文版的 FX3U/FX3UC 单 MAIN（其他版本与语言请运行 `compat-test` 核验） |
| SFC 原生定向另存 | GX Works2 1.620.0.1 兼容 FX3U 工程，2–6 块可定向修改动作或条件；跳转改接与模板生成限双块 |
| 生产静态安全门禁 | 双字/位组写重叠、互斥输出互锁、急停全路径串联、孤儿 SET/STL 死步、未注释 I/O |
| 仿真输入与诊断 | GX Simulator2 已核验 FX 引擎虚拟 X 与输出/D 寄存器读回（支持 D8000–D8511）；MX 路径待真实环境实测 |
| 实体 PLC | 核心档位提供串口枚举与只读 D8001 探测；MC 读写与默认不清除软元件（`ClearMode=0`）的远程控制使用兼容档位白名单及人工授权 |

---

## 文档、开发与姐妹项目

- [AI 自动安装指南](docs/install.md) · [Rust 运行与打包](rust/README.md) · [回归覆盖](rust/tests-coverage.md) · [更新记录](CHANGELOG.md)
- [GXW 格式与测试样本](docs/GXW格式与测试样本.md) · [GX Simulator2](docs/GX_SIMULATOR2.md) · [原生 SFC 验证](docs/原生SFC_1620验证.md)
- [Python 源码版与历史工作流](https://github.com/Links2008/gxworks2-mcp/tree/v0.2.0) · [第三方资料归属](third-party/README.md)
- **姐妹项目（西门子博途）**：如果你也在做西门子 S7-1200/1500 与 WinCC 触摸屏工程，欢迎查看 **[TIA Portal V16 MCP](https://github.com/Links2008/tia-v16-mcp)**。

本项目采用 [MIT License](LICENSE)，是独立第三方工具。GX Works2 及厂商组件按各自授权安装。

---

## Star History

<a href="https://www.star-history.com/#Links2008/gxworks2-mcp&Date">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=Links2008/gxworks2-mcp&type=Date&theme=dark" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=Links2008/gxworks2-mcp&type=Date" />
   <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=Links2008/gxworks2-mcp&type=Date" />
 </picture>
</a>
