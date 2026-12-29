# GX Works2 MCP

[![Rust Offline CI](https://github.com/Links2008/gxworks2-mcp/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Links2008/gxworks2-mcp/actions/workflows/ci.yml)
[![Windows x64](https://img.shields.io/badge/Windows-x64-0078D4)](https://github.com/Links2008/gxworks2-mcp/releases)
[![MIT License](https://img.shields.io/badge/license-MIT-475569)](LICENSE)
[![GitHub Stars](https://img.shields.io/github/stars/Links2008/gxworks2-mcp?style=social)](https://github.com/Links2008/gxworks2-mcp)

**简体中文** · [English](README.en.md) · [公开版本](https://github.com/Links2008/gxworks2-mcp/releases) · [工具与验证说明](rust/README.md)

让支持 MCP 的 AI 助手读取三菱 GX Works2 工程、追查输出条件、比较两版逻辑，并在授权后把修改另存为工程副本。

例如，两版程序都能搜到 `Y1`，但修改后多了一条绕开该触点的并联支路。基线比对会列出受影响的输出、修改前后的条件和对应行号。

**[下载 Windows x64 便携包](https://github.com/Links2008/gxworks2-mcp/releases/latest) · [安装和升级](docs/install.md) · [更新记录](CHANGELOG.md) · [v1.8.1 源码](https://github.com/Links2008/gxworks2-mcp/tree/v1.8.1)**

如果它帮你省下了查梯形图或排故的时间，欢迎到 [GitHub 项目主页](https://github.com/Links2008/gxworks2-mcp) 点一下右上角的 **⭐ Star**。谢谢你的支持！

## v1.8.1 修复了什么

- **梯形图判断**　插入 `NOP` 后保留原条件。首个 `END` 后的代码不再参与驱动或复位分析。FX3U/FX3UC 的 IL 和结构化回路共用 `OUT` 目标与预设值校验。
- **受影响的地址**　双字比较包含高字，变址乘除按实际结果宽度展开。基线比对会标出脉冲、比较结果和位组写入涉及的每个 Y 点。只改设备注释也会生成复核项。
- **结果可信度**　锁存输出单独列出置位与复位条件。短录波标记采样不确定性。SFC 预览区分逻辑和模板。补丁预览拒绝过期的源文件摘要。
- **安装升级**　Codex 的普通表、行内表和点号键都按 TOML 语法解析。更新直接启动命令时保留其他配置，自定义启动器保持原样。

> 本文对应 `1.8.1`。连接后先核对版本和工具清单。旧客户端可能仍在运行先前安装的服务。

## 给 AI Agent 的执行顺序

1. **识别环境。** 完成 MCP 初始化，读取 `tools/list`，调用 `gx_workspace_status`。记录服务版本、工具档位和可用后端。旧版缺少版本字段时读取初始化响应的 `serverInfo.version`。
2. **确认对象。** 从已提供的信息提取目标文件、CPU、程序块和任务。给 `gx_gxw_capabilities` 传绝对 `path`，按返回的 `programs` 选择完整块名。多个候选无法区分时先问清。只读分析不需要连接实体 PLC。
3. **只读优先。** 先列出证据、未解析范围和改动建议。区分工程注释与推断。快照缺失时不要编造点位值。遇到 `literalWarnings` 先核对原始 IL，暂停生成和交付。
4. **按授权操作。** 仅读取时停在分析结果。需要修改时先预览，确认后只写新路径。仿真输入、实体通信、写入或启停各自需要明确授权。不要从一次代码审查推断出设备操作权限。
5. **按证据交付。** 返回文件、块名、版本或摘要、触发问题的指令位置、建议复测项。静态审查、原生编译、独立重开、虚拟 CPU 验证和现场验收分别报结果，未执行的写「未验证」。

| 识别档位 | 工程入口 | 参数习惯 |
| --- | --- | --- |
| `core`，默认 39 项 | `gx_project_read`、`gx_gxw_patch` | 以 `.gxw` 文件 `path` 为主，下方示例使用此档 |
| `legacy`，兼容 77 项 | `gx_gxw_st_read`、`gx_sfc_read`、`gx_gxw_patch_preview` / `gx_gxw_patch_save` | 工作区审查使用 `name`，文件工具使用 `path`。逐项读取 `inputSchema` |

若只看到 58 项且缺少 `gx_safety_audit`，核对客户端启动的可执行文件及版本。不要伪造缺失工具的调用结果。此版本还会返回 `executable`、`toolProfile`、`toolCount` 和 `availableTools`。

**兼容档的旧程序排查。** 用 `gx_gxw_inventory` 枚举块，`gx_gxw_open` 读取已解码块和注释。只读时省略 `import_into`。已有命名工作区时，用 `gx_where_used` 查引用，`gx_trace_device` 递归找上游，`gx_device_usage` 核对占用。不要把文件路径当作工作区名称。

例如，工作区 `LineA` 的 `Y0` 由 `M20` 驱动，`M20` 又要求 `M10` 和 `X1`。调用 `gx_trace_device`，参数为 `{"name":"LineA","device":"Y0","max_depth":4}`。沿 `writes[].expands` 展开依赖，再用现场快照检查各层的实际值。遇到 `boundary` 时标出追踪边界。结构依赖本身无法说明哪个输入在故障时发生变化。

## 第一次调用 · 不改工程

以下是 MCP `tools/call` 的 `params`，逐项调用。第一段不需要文件。第二段只预览由两个串联触点驱动内部继电器 M20 的 FX3U 回路。检查返回的指令和诊断，不应生成工程文件。

```json
{"name":"gx_workspace_status","arguments":{}}
```

```json
{"name":"gx_build_ladder","arguments":{"cpu":"FX3U","dry_run":true,"rungs":[{"out":"M20","logic":{"and":["X0","X1"]}}]}}
```

已下载源码时，把示例路径改为 [FX3U 空白样本](src/gxworks2_mcp/data/fx3u-ladder.gxw) 的绝对路径。先查能力，再读取程序。这个样本的 `body.il` 应为 `END`，两次返回的 `sourceSha256` 应一致。

```json
{"name":"gx_gxw_capabilities","arguments":{"path":"C:/PLC/fx3u-ladder.gxw"}}
```

```json
{"name":"gx_project_read","arguments":{"path":"C:/PLC/fx3u-ladder.gxw","program":"MAIN.Program.pou"}}
```

## 只读接手老工程

假设一条产线的驱动关系为 `X0 → M10`、`M10 AND X1 → M20`、`M20 → Y0`。下面四次调用使用同一个示例工程。请换成实际路径、已核对的点名和同一时刻的采样值。两个档位都支持，不需要先导入工作区。

```json
{"name":"gx_project_scan","arguments":{"path":"C:/PLC/LineA.gxw","limit":50}}
```

```json
{"name":"gx_project_xref","arguments":{"path":"C:/PLC/LineA.gxw","device":"M20"}}
```

```json
{"name":"gx_project_explain","arguments":{"path":"C:/PLC/LineA.gxw","io_labels":{"X1":"Ready feedback"}}}
```

```json
{"name":"gx_fault_trace","arguments":{"path":"C:/PLC/LineA.gxw","device":"Y0","snapshot":{"M8000":1,"Y0":0,"M20":0,"M10":1,"X0":1,"X1":0}}}
```

1. 检查 `coverage` 和 `blocks[].issues`。某块出现未知指令时，保留可确认的前缀、其他独立网络和其他块。按 `blockId`、`section`、`line` 引用原文，行号在片段内从 1 开始。禁止跨缺口拼接或据此回写。
2. 查 `references`。M20 应在一处写入、另一处读取。`implicit` 表示隐式占用，`binding` 是步状态绑定，`lexical` 只代表 ST 词法命中。检查 `coverage.hasIndexGaps` 和 `indexWarnings`。不能据零命中断定地址空闲。
3. 查 `devices[].conditions` 和 `drives`。保留 `existingComment`，另列 `providedLabel`、`nameConflict` 与 `draft`。标为 `logic_only` 的草稿只解释程序关系，设备用途需对照图纸。不会修改工程。
4. 查 `trace` 和 `candidates`。本例沿 `Y0 → M20 → X1` 找到值为 0 的 X1。保留 `writers[].unmet` 的 `all` 或 `any` 分组。缺值时按 `missingDevices` 补采，遇到 `stops` 或 `truncated` 要报告边界。只支持 FX3U/FX3UC 的 Y、M 未动作分析。省略 `snapshot` 只列待查条件，不会连接设备或模拟器。

前三项用 `start` 和 `limit`（1–200）分页，下一页用 `nextStart`。建议四项调用都沿用首次返回的 `sourceSha256` 作为后续的 `source_sha256`。只统计活动 POU，无 POU 时才读编译结果。源码可读性与运行状态、物理接线、机械故障分别判断。

## 复测、回放和交接

两种档位使用相同参数。以下示例沿用上面的 LineA，Before 为修改前的同名程序块，Comm 是独立的 FX3U 通信工程。四个工具均不改写工程，不连接设备。

**改动后怎样复测？** 对多块工程指定同名 `program`。查看 `cases` 的优先级、变更位置、测试步骤及预期结果。状态 `not_run` 表示尚未执行。检查 `analysisComplete`、`affectedOutputs` 和 `ioCheck`。分析范围为受支持的 FX 或 Q 工程中可完整解码的选定块。翻页时固定 `baseline_sha256`、`source_sha256` 和点表。交接当前工程时可选 `currentEvidenceIds`。

```json
{"name":"gx_retest_plan","arguments":{"path":"C:/PLC/LineA.gxw","baseline_path":"C:/PLC/Before.gxw","io_csv":"device,direction\nX0,input\nX1,input\nY0,output"}}
```

**最早在哪一帧看到偏差？** 示例在 10 ms 首次观测到 Y0 偏离期望值。查看 `focus.diagnosis`，用从 0 开始的 `frame` 选其他帧。CSV 首列为 `atMs` 或 `time_ms`，时间非递减，最多 4096 帧、256 点。空白表示未知。检查 `quality` 中的同时间戳、缺值、超长间隔和截断。单帧变化无法确定实际脉宽或故障原因。

```json
{"name":"gx_fault_replay","arguments":{"path":"C:/PLC/LineA.gxw","device":"Y0","expected":1,"max_gap_ms":20,"csv":"atMs,M8000,Y0,M20,M10,X1,X0\n0,1,1,1,1,1,1\n10,1,0,0,1,0,1\n20,1,1,1,1,1,1"}}
```

也可将已有 `gx_simulator_verify` 的结果对象传入 `recording`，其时间线只记录变化。配置绝对路径 `GXWORKS2_EVIDENCE_DIR` 后，可附 `archive=true` 和当前 `source_sha256` 保存记录，含元数据上限为 2 MiB。重连后用 `recording_id` 传入返回的 `recordingId` 或同一工程块已持久化的仿真记录 ID。每次只选一种来源。

回放会读取每帧的 `types`，也能读取旧归档的 `scenario.steps[step].types`。保留完整记录，核对 `focus.types`、`quality.typeChanges` 和实际采样间隔。相邻帧类型改变时跳过该点的数值差分。CSV 没有双字类型信息。

**怎样在新会话继续？** 先读取交接记录。首次返回 `not_found` 时，可传 `action=save`，用返回的 `sourceSha256` 填写 `source_sha256`，附上 `notes`、`pending` 字符串数组、`watch` 地址数组和可选的 `evidence_ids`。更新须附 `revision` 和全部要保留的内容。记录存于 MCP 工作区的 `project-context-v1` 子目录。新会话按原路径加载。遇到 `source_changed` 重新核对工程，`evidenceWarning` 表示证据未能全部复核。历史备注不代表操作授权。

```json
{"name":"gx_project_context","arguments":{"path":"C:/PLC/LineA.gxw","action":"load"}}
```

**通信参数是否符合现场清单？** 对照 `entries[].detail`、`entries[].findings`、`reviewItems` 和 `coverage`。支持 FX3U/FX3UC 的模块缓冲区、串行收发、变频器指令及常用 ADPRW 请求。检查站号清单、D 寄存器 MOV 直接常量和 MODBUS 串口格式。赋值条件、动态地址、实际协议、量纲和设备响应还需单独确认。指令与参数规则参考三菱 [FX3 编程手册](https://dl.mitsubishielectric.com/dl/fa/document/manual/plc_fx/jy997d16601/jy997d16601r.pdf) 和 [MODBUS 串行通信手册第 6.2、8.3 节](https://dl.mitsubishielectric.com/dl/fa/document/manual/plc_fx/jy997d26201/jy997d26201g.pdf)。

```json
{"name":"gx_comm_review","arguments":{"path":"C:/PLC/Comm.gxw","stations":[1,2],"parameters":{"D8409":1000},"serial":{"D8400":{"baud":9600,"dataBits":8,"parity":"even","stopBits":1,"interface":"RS485"}}}}
```

在 FX3U/FX3UC 上，`gx_project_xref` 从 PLC 本地视角标记读写。ADPRW 功能码 03/04 接收的寄存器标为 W，10H 发送的寄存器标为 R。仅展开长度明确且未越界的普通 D/R 范围。RS/RS2 的 `bufferScope=head_only` 表示只识别了收发首地址，需核对打包模式。[三菱数据通信手册](https://dl.mitsubishielectric.com/dl/fa/document/manual/plc_fx/jy997d16901/jy997d16901r.pdf)

## 仿真与调试

**与外部 GX 程序并用**　编译前会核对编辑器、GX Simulator2 和其他编译桥。检测到外部启动、退出或仿真运行时，原生编译会排队并让出锁，模拟器仍可停止。检测到模拟器退出但编辑器仍在时，最多留出 15 秒等待编辑器关闭。编辑器提前退出后只等 3 秒确认稳定。排队上限使用 `GXWORKS2_NATIVE_TIMEOUT_SECS`，默认 60 秒。收到 `gx_runtime_busy` 时先核对当前工程和虚拟 CPU，请勿自动关闭其他实例或确认弹窗。等外部操作结束后重新预览，再按原授权范围执行。运行期间发生切换时，只有受支持且没有部分输出的请求才会在独立副本上重试一次。检查 `nativeProjectCompile.externalGxWaitMs` 和 `editorStartupRecovery` 了解等待和重试情况。MCP 不接管其他程序，无法阻止外部程序在厂商调用中途启动。

GX Simulator2 支持下述 FX 和 Q 虚拟 CPU。先核对目标窗口、工程版本和操作授权，再从 `gx_simulator_status` 取正在运行的 `pid`。以下四个工具在 core 和 legacy 都可用。只在单独仿真副本上测试，保留原工程。用绝对路径设置 `GXWORKS2_EVIDENCE_DIR` 以保存录波和版本证据。

1. **自动复测**　`gx_retest_run` 传 `path`、`baseline_path`，可指定同名块 `program` 和 `outputs`。默认按基线生成受影响 Y 的稳态真值表。`expect_from=current` 用于检查现版是否符合其自身逻辑，无法证明改动符合工艺。先检查 `steps`、`skipped` 和 `coveredOutputs`，执行时保留预览参数，增加 `preview_id`、`pid` 和 `confirm=true`。只支持可推导的组合逻辑与部分非保持定时器，最多 6 个独立 X、64 组、60 秒等待预算。失败即停，检查 `passed`、`untestedSteps` 和 `simulation.inputsRestored`。异常中断后复核输入。虚拟 CPU 的内部状态可能已改变。
2. **触发录波**　`gx_fault_capture` 传 `action=arm`、`path`、`pid`、`devices` 和 `trigger`，例如 `{"device":"Y0","op":"falling"}`。比较触发另传 `value`。触发地址须在列表中。可设 `pre_samples`、`post_samples`、`sample_ms` 和 `timeout_ms`，默认等待 60 秒，上限 1 小时。用同一进程的 `action=status` 或 `stop` 配合 `job_id`。每进程一次只保留一项，开始新任务前取回结果。检查 `recording.windowComplete`、`maxSampleGapMs` 和 `persisted`。把 `recording` 或已归档的 `recordingId` 传给 `gx_fault_replay` 的 `recording` 或 `recording_id`。采样无法排除短脉冲。
3. **SFC 卡步**　`gx_sfc_stall` 传 `path`，可指定 `block`。提供 `snapshot` 离线分析，或提供 `pid` 和 `observe_ms` 观察虚拟 CPU。例行扫描块不作为顺控步。查看活动步、目标步以及 `transitions[].condition.unmet`。同一活动步在观察窗口的各次采样都被阻断时标记 `suspectedStall`，是否超时要核对工艺。拓扑未核验时不推断。
4. **运行版本**　`gx_runtime_check` 的 `action=preview` 需要原始 `path`、新的绝对 `artifact_path` 和 `marker_start`。适用于可完整解码且符合指令限制的 FX 或 Q 单 MAIN 梯形图。确认连续 9 个普通 D 字无内部或外部占用后，用相同参数传 `action=build`、`preview_id`、`source_sha256` 和 `confirm=true`。仿真副本在 END 前增加 8 个版本字和 1 个运行计数器，禁止下载到现场设备。把该副本加载至模拟器并 RUN。用原文件 `path`、`action=check`、`build_id` 和 `pid` 核对。复测预览及执行均传 `build_id`，即可在运行前后检查。未传时保留 `programMatchVerified=false`。标记匹配基于构建记录、文件指纹和实读数据，不能排除保留标记的在线修改。`binaryReadbackVerified=false` 表示没有逐字读回 CPU 程序。

## AI 判读规则

1. **程序块和通信去向**　`gx_dataflow` 的 `external_send` 指向外部端点，`external_receive` 从端点指回程序。例如 D240 可追到 TO 指令指定的模块和缓冲区。RS/RS2 只核对收发首址，发送数据不直接决定接收内容。查看 `location.condition` 和 `location.contacts` 区分常开、取反和边沿。检查 `multipleWriters` 中每一处写入条件、块和行号。多处写入可能互斥，不能由列表顺序判断谁最后生效。
2. **录波缺口**　`gx_fault_replay` 与 `gx_timing_chart` 共用 `quality`。显式 `max_gap_ms` 优先。缺省时用记录的周期，或至少三个正时间间隔的中位数，乘 1.5 得到提示门限。若有至少 7 个正间隔、中位数比请求周期高出 10% 以上，且至少三分之二的间隔在中位数上下 25% 内，则按实测中位数判定局部缺口，另报整体采样偏慢和超过请求周期 1.5 倍的次数。查看 `thresholdSource`、`gapAssessment` 和 `gapWindows`（最多 64 段）。图中可跳至橙色缺口两端。仅记录变化、样本不足或周期不明时不能宣称连续覆盖。不等周期采样建议指定门限。
3. **通信重试**　`gx_comm_diagnose` 在同一记录内保留超时未决请求。检查 `possibleRetryOf`、`ambiguousResponses` 及 `findings`。站号、功能码和帧内容不足以区分新旧请求时，返回 `ambiguous_response` 并列出候选，不计入正常响应。单条应答最多列 16 个候选。存在歧义的未决请求保留到本段结束，后续同类应答也可能继续标为不确定。
4. **验收状态变化**　`gx_retest_run` 的 `ok` 仅表示调用成功。`testedVectorsPassed` 是已生成用例的执行结果，`programMatchVerified` 表示运行标记前后匹配。需要核验版本时在预览及执行均传 `build_id`。源文件稳定、请求输出全部覆盖、用例全部通过且前后标记匹配，才返回 `status=simulation_passed` 和 `passed=true`。旧版的成功状态 `passed` 已更名。无标记且用例均通过时返回 `version_unconfirmed` 和 `passed=false`。只覆盖部分输出时返回 `partial`，用例失败返回 `failed`。工艺验收始终单列为 `processAcceptance=not_evaluated`。

## 补注释、看波形、追数据与查通信

这四个工具在 core 和 legacy 均可调用。先读 `gx_workspace_status` 和工具 schema。输入 `path` 指向本地 GXW。跨步骤保留 `sourceSha256`，作为下一次调用的 `source_sha256`。文件变化后重新分析。

| 现场问题 | Agent 的调用方法 | 必须向工程师说明 |
| --- | --- | --- |
| 怎样给旧工程补注释？ | `gx_comment_batch` 传新的绝对 `output_path`，按需传 `io_labels` 或 `io_csv`（列名 `device,comment` 或 `地址,注释`）。用 `devices` 分批，每批最多 200 点。查看 `changes`、`unusedDevices` 和 `additions`。 | 只支持完整可读的 FX3U/FX3UC 单 MAIN 梯形图和可无损重建的标准注释表。已有注释保留。逻辑草稿默认只展示，确需加入时设 `include_inferred=true` 重新预览。确认差异后沿用全部参数，增加 `confirm=true`、`preview_id`、`source_sha256`。只新建副本。核对 `readbackVerified`。 |
| 输出何时偏离预期？ | `gx_timing_chart` 传 `device`、期望值 `expected`，并从 `csv`、`recording`、`recording_id` 中选一个。可指定 `devices` 和 `max_gap_ms`。先读 `quality` 和 `firstObservedMismatch`，再传新 HTML 的绝对 `output_path` 和 `confirm=true` 导出。 | 最多 64 路含目标。双游标可比较数值和时间差。帧号从 0 开始，首次偏差与实际故障起点可能不同。缺采样不补零。HTML 嵌入所选数据与注释，按工程资料保管。 |
| 哪个块写入 D200？ | `gx_dataflow` 传 `device="D200"`，默认向上游查找，`direction="downstream"` 查去向。看 `edges[].path`、`location`、`kind` 和 `crossBlock`。默认深度 6、最多 120 条边，可设 `depth` 和 `limit`。 | 检查 `truncated`、`coverage` 和 `unresolved`。普通 D 区可传 `indices={"Z0":2}` 假设变址偏移。对每个节点只继续展开第一条路径。通信接收点、活动步、条件和赋值分开标记。静态路径不能证明运行顺序或地址空闲。 |
| 某站为什么没有响应？ | `gx_comm_diagnose` 传单通道 Modbus RTU 的 `frames` 和正整数 `timeout_ms`。每帧如 `{"at_ms":0,"direction":"tx","hex":"02 03 00 64 00 02 85 E7"}`。应答用 `rx`，时间非递减，包含 CRC。可传 `stations`、`max_poll_ms` 和观测终点 `end_ms`。 | FX3U/FX3UC，支持功能码 01–06、0F、10（十六进制），每次最多 4096 帧。查 `findingCounts`、`transactions`、`polling` 和 `truncated`。末帧未等够门限返回 `incomplete_window`。仅离线分析，未发包。ADPRW 匹配及 D8409/D8429 常量都需运行时复核。 |

协议依据见 [Modbus 应用协议](https://www.modbus.org/file/secure/modbusprotocolspecification.pdf)、[串行线路指南](https://www.modbus.org/file/secure/modbusoverserial.pdf) 和 [三菱 FX 系列 MODBUS 手册](https://dl.mitsubishielectric.com/dl/fa/document/manual/plc_fx/jy997d26201/jy997d26201g.pdf)。

## 从现场问题选择工具

| 工程师的问题 | 建议调用顺序（core） | 给出什么结果 |
| --- | --- | --- |
| 没有注释，Y0 为什么没动作？ | `gx_project_read` → `gx_diagnose_output` | 写入位置、未满足条件和缺失信号。检查 `writers`、`missingDevices` 与 `unsupportedInstructions`。离线时显式传 `snapshot`，省略会尝试读取当前虚拟 CPU |
| 改完程序后哪几步需要重测？ | `gx_baseline_drift` → `gx_change_impact` | 前者传 `baseline_path`、`current_path`，后者传 `before_path`、`after_path`。列出受影响输出与未分析范围 |
| 新增点位可能占用旧地址吗？ | `gx_io_table_check` → `gx_safety_audit` | 用 `io_csv` 核对方向、注释和漏登点，复核多字写入交叠。未查到引用的地址仍可能由外部或间接写入 |
| 想改现有 FX 程序，怎样保留原件？ | `gx_gxw_patch` 或 `gx_sfc_write` → 重新读回副本 | 给出预览差异、实际编译结果、输出路径和未验证项 |
| 怎样复检交接包？ | `gx_handover_export` → `gx_handover_verify` | 导出时填新的 `output_path`，核验时 `path` 指 ZIP、`source_path` 指原 GXW。检查 `integrityVerified` 和 `sourceMatch` |

**可以直接交给 Agent 的任务**

> 只读比较我提供的基线和当前工程，优先看 Y0 的所有直接驱动。按块名和行号列出改动前后必须满足的条件，指出新增并联路径、可能重叠的写入及需要补采的值。没有故障时刻的快照时，只给候选原因和最小复测步骤。不要启动模拟器或连接设备。

### 读懂返回值

- `ok=true` 表示调用完成。审查看 `passed` 和 `blockers`，点表看 `consistent`，比对看 `findings`。单块结果只覆盖该块。缺少互斥对或急停条件配置时，相关规则尚未评估。
- 支持显式声明 `spare_devices`。只有已登记且未使用的备用点可以豁免。审查报告中的 `auditSummary.status` 为 `passed`、`failed` 或 `not_evaluated`。缺少匹配审查或混用多套配置时，先重新审查或用 `evidence_ids` 选择同一配置的证据。
- 默认会话缓存最近 32 条记录。可设置 `GXWORKS2_EVIDENCE_DIR` 为专用绝对目录。收到 `persisted=true` 后保存 `archiveEvidenceId`，跨会话导出时放入 `evidence_ids`。保护含逻辑、注释和采样值的记录。离线解析也要核对 AI 客户端会把哪些内容发给模型。

## 编写、验证与支持范围

**新建梯形图**　先确认 CPU、I/O、动作顺序、联锁与复位约定。用 `gx_build_ladder` 预览，确认后沿用输入，设置 `dry_run=false`、`confirm=true` 和新 `path`。显式设置 `compile_native=false` 可生成受支持的 FX 或 Q 单 MAIN 待转换副本，`requiresCompile=true` 表示仍需编译。

**修改已有梯形图**　先用 `gx_gxw_patch` 读取指令 ID，再以 `operations` 预览。批准后原样提交操作，将 `sourceSha256`、`previewId` 映射到 `source_sha256`、`preview_id`，同时提供新 `output_path`、`dry_run=false`、`confirm=true`。遇到 `stale_source` 或 `stale_preview` 时重新读取和预览。

| CPU / 工程 | core 与 legacy 离线能力 | 本机原生编译 | GX Simulator2 |
| --- | --- | --- | --- |
| FX3U、FX3UC | 单 MAIN 梯形图生成、补丁、回读、复测预览 | 基线为 1.620.0.1 简体中文版，其他安装先做本机兼容检查 | FX 虚拟 CPU，可用版本标记核对单 MAIN |
| FX2N、FX2NC | 基础单 MAIN，生成 `FX2N/FX2NC` 工程 | 已核验的简中直接编译组件 | FX 虚拟 CPU |
| FX3G、FX3GC、FX3GA、FX3GE | 基础单 MAIN，共用 `FX3G` 工程 | 同上 | FX 虚拟 CPU |
| Q03UDV、Q04UDV、Q06UDV、Q13UDV、Q26UDV | 独立模板，基础单 MAIN。ST 读取、搜索、比较仅限 Q03UDV、Q06UDV | 已核验的简中直接编译组件 | Q 虚拟 CPU，需已核验的 1.620.0.1 简中安装和随附组件 |
| FX3U/FX3UC 图形 SFC | 双块模板生成。兼容的 2–6 块工程可定向修改动作和转移条件，跳转改接限双块 | 需分别检查模板和本机环境 | 可观察活动步，单 MAIN 版本标记不适用 |

`core` 以文件路径为主，`legacy` 的工作区工具使用名称。两档均支持以上 13 个型号入口的基础梯形图示例。共用工程不能反推设备的具体型号。表中仿真指虚拟 CPU，实体设备的扩展模块、高速计数、定位、通信和工艺验收需单独核验。

**如何判断能否继续**

- `ok` 表示本次操作结果。SFC 只给 `spec` 时查看 `specValid`。提供 `template_path` 后同时检查 `templateChecked`、`templateReady`、`missingBlocks` 和 `nextStep`。`valid` 只涵盖已请求的预检项。`runnable=false` 时仍需原生编译。若 `topologyVerified=false`，停止拓扑修改或重建。
- 静态审查的 `passed` 取决于已配置的规则。锁存输出看 `coverage.latchedOutputs`，核对每个急停能否独立触发复位。`historyVerified=false` 表示未验证运行历史。变址重叠是按零偏移给出的候选，实际范围还要核对 Z 值。
- 复测看 `testedVectorsPassed`、`programMatchVerified` 和 `passed`。版本标记只核对指定构建。`binaryReadbackVerified=false` 表示没有逐字核对运行程序。录波中 `uncertaintyReasons` 解释采样不足，`durationVerified=false` 表示未测得精确脉宽。

### AI Agent 操作 Q 系列模拟器

1. 在 GX Works2 中运行获准的工程副本。用 `gx_simulator_status` 核对 `cpu`、`pid`、`backend=q-simulator2`、`deviceAccess=true` 和 `runState=run`。每次重启都重新获取 PID。此通路不接受站号、IP 或端口。MX 模式仅支持 FX。
2. `gx_simulator_read` 可传 `{"devices":["X1A","Y1B","M10","D120"],"types":{"D120":"int32"}}`。X/Y/B/W 用十六进制，M/L/D/SM/SD/T/C/TN/CN 用十进制。T/C 是触点，TN/CN 是当前值。D/W 双字的高字占下一地址，先核对工程分配。
3. 获授权后，`gx_simulator_inputs` 传当前数字 `pid`、`confirm=true` 和 `values` 地址表。地址使用大写且不补零，每批最多 128 点。X0–XFFF、M0–M8191 写 0/1，D0–D12287 写 0–65535。Y、特殊软元件等禁止写入。先读原值，写后核对读回，用完恢复。直接写入报错时可能已有部分值改变，运行程序也可能覆盖写入值。
4. `gx_retest_run` 先预览基线与新版，确认时回传预览 ID 和 PID。复测只驱动并恢复虚拟 X。核对版本时用 `gx_runtime_check` 另建仿真专用副本，预留连续 9 个空闲 D 字，通过 SM400、MOV 和 INC 写入标记及计数。传入 `build_id` 做前后两次核对。出现 `version_unconfirmed` 时不得判通过。
5. `gx_fault_capture` 以工程路径、PID、`devices=["X1A","Y1B"]` 和 `trigger={"device":"Y1B","op":"rising"}` 布置触发。在同一 MCP 进程用 `job_id` 查询或停止。将返回的 `recordingId` 作为 `recording_id` 交给 `gx_fault_replay` 或 `gx_timing_chart`。检查 `windowComplete` 和 `maxSampleGapMs`，实际间隔可能超过目标，短脉冲可能漏采。

### 让一次扫描的脉冲可复查

普通录波按单调时钟定期取值，超时跳过过期时隙。Q 使用 GX 自带的后台监视缓存，同一批按正反顺序读两份，并检查常开和常闭标志。两份不一致时丢弃该帧，向同一虚拟 CPU 直接重读整批，次数见 `timing.monitorRechecks`。`baselineReady=true` 表示已有首帧，可开始施加测试输入。`timing.baselineSetupMs` 单列启动时间。请同时看 `maxSampleGapMs`、`timing.skippedSlots` 和计数模式的 `edgeCounts.sameScanPolls`。调小 `sample_ms` 不保证每帧来自一次新扫描。

1. **预览仿真副本**。对受支持的简单单 MAIN 使用 `gx_runtime_check`，传 `action=preview`、原始 `path`、新 `artifact_path`、`marker_start=D7300`、`edge_device=M111` 和 `edge_memory=M499`。可选一个规范 X、Y 或 M 位，辅助位限 M0–M499。示例占 D7300–D7310 和 M499。核对 `reserved`，包括外部使用。未使用边沿功能时仍只占 9 个 D。
2. **按授权另存**。传回同一参数和 `action=build`、`confirm=true`、`source_sha256`、`preview_id`。在隔离的 GX Simulator2 运行生成的副本，核对 CPU、RUN 与 PID。禁止下发到实体设备。
3. **布置触发**。`gx_fault_capture` 使用原始 `path`、刚生成的 `build_id`、当前 `pid`、`action=arm`、`devices=["M111"]` 和 `trigger={"device":"M111","op":"rising"}`。也可选 `falling` 或 `change`。标记与计数器由工具内部读取，勿将保留 D 区列为采样点。使用同一进程和 `job_id` 查询。
4. **读证据**。`edgeCounts.rising / falling` 为首帧至最后一帧的计数，含被环形窗口淘汰的早期帧。`timeline[].scanEdges` 是本帧新增量。`triggerEvidence=scan_counter_only` 表示计数有变化，但相邻电平未显示所选边沿。`triggerAtMs` 是观察到变化的时间。每次 MAIN 末尾检查一次，扫描内已消失的变化仍可能漏掉。不能据此还原精确时刻或脉宽。未带计数副本的普通录波只根据采样电平触发。

### 按型号调用

1. 先查 `gx_gxw_capabilities`。新建时把完整型号填入 `gx_build_ladder.cpu`。已有工程传入 `path` 核对 MAIN 的 `previewTool` 和 `save`。任意读回结果、残段和扩展操作数均不能单独证明可编辑。
2. 例子可用 `cpu=FX3GE`，`il` 依次为 `LD X10`、`OUT M10`、`LD M10`、`OUT Y0`、`END`，各指令用换行分隔。先传 `dry_run=true`。应返回 `cpu=FX3GE`、`projectCpu=FX3G`。FX 的 X10 为八进制，索引 8。改为 `Q03UDV` 时 X10 为十六进制，索引 16。禁止自动换算原程序或跨型号套模板。
3. 新增型号限定简单单 MAIN。共同支持基本触点、分支、M/Y 输出、SET/RST 和 16 位 MOV。M0–1535、D0–7999 为写入工具的保守范围。新增 FX 另支持 M8000 触点、INC、INV 和 T0–199、C0–199 的基本用法。Q 的 X/Y 限 0–FFF，暂不写行注释。范围是软件限制，实际 I/O 由硬件和参数决定。
4. 新增机型原生编译限定本机核验的 1.620.0.1 简中直接编译组件。保存需新路径。检查 `compiledReadback=true` 和 `nativeProjectCompile.reopenStatus=verified`。`compile_native=false` 仅输出源码副本。FX3U 专用的通信检查、批量设备注释和图形 SFC 不随型号扩展。实体设备和工艺验收另行安排。若编译与编辑器启停重叠，查看 `nativeProjectCompile` 中的 `editorStartupWaitMs` 或 `editorStartupRecovery`。仅在符合重试条件、输入未变且没有部分输出时，允许在独立副本上重试一次。

## 安装与自检

Windows x64。便携包不依赖 Python 或 Cargo。只读解析和预览可离线完成，原生编译需要兼容的本机 GX Works2。

1. 在[发布页](https://github.com/Links2008/gxworks2-mcp/releases)核对版本，选择对应的 Windows x64 便携包。按文件名核对 SHA-256，解压到新目录，四个 EXE 放在一起。已安装时先检查客户端配置，避免注册第二份服务。
2. 在解压目录运行下列命令。应看到版本和 `L`、`S2`、`S6`、`S6B` 四项 `offline_pass`。完整兼容测试要求先保存并关闭编辑器和模拟器，请另行安排。

```powershell
.\gxworks2-mcp.exe --version
.\gxworks2-mcp.exe compat-test --offline
```

3. 将下方路径换成实际路径，合并到客户端配置，保留其他服务与已有环境变量。需要兼容档时在对应环境表中设 `GXWORKS2_MCP_TOOL_PROFILE=legacy`。重连后重新列举工具。

**Codex** · `~/.codex/config.toml`

```toml
[mcp_servers.gxworks2]
command = "C:/Apps/GXWorks2-MCP/gxworks2-mcp.exe"
args = []

[mcp_servers.gxworks2.env]
GXWORKS2_MCP_TRANSPORT = "stdio"
```

**JSON** · `mcpServers`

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

[安装说明](docs/install.md) · [兼容自检](rust/compat/README.md) · [仿真说明](docs/GX_SIMULATOR2.md) · [回归范围](rust/tests-coverage.md) · [更新日志](CHANGELOG.md) · [TIA Portal V16 MCP](https://github.com/Links2008/tia-v16-mcp)

独立第三方项目，采用 [MIT 许可](LICENSE)。厂商组件需按各自许可安装。静态检查和仿真不能替代现场验收。

## Star History

<a href="https://www.star-history.com/#Links2008/gxworks2-mcp&Date">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=Links2008/gxworks2-mcp&type=Date&theme=dark" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=Links2008/gxworks2-mcp&type=Date" />
   <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=Links2008/gxworks2-mcp&type=Date" />
 </picture>
</a>
