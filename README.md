# GX Works2 MCP

**让 AI 把三菱 PLC 程序写进工程，并带着验证结果交付。**

[![MIT License](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Python 3.10+](https://img.shields.io/badge/Python-3.10%2B-3776AB?logo=python&logoColor=white)](pyproject.toml)
[![Windows native](https://img.shields.io/badge/Native-Windows-0078D4)](#支持范围)
[![MCP stdio](https://img.shields.io/badge/MCP-stdio-7C3AED)](#接入-ai-客户端)
[![GX Works2 verified](https://img.shields.io/badge/GX_Works2-1.620_verified-00875A)](docs/原生SFC_1620验证.md)
[![Multi-Agent](https://img.shields.io/badge/Multi--Agent-Collaboration-0E7490)](#多-agent-协作)
[![Local validation](https://img.shields.io/badge/Local_tests-582_passed_%2F_44_skipped-00875A)](docs/公开版验收.md)

面向 **GX Works2 / MELSEC** 的开源 MCP（Model Context Protocol）服务器，覆盖梯形图与 SFC 编写、原生 `.gxw` 读写、GX Simulator2 批量验收、不动作诊断、改动影响分析及调试资料交接。

**支持通过标准 MCP 接入 Claude Code、Codex、WorkBuddy、DeepSeek Harness、Cursor 等智能体客户端**，将三菱 PLC 工程能力接入已有 AI 工作流。

核心链路已在 **Windows + GX Works2 1.620 + FX3U/FX3UC** 的限定环境验证。AI 负责理解工艺和编写逻辑，MCP 负责确定性操作、检查与证据留存。第三方独立项目，与三菱电机无隶属关系。

[快速开始](#快速开始) · [多 Agent 协作](#多-agent-协作) · [工具导航](#工具导航) · [验证结果](docs/公开版验收.md) · [支持范围](#支持范围)

## 为什么值得用

**v0.1.2 加固真机 PLC 访问。** 远程控制默认关闭，在线访问需要配置设备白名单，写入和远程控制需要操作员逐次签名。升级后请重新连接 MCP 服务。[真机配置](#真机访问和操作员审批) · [更新记录](CHANGELOG.md)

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
- 同输入基准中，普通梯形图源码写入中位耗时 **466 → 167 ms**，STL 顺控 **439 → 163 ms**。这是文件写入函数的历史实测，不包含模型编写或 GX 编译时间。[测量方法](docs/第二轮优化验证.md)

## 快速开始

需要 Python 3.10+。原生工程写入、原生编译和模拟器功能需要 Windows；原生 SFC 编译和仿真还需要自行合法安装兼容版本的 GX Works2。

```powershell
git clone https://github.com/Links2008/gxworks2-mcp.git
cd gxworks2-mcp
py -m venv .venv
./.venv/Scripts/python.exe -m pip install -e ".[native,ui,dev]"
./.venv/Scripts/python.exe -X utf8 -m gxworks2_mcp
```

最后一行启动 stdio MCP 服务，通常应由 AI 客户端启动。只使用离线编写、分析和 CSV 导出时，可安装 `pip install -e .`；开发测试增加 `.[dev]`。原生写入无需启用界面自动化。

### 接入 AI 客户端

支持标准 **stdio MCP** 接入，客户端在本地启动 Python 服务，并发现、调用 PLC 工具。不同智能体沿用各自的 MCP 配置方式：

| 智能体 / 客户端 | 接入方式 | 官方说明 |
|---|---|---|
| **Claude Code** | `claude mcp add --transport stdio`，或项目 `.mcp.json` | [Claude Code MCP](https://code.claude.com/docs/en/mcp) |
| **Codex** | `codex mcp add`，或 `~/.codex/config.toml` 中的 `[mcp_servers.gxworks2]` | [Codex MCP](https://developers.openai.com/codex/mcp) |
| **WorkBuddy** | MCP 配置入口；用户级 `~/.workbuddy/mcp.json` 或项目级 `.workbuddy/mcp.json` | [WorkBuddy MCP](https://www.workbuddy.ai/docs/zh/workbuddy/From-Beginner-to-Expert-Guide/Function-Description/MCP-Guide) |
| **DeepSeek Harness（DSH）** | `@deepseek-ai/dsh-mcp-client` 插件，设置 `transport: stdio` 及服务启动命令 | [DSH MCP Client](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/mcp/mcp-client/README.md) |
| **Cursor** | 项目级 `.cursor/mcp.json` 或用户级 `~/.cursor/mcp.json` | [Cursor MCP](https://cursor.com/docs/mcp) |
| **其他支持 stdio MCP 的智能体** | 配置 Python 可执行文件、模块参数与环境变量 | 以客户端自身的 MCP 文档为准 |

以上为基于官方 MCP 能力的接入支持，核对日期为 **2026-10-23**。本项目已验证标准 stdio 握手、工具发现/调用及 DSH 同方式启动；尚未逐一完成所有客户端的完整工艺验收。原生写入、编译与模拟器功能仍要求服务运行在符合[支持范围](#支持范围)的 Windows 环境。

下面的 JSON 适用于采用 `mcpServers` 结构的客户端；**Codex 使用 TOML，DSH 插件使用其配置格式**。将示例路径替换为本机实际路径：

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
| 编写与增量修改 | `gx_program_prepare`、`gx_program_create`、`gx_program_read`、`gx_program_slice`、`gx_program_patch` |
| 原生工程 | `gx_write_project`、`gx_sfc_write`、`gx_sfc_read`、`gx_gxw_inventory`、`gx_gxw_open`、`gx_gxw_comments` |
| 逻辑检查 | `gx_program_validate`、`gx_where_used`、`gx_trace_device`、`gx_lint_program` |
| 调试与改动评估 | `gx_diagnose_output`、`gx_change_impact` |
| 虚拟 CPU | `gx_simulator_start`、`gx_simulator_status`、`gx_simulator_control`、`gx_simulator_read`、`gx_simulator_inputs`、`gx_simulator_press`、`gx_simulator_verify`、`gx_simulator_stop` |
| 交付资料 | `gx_handover_export`、`gx_handover_verify` |
| 工程技能 | `gx_skill_list`、`gx_skill_read` |
| CSV 与可选 UI 通路 | `gx_program_export_csv`、`gx_program_import_csv`、`gx_import_csv`、`gx_compile_csv`、`gx_verify_import` |
| 独立 MC 协议通路 | `plc_probe`、`plc_read`、`plc_write`、`plc_remote_control` |

### 真机访问和操作员审批

真机 MC 访问默认关闭。服务管理员可在 MCP 进程的启动环境中设置以下变量，修改后重启服务。

| 变量 | 用途 |
|---|---|
| `GXWORKS2_MCP_PLC_ALLOWLIST` | 逗号分隔的 `IPv4:端口[/tcp 或 /udp]`，例如 `192.0.2.10:5556/tcp,192.0.2.11:5000/udp`。省略协议时为 TCP。空值或格式错误会拒绝真机网络访问。 |
| `GXWORKS2_MCP_PLC_ALLOWED_SIGNERS` | OpenSSH `allowed_signers`（受信签名者）文件的绝对路径。服务启动时加载公钥，文件在运行中变更或被移除时拒绝审批。更新后需重启服务。 |
| `GXWORKS2_MCP_ENABLE_PLC_REMOTE_CONTROL` | 显式设为 `1` 才允许申请远程启停、暂停或清除锁存。 |

`plc_probe`、`plc_read`、`plc_write`、`plc_remote_control` 都按地址、端口和协议精确匹配白名单。`plc_find_ports` 只探测白名单允许的 TCP 5000、5555、5556。`plc_list_ports` 读取本地串口登记。

审批使用系统 OpenSSH 的 `ssh-keygen -Y`。服务端查找 Windows 系统 OpenSSH 或 `/usr/bin/ssh-keygen`，只读受信公钥。将专用审批私钥保存在操作员控制的设备上，服务配置和受信公钥文件由服务管理员保护。公钥文件每行按下列格式添加一位受信操作员。

```text
gxworks2-operator namespaces="gxworks2-mcp-plc" ssh-ed25519 <公钥的 Base64 字段>
```

1. 调用 `plc_write` 或已启用的 `plc_remote_control`，省略签名和审批编号。工具返回 `approval_id`、`approval_request` 和 5 分钟有效期。此时尚未连接 PLC。
2. 操作员核对 `approval_request` 中的目标及动作。位值只接受整数 0 和 1，字值接受 −32768 到 65535 的整数，审批文本以 0 到 65535 显示实际发送的字值。无效值、字内位地址（例如 `D100.3`）和超出 MC 帧范围的写入会在审批前拒绝。
3. 操作员可在自己的 PowerShell 终端，从保存的工具响应 `plc-response.json` 提取原样审批文本。

   ```powershell
   $approval = Get-Content -Raw -LiteralPath .\plc-response.json | ConvertFrom-Json
   $approval.approval_request
   ```

   核对并同意后执行签名命令。

   ```powershell
   $requestPath = Join-Path (Get-Location) 'plc-request.json'
   [IO.File]::WriteAllText($requestPath, $approval.approval_request, [Text.UTF8Encoding]::new($false))
   ssh-keygen -Y sign -f 'C:\operator\keys\gxworks2-approval' -n gxworks2-mcp-plc $requestPath
   Get-Content -Raw -LiteralPath "$requestPath.sig"
   ```

4. 在原 MCP 会话用相同操作参数提交 `approval_id` 和完整的 `approval_signature`（签名文件文本）。`plc_write` 提交签名时仍需 `confirm=true` 和 `allow_write=true`。服务端核验后在连接前消耗审批。操作变化、审批已使用、过期或服务重启后，需重新申请。

远程 RUN 默认保留软元件数据。`commandAcknowledged` 表示 PLC 已应答，`verified` 提供 CPU 状态回读。`ok: true` 表示回读与请求的 RUN、STOP 或 PAUSE 一致。未知型号、读回失败或清除锁存仅收到应答时，工具会提示状态仍待确认。

每个 MC 请求的发送和完整应答共用一个 `timeout`，连接建立另用同样的时限。超时或帧损坏后关闭连接，请求发出后丢失应答时返回 `outcomeUnknown: true`。`plc_write` 此时返回 `written: null`，表示无法确定实际写入点数。执行重试前先核对真机状态。

## 验证与开发

最近完整验收：**2026-10-23，626 项测试中 582 通过、44 项环境门控跳过；53 次真实 MCP 调用完成。** 包含正常动作、异常/恢复、16 种连续输出组合、14 步模式测试，以及交付包同版通过/异版拒绝。

完整自动流程（全量回归 + 后台仿真 + 打包核对）本机实测 **66.644 秒**，不包含新功能编写时间。后台验收未切换桌面，前后前台窗口句柄一致，模拟器已退出。徽章是带日期的本机验收快照，不是持续集成状态。[结果与复现边界](docs/公开版验收.md)

```powershell
py -X utf8 -m pytest
# 原生/现场集成用例按环境变量启用，缺少对应环境时会明确跳过。
```

具备已核验工程与原生报告时，在项目根目录运行完整后台流程（含打包需 Python 3.11+）：

```powershell
py -X utf8 -m tools.run_verification <工程绝对路径> <原生核验JSON绝对路径> <新输出目录> --package
```

源码包含 Python 服务、C# 原生适配源码、测试、工艺示例及文档。GX Works2 安装程序和专有 DLL 不随仓库分发。

## 支持范围

| 能力 | 当前边界 |
|---|---|
| 离线编写与分析 | Python；主要验证 FX3U/FX3UC，部分 Q/L 解析和 MC 能力按各工具说明 |
| 梯形图原生源码写入 | Windows + pywin32；简单梯形图/支持的 STL，生成后仍可能需要 GX 编译 |
| 原生 SFC 编译 | GX Works2 **1.620.0.1 / FX 14.67**，库哈希匹配且使用兼容双块模板 |
| GX Simulator2 | 已核验中文 1.620 的 FX 引擎；按可执行文件 SHA256 限定版本 |
| SFC 图形 | 顺序、双路选择、显式跳转；暂不支持并行分支和任意模板布局 |
| `.gxw` 读取 | 已知记录可解析；未知构造返回停止原因和部分结果，不伪造完整程序 |
| 不动作诊断 | FX3U/FX3UC 的 Y/M 输出；布尔条件和支持的 16/32 位有符号整数比较 |
| 实体 PLC | 独立 MC 通路存在；当前仿真与离线结果不等同于实体设备、接线或机械验收 |

X/Y 使用 FX 八进制规则；取不到的值不补零。交付包不含原生 GXW 全工程，SHA256 校验不等于签字认证；现场信息和验收结论保留待填。

## 文档与源码

- [通用编写与验收](docs/通用编写与验收.md) / [GX Simulator2](docs/GX_SIMULATOR2.md)
- [原生 SFC](docs/原生SFC_1620验证.md) / [工程技能](docs/工程技能.md)
- [版本补丁与导入核验](docs/EDIT_AND_VERIFY.md) / [可靠性说明](docs/RELIABILITY.md)
- [三菱与竞赛参考](docs/PLC竞赛与优秀案例参考_20261022.md) / [研究来源](docs/RESEARCH.md)
- [服务源码](src/gxworks2_mcp) / [测试](tests) / [示例](examples) / [验证工具](tools)

历史技术记录按各文档日期理解，当前支持范围以本页和对应工具的参数校验为准。

## 许可证与致谢

本项目代码采用 [MIT License](LICENSE)。复用的数据表与参考资料分别遵守其原许可证，详见 [第三方资料归属](third-party/README.md) 与 [NetToGXSim2 参考说明](third-party/NetToGXSim2-NOTICE.txt)。感谢相关开源项目提供的接口研究与公开资料。
