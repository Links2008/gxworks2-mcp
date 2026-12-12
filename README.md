# GX Works2 MCP

在 Codex 等 MCP 客户端里读取和修改三菱 GXW 工程。Rust Windows 便携版支持梯形图原生编译、已有 SFC 定向修改、Q 系列 ST 读回和 GX Simulator2 验收。

[下载已发布的 Rust 0.1.4 便携包](https://github.com/Links2008/gxworks2-mcp/releases/download/rust-v0.1.4/GXWorks2-MCP-Rust-0.1.4-Windows-x64.zip) · [0.1.4 升级点与 SHA-256](https://github.com/Links2008/gxworks2-mcp/releases/tag/rust-v0.1.4) · [构建当前分支](rust/README.md#从源码测试与打包)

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
3. **验收虚拟 CPU。** 在 GX Works2 打开已编译的测试副本。用 `gx_simulator_session` 的 `start` 启动 GX Simulator2，再用 `set_run_mode` 将虚拟 CPU 切到 `run`。两步均需 `confirm=true`。用 `gx_simulator_verify` 检查虚拟输入和输出。

   ```json
   {"confirm":true,"steps":[
     {"inputs":{"X0":1,"X1":0},"expect":{"M20":0}},
     {"inputs":{"X1":1},"expect":{"M20":1},"hold_ms":200}
   ]}
   ```

`gx_diagnose_output` 可用同一 GXW 和采样值定位条件。对 `X0=1、X1=0、M20=0` 的快照，回执定位到 `OUT M20`，指出 X1 常开触点实际为 0、要求为 1。使用 `gx_handover_export` 输出带 GXW 指纹的交接包，交付前用 `gx_handover_verify` 核对。

## 读回和维护已有程序

### SFC 预览与修改

`gx_sfc_write` 的 `dry_run` 默认开启。用 `spec` 预览新顺控图。维护旧工程时，以 `action_edit` 替换动作回路，或用 `transition_edit` 修改条件与同块内的已有跳转。预览后沿用源哈希、动作或转移编号，提交新路径并设置 `dry_run=false` 和 `confirm=true`。以下是工具实际返回的 Mermaid 示例。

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
| SFC 原生定向另存 | GX Works2 1.620.0.1 的兼容双块 FX3U 工程 |
| 仿真输入 | GX Simulator2 已核验 FX 引擎的虚拟 X，输出、状态位和数值可读回 |
| 既有工程离线读取 | 按实际格式和保护状态报告完整、部分或不可读取 |
| 实体 PLC | 核心档位提供串口枚举和只读探测。MC 写入和远控使用兼容档位的服务端白名单及人工授权 |

## 文档与开发

- [Rust 运行与打包](rust/README.md) · [回归覆盖](rust/tests-coverage.md) · [更新记录](CHANGELOG.md)
- [GXW 格式与测试样本](docs/GXW格式与测试样本.md) · [GX Simulator2](docs/GX_SIMULATOR2.md) · [原生 SFC 验证](docs/原生SFC_1620验证.md)
- [Python 源码版与历史工作流](https://github.com/Links2008/gxworks2-mcp/tree/v0.2.0) · [第三方资料归属](third-party/README.md)

本项目采用 [MIT License](LICENSE)，是独立第三方工具。GX Works2 及厂商组件按各自授权安装。
