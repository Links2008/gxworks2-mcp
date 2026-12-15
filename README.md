# GX Works2 MCP

在 Codex 等 MCP 客户端里读取和修改三菱 GXW 工程。Rust Windows 便携版支持梯形图原生编译、已有 SFC 定向修改、Q 系列 ST 读回和 GX Simulator2 验收。

## 先选版本

**[下载已发布的 beta.2 便携包 · Windows x64](https://github.com/Links2008/gxworks2-mcp/releases/download/rust-v0.2.0-beta.2/GXWorks2-MCP-Rust-0.2.0-beta.2-Windows-x64.zip)** · [beta.2 配套自检包](https://github.com/Links2008/gxworks2-mcp/releases/download/rust-v0.2.0-beta.2/GXWorks2-Compatibility-Test-0.2.0-beta.2-Windows-x64.zip) · [发布说明与 SHA-256](https://github.com/Links2008/gxworks2-mcp/releases/tag/rust-v0.2.0-beta.2) · [稳定版 0.1.4](https://github.com/Links2008/gxworks2-mcp/releases/tag/rust-v0.1.4)

**main 正在开发 beta.3，尚未发布。** 上面的 beta.2 仍使用单独的第 3 版自检包。下面的内置命令适用于[从 main 构建](rust/README.md#从源码测试与打包)的 0.2.0-beta.3-dev。两版的自检凭据分开保存。

## beta.3 开发版如何接入

| 需要做什么 | 使用路径 | 核验方式 |
|---|---|---|
| 离线读取、分析和预览 | 无需启动 GX Works2 | 只处理能识别的 CPU、程序格式和图形。可读不代表可写 |
| 编译与另存 | 已匹配简中组件使用 `direct-dll`。其他合格安装通过本机四项自检后使用 `isolated-editor` | `gx_workspace_status` 中的 `nativeCompile.compileBackend` 显示实际路径 |
| 仿真验证 | 默认 `builtin` 仅限已核验的 1.620 引擎。已安装 32 位 MX Component 可显式设置 `GXWORKS2_SIMULATOR_BACKEND=mx` | 核对注册安装、仿真窗口与开关，再用 `M8000` 读回确认。不会自动切换后端 |
| 暂时不能编译 | `gx_build_ladder` 显式传 `compile_native=false`，另存待转换的 FX3U 单 MAIN 源码副本 | 在目标 GX Works2 中转换、检查和保存。此方式不覆盖任意 SFC 编辑 |

### 在用户电脑上自检

先保存并关闭 GX Works2 与模拟器，在解压目录打开 PowerShell。固定的四个测试样本已经嵌入程序。

```powershell
.\gxworks2-mcp.exe compat-test
```

程序目录只读时可使用 `.\gxworks2-mcp.exe compat-test --report-dir .\reports` 指定可写目录。未指定目录且程序目录不可写时，会尝试当前工作目录。

看到 `summary.editorBackendVerified=true` 后，使用同一个 Windows 用户重启 MCP。只想验证离线解析可加 `--offline`。如有失败，请先检查本地生成的 `GX-compat-*.json`，再使用其中的 `feedbackUrl` 打开预填 Issue。工具不会上传报告或工程。[自检原理、参数与反馈](rust/compat/README.md)

本机实测环境为 **GX Works2 1.620.0.1 简体中文版**。1.615、1.635M、其他界面语言、真实 MX 会话、锁屏及实体 PLC 仍需分别验证。安装版本号本身不能证明兼容。开发版可对部分 FX2N、FX3G 系列指令表尝试只读解码，未开放这些机型的原生写入。

**升级提醒**　alpha.4 和早期本地候选包生成的单 MAIN 工程可能出现 32 位常量截断。即使编译成功，也请在 GX Works2 中与原始 IL 逐项核对。beta.1 修复了常量和扩展 M 触点编码，支持单 MAIN 步进梯形图、并行汇合与设备注释。[查看用法与限制](rust/README.md)

使用隔离编辑器编译时，请在当前 Windows 用户下完成四项自检。用 `gx_workspace_status` 查看实际选择的 `nativeCompile.compileBackend`。运行期间请避免同时修改 GX Works2 全局转换选项。[自检和反馈方法](rust/compat/README.md#从自检到编译)

> **升级提醒**　旧版生成或改接过跳转的 FX SFC 工程，请核对每个跳转指向的实际 S 状态号，尤其是初始步不为 S0 的块。升级后需重新预览，已有工程不会自动修复。

## 接入 Codex

把 ZIP 完整解压到同一目录，将启动路径改为本机位置。

```toml
[mcp_servers.gxworks2]
command = "C:/Apps/GXWorks2-MCP/gxworks2-mcp.exe"
args = []

[mcp_servers.gxworks2.env]
GXWORKS2_MCP_TRANSPORT = "stdio"
# GXWORKS2_INSTALL_ROOT = "C:/PLC/GXWorks2"
```

当前分支的 Rust 服务默认提供 20 个核心工具，以 `.gxw` 路径工作。既有 58 工具工作流可设置 `GXWORKS2_MCP_TOOL_PROFILE = "legacy"`。已发布的 0.1.4 使用原有工具清单。更新路径或档位后，重新连接 MCP。[0.1.4 使用说明](https://github.com/Links2008/gxworks2-mcp/tree/rust-v0.1.4#codex-接入)

## 从预览到仿真验收

以下调用使用当前分支的核心档位。先用 `gx_workspace_status` 核对原生编译和模拟器状态。

1. **预览并生成。** 将下面的回路交给 `gx_build_ladder`。确认逻辑后沿用同一份回路，填写新 `path`，设置 `dry_run=false` 和 `confirm=true`。原生编译会核对保存和独立重开。

   ```json
   {"cpu":"FX3U","dry_run":true,"rungs":[{"out":"M20","logic":{"and":["X0","X1"]}}]}
   ```

2. **修改已有工程。** 用 `gx_project_read` 核对程序。把原路径交给 `gx_gxw_patch` 获取指令 ID，再提交 `operations` 查看差异。确认后提交原操作、`source_sha256`、`preview_id` 和新 `output_path`，设置 `dry_run=false` 和 `confirm=true`。
3. **验收虚拟 CPU。** 在 GX Works2 打开第 1 步生成的测试工程。若提示工程未设置安全性检查，先核对来源和路径，再决定是否打开。向 `gx_simulator_session` 依次提交 `{"action":"start","confirm":true}` 和 `{"action":"set_run_mode","mode":"run","confirm":true}`，然后用 `gx_simulator_verify` 检查虚拟输入和输出。

   ```json
   {"confirm":true,"steps":[
     {"inputs":{"X0":1,"X1":0},"expect":{"M20":0}},
     {"inputs":{"X1":1},"expect":{"M20":1},"hold_ms":200}
   ]}
   ```

   在 GX Works2 1.620.0.1 的 FX 虚拟 CPU 上实测，第一步读到 `M20=0`，第二步读到 `M20=1` 并通过 200 ms 保持检查。验收完毕后，向 `gx_simulator_session` 提交 `{"action":"set_run_mode","mode":"stop","confirm":true}`，再用 `{"action":"close","confirm":true}` 关闭本次仿真。

`gx_diagnose_output` 可用同一 GXW 和采样值定位条件。对 `X0=1、X1=0、M20=0` 的快照，回执定位到 `OUT M20`，指出 X1 常开触点实际为 0、要求为 1。

在同一 MCP 会话中，用 `gx_handover_export` 把匹配当前工程路径、文件指纹和程序块的近期诊断及影响分析记录打包。通过 `evidenceCount` 查看收录条数，`excludedVersionRecords` 显示因版本变化排除的记录数。交付前用 `gx_handover_verify` 传入 ZIP 的 `path` 和 GXW 的 `source_path` 核对。

## 读回和维护已有程序

### SFC 预览与修改

`gx_sfc_write` 的 `dry_run` 默认开启。用 `spec` 预览新顺控图。维护旧工程时，以 `action_edit` 替换动作回路，或用 `transition_edit` 修改条件与同块内的已有跳转。定向另存时保留完整的原操作，把回执中的 `sourceSha256` 和 `previewId` 分别填入 `source_sha256` 和 `preview_id`，提交新 `path` 并设置 `dry_run=false` 和 `confirm=true`。源工程或操作发生变化后，请重新预览。以下是工具实际返回的 Mermaid 示例。

```mermaid
flowchart TD
  S0["S0 · 初始"]
  S20["S20"]
  S0 -->|"1 · LD X0"| S20
  S20 -->|"1 · LD X2"| S0
```

### Q 系列 ST

用 `gx_project_read` 在 Q03UDV 或 Q06UDV 的 GXW 中读取 ST。设置 `mode="identifier"` 和 `query` 可定位变量，续页传回 `nextCursor`。两个工程的行级差异使用 `gx_gxw_st_compare`。

## 支持范围

| 能力 | 已验收范围 |
|---|---|
| 梯形图原生编译 | GX Works2 1.620.0.1 的 FX3U/FX3UC 单 MAIN |
| SFC 原生定向另存 | GX Works2 1.620.0.1 的兼容 FX3U 工程，2–6 块可定向修改动作或条件。跳转改接和模板生成限双块 |
| 仿真输入 | GX Simulator2 已核验 FX 引擎的虚拟 X，输出、状态位和数值可读回 |
| 既有工程离线读取 | 按实际格式和保护状态报告完整、部分或不可读取 |
| 实体 PLC | 核心档位提供串口枚举和只读探测。MC 写入和远控使用兼容档位的服务端白名单及人工授权 |

## 文档与开发

- [Rust 运行与打包](rust/README.md) · [回归覆盖](rust/tests-coverage.md) · [更新记录](CHANGELOG.md)
- [GXW 格式与测试样本](docs/GXW格式与测试样本.md) · [GX Simulator2](docs/GX_SIMULATOR2.md) · [原生 SFC 验证](docs/原生SFC_1620验证.md)
- [Python 源码版与历史工作流](https://github.com/Links2008/gxworks2-mcp/tree/v0.2.0) · [第三方资料归属](third-party/README.md)

本项目采用 [MIT License](LICENSE)，是独立第三方工具。GX Works2 及厂商组件按各自授权安装。
