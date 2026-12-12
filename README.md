# GX Works2 MCP

为三菱 GX Works2 提供梯形图和 SFC 编写、原生 `.gxw` 读写、模拟器验收和工程交接的 MCP 服务器。

[![MIT License](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Rust 0.1.4](https://img.shields.io/badge/Rust-0.1.4-CE422B?logo=rust)](https://github.com/Links2008/gxworks2-mcp/releases/tag/rust-v0.1.4)
[![Windows native](https://img.shields.io/badge/Native-Windows-0078D4)](#支持范围)
[![MCP stdio](https://img.shields.io/badge/MCP-stdio-7C3AED)](#接入-ai-客户端)
[![GX Works2 verified](https://img.shields.io/badge/GX_Works2-1.620_verified-00875A)](docs/原生SFC_1620验证.md)
[![Multi-Agent](https://img.shields.io/badge/Multi--Agent-Collaboration-0E7490)](#多-agent-协作)

支持通过标准 stdio MCP 接入 Claude Code、Codex、WorkBuddy、DeepSeek Harness 和 Cursor。

核心链路已在 **Windows + GX Works2 1.620 + FX3U/FX3UC** 的限定环境验证。AI 负责理解工艺和编写逻辑，MCP 负责确定性操作、检查与证据留存。第三方独立项目，与三菱电机无隶属关系。

[Rust 0.1.4 下载](#rust-014) · [Codex 接入](#codex-接入) · [实体 PLC 访问](#实体-plc-访问) · [工具导航](#工具导航) · [验证与开发](#验证与开发) · [版本发布页](https://github.com/Links2008/gxworks2-mcp/releases)

## Rust 0.1.4

**[下载 Windows x64 便携包](https://github.com/Links2008/gxworks2-mcp/releases/download/rust-v0.1.4/GXWorks2-MCP-Rust-0.1.4-Windows-x64.zip)** · [发布说明与 SHA-256](https://github.com/Links2008/gxworks2-mcp/releases/tag/rust-v0.1.4)

Rust 便携版解压即可通过 Windows EXE 运行，无需 Python 或 Cargo。原生编译与仿真需要本机兼容的 GX Works2。[Rust 版运行与打包说明](rust/README.md)

### 0.1.4 升级点

- **已有 SFC 可以定向修改。** `gx_sfc_write` 支持替换指定动作的回路、更新转移条件，以及修改已有单目标跳转的目标步。目标和条件可以一起提交。
- **另存结果可独立复核。** 使用 GX Works2 后台原生编译、程序检查和独立重开，核对原工程、未编辑程序块及动作和转移登记。
- **局部解码失败时仍能查看流程。** `gx_sfc_read` 返回可核验的步骤、连接和可读片段，并定位未知记录。补齐已核对的 FX 定位指令和 `DMOV` 操作数读取。
- **写入前可核对模板和安装。** `gx_gxw_capabilities` 的 `native_sfc_preflight` 报告缺块、多余块、扫描块和原生库指纹。定向另存在 GX Works2 1.620.0.1 的 FX3U 双块工程上实测。

[完整更新记录](CHANGELOG.md)

## 能做什么

| 亮点 | 能帮工程人员做什么 |
|---|---|
| **原生工程输出** | 梯形图直接写入新的 `.gxw`；原生 SFC 图形一次完成生成、编译、程序检查、保存和读回，减少界面录入 |
| **真实模拟器验收** | 在 GX Simulator2 中模拟按钮与传感器输入，检查输出、步骤、定时/计数、响应窗口和持续保持 |
| **后台验证流程** | 既有验收入口在独立 Windows 桌面运行 GX，保护前台窗口，不发送全局鼠标键盘操作 |
| **看懂“不动作”** | 按实际程序追踪未满足的常开/常闭、分支、步骤及 16/32 位整数比较条件，列出缺失采样 |
| **看清“改了影响谁”** | 比较前后版本，追踪输出、步骤、定时器、计数器和连续字依赖，给出复测建议 |
| **多 Agent 协作** | 编写、审查和测试可以分工；工程锁、指令 ID 与版本校验为协作提供基础 |
| **多智能体客户端兼容** | 通过标准 stdio MCP 接入 Claude Code、Codex、WorkBuddy、DeepSeek Harness、Cursor 等客户端，复用同一套 PLC 工具 |
| **交付有据可查** | 导出程序、I/O、注释、置复位清单、匹配版本证据和 SHA256；交接前再次核验资料及版本 |
| **按需加载工程技能** | 内置三菱地址规划、模式/报警审查、工艺场景测试三个技能，避免每道题重复整理规则 |

### 快，来自减少重复工作

- 一次提交完整逻辑，保持 MCP 会话；批量准备与批量验收减少逐条调用。
- 原生 SFC 写入自带编译和读回；工程未变且哈希一致时可复用已有原生结果。
- 回归、后台仿真和打包核对已有统一入口，失败会停止并保留阶段诊断。

## 快速开始

### Codex 接入

将上方 ZIP 完整解压到同一目录，例如 `C:/Apps/GXWorks2-MCP`。编辑 Codex 的 `~/.codex/config.toml`，将示例路径换成本机实际路径。

```toml
[mcp_servers.gxworks2]
command = "C:/Apps/GXWorks2-MCP/gxworks2-mcp.exe"
args = []

[mcp_servers.gxworks2.env]
GXWORKS2_MCP_TRANSPORT = "stdio"
GXWORKS2_MCP_HOME = "C:/PLC/mcp-workspace"
# GXWORKS2_INSTALL_ROOT = "C:/PLC/GXWorks2"
```

已有 `gxworks2` 配置时，更新同一配置段的启动路径和参数，沿用原工作区目录。使用自定义 GX Works2 安装位置时，由 `GXWORKS2_INSTALL_ROOT` 指定实际安装根目录。

运行 `codex mcp get gxworks2` 检查启动路径，再在新启动的 Codex 聊天中用 `gx_workspace_status` 核对安装与工作区。[Codex MCP 配置说明](https://developers.openai.com/codex/mcp)

### Python 源码运行

需要 Python 3.10+ 和 MCP Python SDK 1.7.0+。原生工程写入、原生编译和模拟器功能需要 Windows。原生 SFC 编译和仿真需要兼容版本的 GX Works2。

```powershell
git clone https://github.com/Links2008/gxworks2-mcp.git
cd gxworks2-mcp
py -m venv .venv
./.venv/Scripts/python.exe -m pip install -e ".[native,ui]"
```

仅使用离线编写、分析和 CSV 导出时，安装 `pip install -e .` 即可。配置客户端时使用该虚拟环境的 Python，并以 `-X utf8 -m gxworks2_mcp` 启动 stdio 服务。

### 接入 AI 客户端

支持标准 **stdio MCP** 接入。Rust 便携版启动 `gxworks2-mcp.exe`，Python 源码版启动相应模块。各客户端按自身格式配置启动命令和环境变量。

| 智能体 / 客户端 | 接入方式 | 官方说明 |
|---|---|---|
| **Claude Code** | `claude mcp add --transport stdio`，或项目 `.mcp.json` | [Claude Code MCP](https://code.claude.com/docs/en/mcp) |
| **Codex** | `codex mcp add`，或 `~/.codex/config.toml` 中的 `[mcp_servers.gxworks2]` | [Codex MCP](https://developers.openai.com/codex/mcp) |
| **WorkBuddy** | MCP 配置入口；用户级 `~/.workbuddy/mcp.json` 或项目级 `.workbuddy/mcp.json` | [WorkBuddy MCP](https://www.workbuddy.ai/docs/zh/workbuddy/From-Beginner-to-Expert-Guide/Function-Description/MCP-Guide) |
| **DeepSeek Harness（DSH）** | `@deepseek-ai/dsh-mcp-client` 插件，设置 `transport: stdio` 及服务启动命令 | [DSH MCP Client](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/mcp/mcp-client/README.md) |
| **Cursor** | 项目级 `.cursor/mcp.json` 或用户级 `~/.cursor/mcp.json` | [Cursor MCP](https://cursor.com/docs/mcp) |
| **其他支持 stdio MCP 的智能体** | 配置启动命令、参数与环境变量 | 以客户端自身的 MCP 文档为准 |

以上为基于官方 MCP 能力的接入支持，核对日期为 **2026-10-23**。本项目已验证标准 stdio 握手、工具发现/调用及 DSH 同方式启动；尚未逐一完成所有客户端的完整工艺验收。原生写入、编译与模拟器功能仍要求服务运行在符合[支持范围](#支持范围)的 Windows 环境。

下面是 `mcpServers` 结构客户端的 Python 示例。使用 Rust 便携包时，`command` 指向实际 EXE，`args` 设为 `[]`。Codex 的 TOML 见上方步骤，DSH 按插件格式配置。

```json
{
  "mcpServers": {
    "gxworks2": {
      "command": "C:/tools/gxworks2-mcp/.venv/Scripts/python.exe",
      "args": ["-X", "utf8", "-m", "gxworks2_mcp"],
      "env": {
        "GXWORKS2_MCP_HOME": "C:/plc/mcp-workspace",
        "PYTHONIOENCODING": "utf-8"
      }
    }
  }
}
```

安装采用 editable 模式，升级代码后重新连接 MCP 服务以加载新工具。原生 SFC 可通过 `GXWORKS2_INSTALL_ROOT` 或工具参数指定 GX Works2 安装根目录。

## 从编写到验收

以下是 **MCP 工具调用示意**，由客户端发送，不是可以直接独立运行的 Python 脚本。

### 1. 批量准备梯形图

```python
gx_program_prepare(
    name="motor", cpu="FX3U",
    rungs=[{"out": "Y0", "logic": {"and": ["X0", {"not": "X1"}]}}]
)
gx_program_read(name="motor")
gx_write_project(name="motor", path="C:/plc/motor.gxw", confirm=True)
```

输出目录须存在，输出文件须为新文件。普通梯形图源码写入返回 `requiresCompile=true` 时，仍须在 GX Works2 编译。助记符 IL 是本工具的中间表示，不宣称为 GX Works2 独立支持的源语言。

### 2. 原生 SFC 图形与编译

`gx_sfc_write(spec, path, template_path, installation_root, confirm=True)` 接受 `initial / preamble / steps` 结构；步骤包含 `state / actions / transitions`。

- 一次执行图形创建、动作与条件注册、整工程转换、程序检查、保存和磁盘读回。
- 输出新的 `.gxw`，拒绝覆盖模板；未知库版本、编译错误或读回差异会阻止发布。
- 目前要求兼容的双块 FX3U/FX3UC SFC 模板；支持顺序、双路选择和显式跳转。
- 参考 [顺启逆停](examples/fx3u_sequence.py)、[机械手 SFC](examples/fx3u_handling_sfc.py) 和 [钻孔工位](examples/fx3u_drilling.py)。[原生 SFC 说明](docs/原生SFC_1620验证.md)

### 3. GX Simulator2 批量验收

先在 GX Works2 加载已编译的测试工程，再通过模拟器工具启动、读写虚拟输入和验证动作。下面的期望仅适用于上面的 `motor` 逻辑，不能直接套用到其他工艺。

```python
gx_simulator_start(confirm=True)
gx_simulator_control(action="run", confirm=True)
gx_simulator_verify(steps=[
    {"inputs": {"X0": 0, "X1": 0}, "expect": {"Y0": 0}},
    {"inputs": {"X0": 1}, "expect": {"Y0": 1}, "hold_ms": 200},
    {"inputs": {"X1": 1}, "expect": {"Y0": 0}}
], confirm=True, project_name="motor")
gx_simulator_control(action="stop", confirm=True)
gx_simulator_stop(confirm=True)
```

支持批量输入、响应时间、持续保持和采样禁止组合。只写虚拟 X 输入，读取 X/Y/M/S/T/TN/D/C/CN；未知引擎哈希、多实例或读回失败会拒绝操作。`project_name` 绑定工作区版本，不自动认证模拟器实际装载代码。[模拟器说明](docs/GX_SIMULATOR2.md)

需要不打扰前台时，使用 [统一后台验收入口](docs/通用编写与验收.md#一次调用的完整验收)。普通桌面工具仍可能作用于当前 GX 工程，不应让多个 Agent 同时操作 GUI。

### 4. 诊断、改动评估与交接

```python
gx_diagnose_output(name="motor", device="Y0",
                  snapshot={"X0": 1, "X1": 1, "Y0": 0, "M8000": 1})
gx_change_impact(before_name="motor_before", after_name="motor_after")
gx_handover_export(name="motor")
gx_handover_verify(path="C:/plc/资料包.zip", name="motor")
```

前后版本与 ZIP 路径须替换为真实已保存对象。诊断可使用提供的快照完全离线运行；省略快照时只读现有模拟器。复杂控制流、缺失数据与锁存历史会保留未知，不把猜测当成故障结论。

## 多 Agent 协作

项目提供 **多 Agent 可共用的工程工具与并发保护**，Agent 的创建、消息和任务调度由宿主客户端负责。

| 分工 | 推荐职责 |
|---|---|
| 编写 Agent | 在独立命名的工程中生成梯形图/SFC，提交完整逻辑与工艺假设 |
| 审查 Agent | 读取程序，检查地址、模式切换、置复位和改动影响 |
| 验收 Agent | 按工艺设计正常、异常和恢复场景，集中执行编译与仿真 |
| 交付 Agent | 归档同版本证据、导出资料并核对最终代码版本 |

**协作保护已落到代码和测试：**

- 同工程合作写入使用可重入线程锁与操作系统文件锁，覆盖遵守该锁的多个 MCP 进程。
- `gx_program_slice` 返回指令 ID 和版本；`gx_program_patch` 要求 `expected_version`，旧版本补丁会被拒绝。
- 原生 SFC 在同一工作区内串行使用编译辅助进程；模拟器应交给单一调度者，跨服务进程不提供全局仿真事务。
- 证据缓存属于各自 MCP 进程。需要统一交付时，让诊断、具名验收和导出在同一持久服务会话执行。

推荐 **独立工程并行编写与审查 → 选定版本 → 串行编译与仿真 → 同会话归档**。外部编辑器绕过锁、进程中断时的多文件崩溃原子性不在锁保证范围内。[锁与补丁测试](tests/test_patching.py)

## 工具导航

| 场景 | 主要工具 |
|---|---|
| 接入与配置检查 | `gx_workspace_status` |
| 编写与增量修改 | `gx_program_prepare`、`gx_program_create`、`gx_program_read`、`gx_program_slice`、`gx_program_patch` |
| 原生工程 | `gx_write_project`、`gx_sfc_write`、`gx_sfc_read`、`gx_gxw_inventory`、`gx_gxw_open`、`gx_gxw_comments` |
| 逻辑检查 | `gx_program_validate`、`gx_where_used`、`gx_trace_device`、`gx_lint_program` |
| 调试与改动评估 | `gx_diagnose_output`、`gx_change_impact` |
| 虚拟 CPU | `gx_simulator_start`、`gx_simulator_status`、`gx_simulator_control`、`gx_simulator_read`、`gx_simulator_inputs`、`gx_simulator_press`、`gx_simulator_verify`、`gx_simulator_stop` |
| 交付资料 | `gx_handover_export`、`gx_handover_verify` |
| 工程技能 | `gx_skill_list`、`gx_skill_read` |
| CSV 与可选 UI 通路 | `gx_program_export_csv`、`gx_program_import_csv`、`gx_import_csv`、`gx_compile_csv`、`gx_verify_import` |
| 独立 MC 协议通路 | `plc_probe`、`plc_read`、`plc_write`、`plc_remote_control` |

### 实体 PLC 访问

实体 PLC 使用独立的 MC 协议通路。管理员在服务启动环境中配置以下变量。

| 变量 | 用途 |
|---|---|
| `GXWORKS2_PLC_ALLOWLIST` | 允许连接的 IPv4、端口及协议，条目以逗号分隔，例如 `tcp://192.0.2.10:5000` 或 `udp://192.0.2.10:5001`。缺失或格式错误时拒绝连接。 |
| `GXWORKS2_PLC_APPROVAL_FILE` | 操作者管理的一次性授权 JSON 的绝对路径。目录由操作者控制，MCP 服务需要读取和删除该文件的权限。 |
| `GXWORKS2_PLC_REMOTE_CONTROL` | 设置为 `1` 才启用实体 PLC 的 RUN、STOP、PAUSE 和 LATCH_CLEAR。 |

调用 `gx_workspace_status` 可以查看 `plcAccess`。`allowlistStatus` 和 `approvalPathStatus` 会返回 `configured`、`not_configured` 或 `invalid`。`allowedEndpointCount` 统计不同的地址、端口和协议组合，`remoteControlEnabled` 显示远控开关。`approvalPathStatus=configured` 表示已配置绝对路径，服务端在写入或远控请求到达时核对实际授权文件。

`plc_find_ports` 仅探测已列入白名单的候选 TCP 端口，`plc_list_ports` 可枚举本机 COM 口。`plc_write` 和 `plc_remote_control` 都要求 `confirm=true`、`allow_write=true` 以及操作者独立提供的一次性授权文件。操作者核对目标和操作内容后，手动放入与请求匹配的 JSON。

```json
{"tool":"plc_write","host":"192.0.2.10","port":5000,"transport":"tcp","device":"D10","values":[3,4]}
```

```json
{"tool":"plc_remote_control","host":"192.0.2.10","port":5000,"transport":"tcp","action":"stop"}
```

服务端在联网前消耗匹配的授权文件。每份授权对应一次调用尝试，连接异常后重试也需要新授权。工作区工程和 GX Simulator2 继续使用各自工具。

## 验证与开发

Rust 0.1.4 通过 **97 项源码回归和 11 项解压包复测**，6 项用例按环境条件跳过。实体 PLC 的 MC 接口验证使用本机回环，实体串口仍待接线验收。[Rust 测试覆盖](rust/tests-coverage.md)

### Python 源码测试

```powershell
./.venv/Scripts/python.exe -m pip install -e ".[dev]"
./.venv/Scripts/python.exe -X utf8 -m pytest
# 原生/现场集成用例按环境变量启用，缺少对应环境时会明确跳过。
```

具备已核验工程与原生报告时，在项目根目录运行完整后台流程（含打包需 Python 3.11+）：

```powershell
py -X utf8 -m tools.run_verification <工程绝对路径> <原生核验JSON绝对路径> <新输出目录> --package
```

源码包含 Rust 服务及编译和仿真工作进程，也包含 Python 服务、C# 原生适配源码、测试、工艺示例及文档。GX Works2 安装程序和专有 DLL 不随仓库分发。

## 支持范围

| 能力 | 当前边界 |
|---|---|
| 离线编写与分析 | Windows Rust 便携版或 Python 源码版。主要验证 FX3U/FX3UC，部分 Q/L 解析和 MC 能力按各工具说明 |
| 梯形图原生输出 | Windows。Rust 版支持 FX3U/FX3UC 单 MAIN 普通梯形图的原生编译和重开；源码写入按工具回执核对编译要求 |
| 原生 SFC 编译 | GX Works2 **1.620.0.1 / FX 14.67**，库哈希匹配且使用兼容双块模板 |
| GX Simulator2 | 已核验中文 1.620 的 FX 引擎；按可执行文件 SHA256 限定版本 |
| SFC 图形 | 顺序、双路选择、显式跳转；暂不支持并行分支和任意模板布局 |
| `.gxw` 读取 | 已知记录可解析；未知构造返回停止原因和部分结果，不伪造完整程序 |
| 不动作诊断 | FX3U/FX3UC 的 Y/M 输出；布尔条件和支持的 16/32 位有符号整数比较 |
| 实体 PLC | 独立 MC 协议通路，地址由服务端白名单限定。写入与远控要求一次性人工授权。 |

FX 工程与仿真的 X/Y 使用八进制规则，MC 工具按各自设备地址定义处理。取不到的值不补零。交付包不含原生 GXW 全工程，SHA256 校验不等于签字认证；现场信息和验收结论保留待填。

## 文档与源码

- [通用编写与验收](docs/通用编写与验收.md) / [GX Simulator2](docs/GX_SIMULATOR2.md)
- [原生 SFC](docs/原生SFC_1620验证.md) / [工程技能](docs/工程技能.md)
- [版本补丁与导入核验](docs/EDIT_AND_VERIFY.md) / [可靠性说明](docs/RELIABILITY.md)
- [三菱与竞赛参考](docs/PLC竞赛与优秀案例参考_20261022.md) / [研究来源](docs/RESEARCH.md)
- [服务源码](src/gxworks2_mcp) / [测试](tests) / [示例](examples) / [验证工具](tools)

历史技术记录按各文档日期理解，当前支持范围以本页和对应工具的参数校验为准。

## 许可证与致谢

本项目代码采用 [MIT License](LICENSE)。复用的数据表与参考资料分别遵守其原许可证，详见 [第三方资料归属](third-party/README.md) 与 [NetToGXSim2 参考说明](third-party/NetToGXSim2-NOTICE.txt)。感谢相关开源项目提供的接口研究与公开资料。
