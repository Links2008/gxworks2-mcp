# GX Works2 MCP · Windows x64

保持四个 EXE 在同一目录。首次使用请在解压目录运行以下命令，确认版本与 `L`、`S2`、`S6`、`S6B` 四项离线检查结果。将 `gxworks2-mcp.exe` 的绝对路径配置为 MCP 客户端的启动命令，重连后用 `gx_workspace_status` 核对实际版本和工具档位。

```powershell
.\gxworks2-mcp.exe --version
.\gxworks2-mcp.exe compat-test --offline
```

[安装指南](https://github.com/Links2008/gxworks2-mcp/blob/main/docs/install.md) · [工具和支持范围](https://github.com/Links2008/gxworks2-mcp#readme) · [English](https://github.com/Links2008/gxworks2-mcp/blob/main/README.en.md)

如果它帮你省下了查梯形图或排故的时间，欢迎到 [GitHub 项目主页](https://github.com/Links2008/gxworks2-mcp) 点一下右上角的 **⭐ Star**。谢谢你的支持！

## v1.8.1 审查提示

- `NOP` 不再切断回路。首个 `END` 后的指令不会计入复位和驱动分析。修正非法 `OUT` 操作数、缺少的预设值以及跨 D 区的数据访问后再生成工程。
- 双字比较、乘除结果和位组写入按地址范围展开。变址写入需结合 Z 寄存器的实际值复核。`coverage.latchedOutputs` 列出受控锁存输出的置位和复位条件，不能据此认定实体停机已验证。
- SFC 预览检查 `specValid`、`templateChecked` 和 `templateReady`。回放中的单帧事件可查看 `uncertaintyReasons`。仅改设备注释的差异见 `deviceCommentChanges`。

## 让一次扫描的脉冲可复查

普通录波按单调时钟定期取值，超时跳过过期时隙。Q 使用 GX 自带的后台监视缓存，同一批按正反顺序读两份，并检查常开和常闭标志。两份不一致时丢弃该帧，向同一虚拟 CPU 直接重读整批，次数见 `timing.monitorRechecks`。`baselineReady=true` 表示已有首帧，可开始施加测试输入。`timing.baselineSetupMs` 单列启动时间。请同时看 `maxSampleGapMs`、`timing.skippedSlots` 和计数模式的 `edgeCounts.sameScanPolls`。调小 `sample_ms` 不保证每帧来自一次新扫描。

1. **预览仿真副本**。对受支持的简单单 MAIN 使用 `gx_runtime_check`，传 `action=preview`、原始 `path`、新 `artifact_path`、`marker_start=D7300`、`edge_device=M111` 和 `edge_memory=M499`。可选一个规范 X、Y 或 M 位，辅助位限 M0–M499。示例占 D7300–D7310 和 M499。核对 `reserved`，包括外部使用。未使用边沿功能时仍只占 9 个 D。
2. **按授权另存**。传回同一参数和 `action=build`、`confirm=true`、`source_sha256`、`preview_id`。在隔离的 GX Simulator2 运行生成的副本，核对 CPU、RUN 与 PID。禁止下发到实体设备。
3. **布置触发**。`gx_fault_capture` 使用原始 `path`、刚生成的 `build_id`、当前 `pid`、`action=arm`、`devices=["M111"]` 和 `trigger={"device":"M111","op":"rising"}`。也可选 `falling` 或 `change`。标记与计数器由工具内部读取，勿将保留 D 区列为采样点。使用同一进程和 `job_id` 查询。
4. **读证据**。`edgeCounts.rising / falling` 为首帧至最后一帧的计数，含被环形窗口淘汰的早期帧。`timeline[].scanEdges` 是本帧新增量。`triggerEvidence=scan_counter_only` 表示计数有变化，但相邻电平未显示所选边沿。`triggerAtMs` 是观察到变化的时间。每次 MAIN 末尾检查一次，扫描内已消失的变化仍可能漏掉。不能据此还原精确时刻或脉宽。未带计数副本的普通录波只根据采样电平触发。

## 型号支持

[中英文能力矩阵与调用说明](https://github.com/Links2008/gxworks2-mcp#readme) 区分请求名、工程类型和运行证据。FX2N/FX2NC 与 FX3G 系列保留原生工程分组。Q03UDV、Q04UDV、Q06UDV、Q13UDV、Q26UDV 分别嵌入本机新建的空白工程，单独编码 Q 操作码及十六进制 X/Y。新增机型仅在已验证的直接编译后端生成编译副本。QnX 的 builtin 后端使用随附的 32 位 EZSocketPc 仿真组件，限定已核验的本机引擎、监听端口、安装及 CPU。核对参数和 MAIN 传送后，用 gx_simulator_status 读回状态。gx_simulator_inputs 需当前 pid 和确认，仅允许 X/M 位及 D 字。复测与录波详见主 README。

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

## 仿真与调试

GX Simulator2 支持下述 FX 和 Q 虚拟 CPU。先核对目标窗口、工程版本和操作授权，再从 `gx_simulator_status` 取正在运行的 `pid`。以下四个工具在 core 和 legacy 都可用。只在单独仿真副本上测试，保留原工程。用绝对路径设置 `GXWORKS2_EVIDENCE_DIR` 以保存录波和版本证据。

1. **自动复测**　`gx_retest_run` 传 `path`、`baseline_path`，可指定同名块 `program` 和 `outputs`。默认按基线生成受影响 Y 的稳态真值表。`expect_from=current` 用于检查现版是否符合其自身逻辑，无法证明改动符合工艺。先检查 `steps`、`skipped` 和 `coveredOutputs`，执行时保留预览参数，增加 `preview_id`、`pid` 和 `confirm=true`。只支持可推导的组合逻辑与部分非保持定时器，最多 6 个独立 X、64 组、60 秒等待预算。失败即停，检查 `passed`、`untestedSteps` 和 `simulation.inputsRestored`。异常中断后复核输入。虚拟 CPU 的内部状态可能已改变。
2. **触发录波**　`gx_fault_capture` 传 `action=arm`、`path`、`pid`、`devices` 和 `trigger`，例如 `{"device":"Y0","op":"falling"}`。比较触发另传 `value`。触发地址须在列表中。可设 `pre_samples`、`post_samples`、`sample_ms` 和 `timeout_ms`，默认等待 60 秒，上限 1 小时。用同一进程的 `action=status` 或 `stop` 配合 `job_id`。每进程一次只保留一项，开始新任务前取回结果。检查 `recording.windowComplete`、`maxSampleGapMs` 和 `persisted`。把 `recording` 或已归档的 `recordingId` 传给 `gx_fault_replay` 的 `recording` 或 `recording_id`。采样无法排除短脉冲。
3. **SFC 卡步**　`gx_sfc_stall` 传 `path`，可指定 `block`。提供 `snapshot` 离线分析，或提供 `pid` 和 `observe_ms` 观察虚拟 CPU。例行扫描块不作为顺控步。查看活动步、目标步以及 `transitions[].condition.unmet`。同一活动步在观察窗口的各次采样都被阻断时标记 `suspectedStall`，是否超时要核对工艺。拓扑未核验时不推断。
4. **运行版本**　`gx_runtime_check` 的 `action=preview` 需要原始 `path`、新的绝对 `artifact_path` 和 `marker_start`。适用于可完整解码且符合指令限制的 FX 或 Q 单 MAIN 梯形图。确认连续 9 个普通 D 字无内部或外部占用后，用相同参数传 `action=build`、`preview_id`、`source_sha256` 和 `confirm=true`。仿真副本在 END 前增加 8 个版本字和 1 个运行计数器，禁止下载到现场设备。把该副本加载至模拟器并 RUN。用原文件 `path`、`action=check`、`build_id` 和 `pid` 核对。复测预览及执行均传 `build_id`，即可在运行前后检查。未传时保留 `programMatchVerified=false`。标记匹配基于构建记录、文件指纹和实读数据，不能排除保留标记的在线修改。`binaryReadbackVerified=false` 表示没有逐字读回 CPU 程序。

## 维护与交接

- 回放会读取每帧的 `types`，也能读取旧归档的 `scenario.steps[step].types`。保留完整记录，核对 `focus.types`、`quality.typeChanges` 和实际采样间隔。相邻帧类型改变时跳过该点的数值差分。CSV 没有双字类型信息。
- 在 FX3U/FX3UC 上，`gx_project_xref` 从 PLC 本地视角标记读写。ADPRW 功能码 03/04 接收的寄存器标为 W，10H 发送的寄存器标为 R。仅展开长度明确且未越界的普通 D/R 范围。RS/RS2 的 `bufferScope=head_only` 表示只识别了收发首地址，需核对打包模式。[三菱数据通信手册](https://dl.mitsubishielectric.com/dl/fa/document/manual/plc_fx/jy997d16901/jy997d16901r.pdf)

两个档位均可直接传本地 GXW 的 path。新增工具不修改工程，不向 PLC、串口或模拟器发命令。

- gx_retest_plan 传 baseline_path 和当前 path。多个程序时指定同名 program。可附 io_csv。检查 cases、affectedOutputs、analysisComplete 及 currentEvidenceIds。每项均为 not_run。只分析受支持的 FX 或 Q 工程中可完整解码的选定块。用 baseline_sha256 与 source_sha256 固定前后版本。
- gx_fault_replay 传 device、expected 和采样 CSV 文本 csv，或将 gx_simulator_verify 的返回对象放到 recording。CSV 首列 atMs 或 time_ms，其余列为地址，单元格留空表示缺值。最多 4096 帧和 256 点。frame 从 0 起。max_gap_ms 是用户指定的最大采样间隔。相同时间戳不能确定先后。仿真 timeline 仅列变化，帧间隔不能用作采样间隔。
- 需要持久化时序时，另传 archive=true 和当前 source_sha256。使用绝对路径 GXWORKS2_EVIDENCE_DIR，含元数据的单条记录上限 2 MiB。重连后把 recordingId 作为 recording_id 传回。也可读取同一文件和块的已持久化 simulator_verify 归档 ID。导入记录无法证明真实设备当时的程序版本。
- gx_project_context 默认 load。首次 save 提供 source_sha256、notes、pending、watch 和可选 evidence_ids。更新时一并传入上次的 revision 和全部要保留的内容。记录按规范路径分隔，保存在 MCP 工作区的 project-context-v1 子目录，默认工作区为用户目录下的 .gxworks2-mcp，可用 GXWORKS2_MCP_HOME 指定。文件版本不同时隔离历史备注，复核后再保存。历史内容不授予操作权限。
- gx_comm_review 只检查 FX3U/FX3UC。stations 是现场站号清单，parameters 对照 D 字地址的 MOV 直接常量，serial 按 D8400 或 D8420 对照 MODBUS 格式候选值。查 entries[].findings、reviewItems 和 coverage，核对指令触发条件、动态地址与外部写入。具体设备和运行时协议另行确认。
- 规则依据见三菱 [FX3 编程手册](https://dl.mitsubishielectric.com/dl/fa/document/manual/plc_fx/jy997d16601/jy997d16601r.pdf) 和 [MODBUS 串行通信手册第 6.2、8.3 节](https://dl.mitsubishielectric.com/dl/fa/document/manual/plc_fx/jy997d26201/jy997d26201g.pdf)。

## 离线工程排查

两个档位均可直接传本地工程的绝对路径 path，四项工具均不写工程，不连接 PLC 或模拟器。工程上限 256 MiB。已有 sourceSha256 时传入 source_sha256 以固定文件版本。

1. gx_project_scan 逐块读取。检查 coverage、blocks[].issues 和 lines。可选 block 传完整块名或 ID。line 在当前 section 内从 1 起算。prefixOnly 为 true 时只保留了已识别的前缀。缺失段不参与回路求值，不可拼接、回写或据此生成工程。
2. gx_project_xref 按 device 查引用。省略地址列全部。R、W、RW、binding、lexical、unknown 分别表示读、写、读写、步状态绑定、ST 词法命中和方向不明。变址、运行中可变的范围、标签和外部写入须另查。
3. gx_project_explain 返回驱动条件、下游、步序、已有注释与草稿。io_labels 可提供地址名称映射。先核对 nameConflict 和 needsReview。草稿不自动写入。
4. gx_fault_trace 接受 FX3U/FX3UC 的 Y 或 M 目标 device，snapshot 使用按地址提供的整数采样，位值为 0 或 1。省略快照只列待查条件。max_depth 默认 6，可选 1–12。最多追踪 64 个目标。检查 trace[].writers[].unmet 的 all/any、missingDevices、stops、truncated 与 nextChecks。单次采样不能验证设备状态或程序版本。

前三项支持 start 从 0 起算和 limit 1–200。按 nextStart 继续，值为空结束。优先分析活动 POU，仅在工程无 POU 时分析编译结果。coverage.complete 只描述读取覆盖，hasIndexGaps 另列引用缺口。原生 SFC 的步骤与转移按各自片段分析，topologyVerified=false 时不可据此重建。

## 工具档位与审查结果

- 连接后用 `gx_workspace_status` 查看 serverVersion、toolProfile、toolCount、availableTools 与 executable。core 使用工程路径，legacy 使用工作区名称，切换后重连。
- `gx_safety_audit` 只检查选中程序，返回审查配置、规则版本和命中行。关键输出、互斥对需能定位到驱动。未配置的规则不参与判定。默认静态检查不构成整机验收。
- `gx_io_table_check` 的 consistent 表示严格核对，basicConsistent 保留基本核对结果。方向列存在时必须能识别。spare_devices 允许声明已登记、尚未使用的备用地址。
- `gx_baseline_drift` 会比较各驱动路径的必要条件并列出变化位置。该规则按条件树分析，未证明逻辑等价。
- 审查后再导出。导出包 auditSummary 与归档证据一致，无匹配记录或多套策略时为 not_evaluated。可通过 evidence_ids 指定证据。ok 仅表示操作成功，现场验收未评定。
- 默认仅保留会话中最近 32 条记录。设置 `GXWORKS2_EVIDENCE_DIR` 为本地专用绝对目录后，可跨会话按 archiveEvidenceId 恢复同一路径、源文件、块、CPU 和版本的记录。保管好该目录，记录可能包含工程逻辑与注释，按需清理。单条上限 2 MiB，单包展开总量上限 16 MiB。内容摘要不提供独立签名。
- 核心档 gx_simulator_verify 可传 path 和 program 关联文件与测试场景。关联不证明模拟器已经装入该文件。programMatchVerified 仍为 false。

## 历史版本说明

## 0.2.0-beta.3 · 本机兼容性验证（预发布）

已验证环境为 **GX Works2 1.620.0.1 简体中文版**。请将整个 ZIP 解压到新目录，保留所有辅助程序。主程序内置四个固定样本和第 4 版自检。使用隔离编辑器的用户请重新自检，beta.2 的凭据不能用于本版。

```powershell
.\gxworks2-mcp.exe compat-test --offline
.\gxworks2-mcp.exe compat-test
```

第一条只核对解析与预览。第二条需先退出 GX Works2 和仿真器。S2、S6 用当前安装重复编译并独立重开，S6B 以本机 S6 为基准，只允许 Block5 的编译片段发生变化。编译结果仍须与已识别源码、动作和拓扑一致。自检不写用户工程，不会自动上传报告。只有完整四项通过，并成功记录本用户本机凭据后才可使用隔离编辑器。更换安装、语言或资源后请重测。

- 直接编译需要已验证的核心 DLL、936 语言资源和简中语言配置。编译锁位于 Windows 用户的本地应用数据目录，等待时间跟随 `GXWORKS2_NATIVE_TIMEOUT_SECS`。
- 隔离编辑器执行前确认 12001–12005 五项检查，临时补选后恢复。无法确认、未知提示、校验不一致或未完成重开均阻止交付。报告只保留受限的控件信息、过滤后的提示词、代码页和固定头字段差异，请人工检查后再通过预填链接提交。
- `GXWORKS2_SIMULATOR_BACKEND=mx` 选择本地 GX Simulator2 的官方 COM 接口。需要 32 位 MX Component、登记安装、唯一 FX 虚拟 CPU、匹配面板和 M8000 读回。内置后端仍锁定已核验版本。输入仍限虚拟 X。未实测 MX 会话、其他 GX Works2 版本及其他界面语言。
- `compile_native=false` 仅供支持的 FX 单 MAIN 梯形图另存待转换副本。转换失败不会静默降级。

### 跨版本排查

- 自检可加 `--report-dir DIR` 指定报告目录。默认优先写在 EXE 旁，遇到权限不足或只读文件系统时改试当前工作目录。失败报告可包含 `blockDiagnostic`、`projectHeaderDiff` 和流增删数量。偏移从跳过三个变长字符串后的固定区开始计算。未知变更仍阻止交付。
- 1.xx 到 1.xxxx 的小版本按数字比较，只用于编辑器自检候选筛选。旧版工程未编译提示仅在可保存的隔离副本、已匹配的原厂文案和单一确认按钮条件下处理。只读重开再次出现此提示时拒绝交付。
- FX2N/FX2NC、FX3G/FX3GC/FX3GA/FX3GE 支持共享操作数的兼容读回。`modelVerified=false` 表示单条解码结果无法核实硬件，编辑须另查完整工程的 gx_gxw_capabilities。FX5 未纳入这条解码路径。
- MX 的默认 `simulator2` 配置沿用[三菱参考手册第 10.11 节](https://dl.mitsubishielectric.com/dl/fa/document/manual/plc/sh082395eng/sh082395engh.pdf#page=337)。若仅对本地 FX3U/FX3UC 仿真显式固定 CPU 和协议，可在 `GXWORKS2_SIMULATOR_BACKEND=mx` 下加 `GXWORKS2_MX_PROFILE=fx3u-explicit`。连接前写入并读回 ActCpuType=0x208 和 ActProtocolType=0x06，并复核模拟器路由。未实测 MX，不适用于其他 CPU。

## 0.2.0-beta.2 · 存量 SFC 维护（已发布预览版）

已验证环境为 **GX Works2 1.620.0.1 简体中文版**。真实锁屏、1.615、1.635、MX Component 和实体 PLC 仍待验证。仅继续使用 beta.2 的用户请用[beta.2 配套兼容性自检包](https://github.com/Links2008/gxworks2-mcp/releases/download/rust-v0.2.0-beta.2/GXWorks2-Compatibility-Test-0.2.0-beta.2-Windows-x64.zip)验证。

已登记的 FX3U/FX3UC 2–6 块工程可预览单个动作的完整替换。先用 `gx_sfc_read` 确认块名、动作号和拓扑，再用 `gx_sfc_write` 传入以下形式的参数。示例地址只适用于对应的离线测试工程。

```json
{
  "template_path": "D:/Samples/S6.gxw",
  "dry_run": true,
  "action_edit": {
    "block": "Block5.Program.pou",
    "action_number": 24,
    "il": "LD M320\nDMOV H12345 D120\nLD M8340\nOUT M321"
  }
}
```

`il` 与 `rungs` 只能提供一项。IL 只接受完整动作回路，不含 END、STL、标签或程序控制指令。行尾注释单独列在 `reviewNotes`。另存时保持编辑内容不变，提供新的 `path`，将预览返回的 `previewId` 和 `sourceSha256` 分别放入 `preview_id` 和 `source_sha256`，同时传入 `dry_run=false` 和 `confirm=true`。

预览和另存前按 MAIN.tsk 的注册顺序，用每个 POU 的图形、动作和转移重建对应的编译片段，逐块比对 MAIN.res。另存回执 `compiledBlockDiff` 列出各块前后长度和 SHA-256。无关块变化、源码与编译结果不一致、拓扑未核验以及扫描块缺失或重复都会阻止交付。已有工程必须有一个已识别的连续扫描块，不要求固定排在第二位。此功能不移动扫描块，不重排任务，不新增或删除步骤。spec 创建仍限已核验的标准双块模板。

### beta.2 兼容性变化

- 隔离编辑器在程序检查结果栏出现明确错误时拒绝交付，记录错误数并关闭检查对话框。结果栏为空或显示零错误均不能单独作为成功依据。未知模态提示阻止继续操作。
- 输入桌面访问被拒绝时，只有当前 Windows 会话明确报告锁定，才允许继续创建独立桌面。此路径不切换桌面、不解锁会话。锁定判断已做注入测试，真实锁屏及远程断开仍待实测。

- Legacy 的 `gx_sfc_write` 定向编辑请显式传 `dry_run=true` 预览，再按上面的方式另存。旧版直接调用仍走原有确认逻辑。两种档位的 `gx_build_ladder` 都声明 `compile_native`。
- `gx_device_describe` 的 X/Y 默认按 FX3U 八进制解释。Q、L 和 FX5U 按本项目对应的地址配置显式传 `cpu`。MC 连接继续使用端点配置。字内位范围按字逐个取同一位。
- `GXWORKS2_NATIVE_TIMEOUT_SECS` 取 5 至 300 秒，默认 60 秒。整个原生桥进程仍受外层总时限约束。直接编译要求 LOCALAPPDATA 与当前用户的 Windows 本地应用数据目录一致，避免原生工作区和编译桥使用不同的临时目录。
- 隔离编辑器升级到第 3 版自检记录。需要用配套工具完整重测，详见[自检说明](compat/README.md)。直接 DLL 路径的匹配条件未放宽。
- 内置模拟器在已核验的 1.620 FXSimRun2 上支持只读 D8000–D8511，实时诊断可采样这些寄存器并进行有符号双字比较。32 位读取不能跨越普通区和特殊区，也不能从 D8511 起读双字。特殊 D 的含义和变化取决于模拟器状态，不能据此判断实体轴状态。未验证本机 MX 运行时。根据[三菱 MX Component 参考手册](https://dl.mitsubishielectric.com/dl/fa/document/manual/plc/sh082395eng/sh082395engh.pdf#page=449)，FX 的 CN200 及以后用 GetDevice 接收完整 32 位值。GX Simulator2 的连接设置见该手册第 10.11 节。

## 0.2.0-beta.1 · 单 MAIN 步进梯形图

**升级必读**　alpha.4 和早期未发布的本地候选包可能把超过字范围的 32 位常量写成 16 位标记。本机曾将 K70000 显示为 K4464。即使旧版报告编译通过，也请按原始 IL 核对。新版本在已识别的旧单 MAIN 文件中以 `literalWarnings` 分别标明文件载荷和低字值，禁止直接补丁另存及导出交接。请取回原始需求或 IL 确认数值后另建新文件，不能用截断值推断原始意图。

本版在 GX Works2 1.620.0.1 界面核对了 `DMOV H12345 D12` 和扩展 M 触点步号。FX 的 X/Y 交叉引用按八进制进位。FROM、TO 及双字、脉冲形式按常量点数展开，动态点数保留为待核对项。高地址变址只列出地址范围内的静态候选项，实际地址需结合运行时索引核对。

步序分析追踪所有汇合前驱。`gx_diagnose_output` 可判断启动条件是否被阻断，正在执行的定位与脉冲、锁存、块写入需要结合历史。`gx_change_impact` 单独列出变址表达式与静态基址，无法替代运行时索引和物理接线核对。

新建 FX3U/FX3UC 顺控时，直接用 `gx_build_ladder` 传入完整 IL，无需提供双块 SFC 模板。生成的是 MAIN 梯形图，图形 SFC 仍走 `gx_sfc_write`。以下示例只用于离线预览。

```json
{
  "cpu": "FX3U",
  "dry_run": true,
  "il": "LD M8002\nSET S0\nSTL S0\nLD X0\nSET S20\nSET S40\nSTL S20\nLD X1\nSET S29\nSTL S40\nLD X2\nSET S49\nSTL S29\nSTL S49\nLD X3\nSET S60\nSTL S60\nOUT M60\nRET\nEND",
  "device_comments": {"X0":"启动请求","S29":"工位一完成","S49":"工位二完成","X3":"汇合许可","M60":"两站完成"}
}
```

1. 先复核地址、工位与转移。预览的 `sequence.joins` 列出必须同时满足的状态。上例的 S60 需要 S29、S49 与 X3 同时为真。一个 S 状态重复使用 SET 或 OUT 可能被原生检查拒绝。
2. 核对后传回相同内容，设 `dry_run=false`、`confirm=true`，提供新的 `path`。默认要求编译、检查、另存、源码与 MAIN.res 比对和重开全部成功。声明 `compile_native=false` 仅生成待转换源码。
3. `device_comments` 支持 X、Y、M、S、D、T、C、R。X/Y 用八进制。Z、V 可写入和读回，但 1.620 注释表不接受这两个系列的独立地址查询。最多 4096 条，每条最多 32 个半角或 16 个全角字符，混排按显示宽度计算。只填充已核验的空 COMMENT.qcd，已有注释表不覆盖。用 `gx_project_read` 检查 `body.deviceComments`。
4. 用 `gx_gxw_patch` 读取指令 ID，预览改动，再带上 `source_sha256`、`preview_id`、相同操作及新的 `output_path` 确认另存。旧版或手工工程如果无法无损重新编码，仍会拒绝保存。

支持 K4M0 位组及 D100Z0 变址等已核验形式。定位与传送指令的编译检查只验证工程格式，无法确定实际脉冲方向、硬件配置、限位或回原点结果。示例不能直接用于设备，ZRST 清步不承担急停功能。

## 预览版 0.2.0-alpha.4

先运行配套兼容性测试包中的 `gxworks2-compat.exe`，在同一 Windows 用户下用 `gx_workspace_status` 检查 `nativeCompile.compileBackend`。默认 `auto` 优先使用已核验的 `direct-dll`。其他通过全部四项测试的安装可以使用 `isolated-editor` 生成梯形图、另存补丁、从双块模板生成 SFC 或定向编辑已有 SFC。源工程与输出路径需分开。原生组件不匹配且自检未通过时仍可离线预览。

通过服务环境变量 `GXWORKS2_COMPILE_BACKEND` 显式选择 `direct-dll` 或 `isolated-editor`。编辑器操作可与已有 GD2 窗口共存，开始时须退出仿真器。安装根目录和 GPPW2 子目录均可用于 `GXWORKS2_INSTALL_ROOT`。编辑器另存限可编辑、Project.gd2 为空的受支持工程。编译结果以源文件比对、MAIN.res 校验及重开回执为准。1.615 与 1.635 尚待对应安装实测。[反馈兼容性问题](https://github.com/Links2008/gxworks2-mcp/issues/new)

升级后须重新执行完整自检。记录由 Windows 当前用户保护，绑定安装目录、组件指纹、样本哈希和四项回执，仅用于兼容性判断。同一账户下能运行任意代码的程序仍可能干预本地记录。隔离编译期间请勿在其他 GX Works2 窗口修改全局转换选项。原生桥等待时间默认为 60 秒，可通过 `GXWORKS2_NATIVE_TIMEOUT_SECS` 设置为 5 至 300 秒。

新建双块图形先转换已修改源码，再执行全部程序编译。定向修改保留单块转换，最终均对照独立生成的 MAIN.res 程序内容并重开核验。临时项目保留原工程名，遇到保留名、非法字符或过长路径时拒绝另存。

仿真与编辑器分别核验。MX Component 只切换数据访问方式，编辑器四项自检不能证明仿真引擎兼容。

### 读回、诊断与验收

- 多块混合工程按返回的清单指定完整的 `program`。对完整解码的 FX3U SFC 块，诊断只解释活动步和本块动作。影响分析另报 `transitionChanges`，跨块行为需人工复核。交接包的 `程序.il` 只用于阅读，原图步骤与转移在 `程序信息.json` 的 `sourceGxw.sfc` 中。
- 诊断可传有符号 D 字。双字示例为 `{"snapshot":{"D0":-70000,"M20":0},"snapshot_types":{"D0":"int32"}}`，按低字在前拆分。默认在内存保留当前会话最近 32 条，导出时按源指纹与程序块筛选。`evictedRecords` 统计本会话累计淘汰量，未配置持久化时请在重连前导出。
- Core 响应通过 `content[0].text` 返回一份 JSON，legacy 保留原有响应契约。HTTP POST 上限为 16 MiB。
- 可从 `gx_workspace_status.mcAddressing` 检查配置。端点配置格式错误时拒绝按地址读写。仅在确认端点型号后设置 `GXWORKS2_MC_FX3U_ENDPOINTS`，值为逗号分隔的完整 URI，例如 `tcp://127.0.0.1:5556`。匹配的端点按 FX 八进制解释 X/Y，运行状态回读 M8000，授权内容也需包含 `"cpu":"FX3U"`。此设置不授予写权限。未匹配时仅报告 SM0 原值，状态为 `unknown`。

## 既有版本说明 0.2.0-alpha.3

1.635 和 1.615 新增隔离编辑器测试配置。先下载 [GX Works2 兼容性测试包](https://github.com/Links2008/gxworks2-mcp/releases/download/rust-v0.2.0-alpha.3/GXWorks2-Compatibility-Test-1.635-1.615-Windows-x64.zip)，解压后运行 gxworks2-compat.exe。程序在本地注册安装、编辑器版本、组件架构和离线菜单核对通过后，仅处理哈希固定的合成样本。支持简体中文及英文菜单识别。其他版本或菜单未匹配时保留离线检查。报告中的 fullSuitePassed 仅针对四个样本，不能用于激活原生 DLL 接口。

核心工具 gx_build_ladder 可显式指定 compile_native=false，将普通 FX3U 单 MAIN 梯形图作为待转换的 GXW 源码副本另存。此时 requiresCompile=true，compiledReadback=false。请在目标 GX Works2 内完成转换、程序检查与保存。未指定该参数时仍要求原生编译，失败不会自动改成只写源码。gx_workspace_status 区分 editorTestEligible 与 nativeCompile.ready。1.620 是目前唯一完成原生桥验证的版本。

## 既有版本说明 0.2.0-alpha.3-local.2

本版修正了 FX SFC 中跳转使用局部步序号的问题。常规后继引用与跳转目标的编号含义不同。读取时把跳转的实际 S 号解析为本块步骤，生成和改接时按 S 号编码。无法在本块唯一解析的跳转会标记为拓扑未核验，并阻止定向另存。旧的预览标识需要重新生成。

请停用 local.1 的多块测试样本。旧样本中第二个及后续图形块会回跳 S0。以前生成过跳转或改接过目标的工程，请按工艺核对每个实际目标 S 号。本工具不能仅凭文件推断原设计意图，不自动重写存量文件。

- 现有 FX3U SFC 工程按 MAIN.tsk 顺序逐块读取。原生定向另存已在 GX Works2 1.620.0.1 的 2–6 块样本验证，第二块为连续扫描块。使用核心档位的 gx_sfc_write 先预览，再沿用 source_sha256、preview_id、完整修改参数并传入 confirm=true、dry_run=false 和新 path。单次仅支持一个已有动作或转移条件。跳转改接和 spec 生成仍限已验证双块。多块模板创建、任意增删及跨块跳转尚未开放。
- 用 gx_gxw_capabilities 传 path 和 native_sfc_preflight=true。canEdit 对应定向另存，canGenerate 对应双块模板生成。多块工程的 template.ready=false 可与 existing.ready=true 并存。taskIndex 从零开始。
- 双击 gxworks2-diagnose.exe 将在同目录写入脱敏 JSON，或把工程副本拖到 EXE 上附加匿名块计数和拓扑状态。可用 --root 指定安装根目录，--stdout 输出 JSON，--output 指定尚不存在的 JSON 文件。诊断不启动 GX Works2，不写工程，不上传数据。ready 表示组件组匹配，不证明具体工程已编译。
- 1.615、1.635 已提供受控样本的编辑器验证，尚未开放常规工程的直接 DLL 编译。未知组件组合仍允许离线读取。多套安装请指定 GXWORKS2_INSTALL_ROOT。不要替换 DLL 或关闭校验。

## 运行

将 ZIP 完整解压到一个目录。MCP 客户端使用 stdio 启动 `gxworks2-mcp.exe`，参数留空。请将配置中的路径换成实际位置。

```json
{
  "mcpServers": {
    "gxworks2": {
      "command": "D:/Apps/GXWorks2-MCP/gxworks2-mcp.exe",
      "args": [],
      "env": {"GXWORKS2_MCP_HOME": "D:/PLC/mcp-workspace"}
    }
  }
}
```

服务为 Windows x64 Rust 程序，原生编译桥和模拟器工作进程是同目录的 x86 Rust 程序。程序文件已嵌入默认 FX3U 梯形图模板和技能文本。原生编译需要本机已安装的匹配版本 GX Works2（实测 1.620.0.1）。可通过 `GXWORKS2_INSTALL_ROOT` 指定包含 Easysocket 的安装根目录。三个 EXE 使用对应架构的 Microsoft Visual C++ v14 运行库，运行环境无需安装 Python 或 Cargo。

默认传输为 stdio。旧版 SSE 客户端可设置 `GXWORKS2_MCP_TRANSPORT=sse`，连接 `http://127.0.0.1:8931/sse`。Streamable HTTP 使用 `GXWORKS2_MCP_TRANSPORT=streamable-http` 和 `http://127.0.0.1:8000/mcp`。两种 HTTP 模式均限本机，端口可通过 `GXWORKS2_MCP_PORT` 配置。

当前开发包默认加载 `core` 档位的 35 个工具。用 `gx_workspace_status` 查看本机原生编译及模拟器能力，工程维护使用 `gx_project_read`、`gx_gxw_patch` 和 `gx_sfc_write`。兼容档位通过 `GXWORKS2_MCP_TOOL_PROFILE=legacy` 启用，提供 73 个工具，包括下文的工作区、独立预览、CSV 与界面入口。改档位后需重连 MCP。

## 核心档位的工程维护

用 `gx_project_read` 读取 GXW。Q 系列 ST 搜索支持 `query` 和 `mode="identifier"`，翻页时沿用相同条件并传入 `cursor`。工程或条件更改会返回 `stale_cursor`。

修改梯形图用 `gx_gxw_patch`，修改已有 SFC 用 `gx_sfc_write` 的 `action_edit` 或 `transition_edit`。先预览，再将 `sourceSha256` 和 `previewId` 传为 `source_sha256` 和 `preview_id`。正式保存使用同一操作、`dry_run=false` 和 `confirm=true`，指定新的梯形图 `output_path` 或 SFC `path`。

同一会话中，`gx_handover_export` 可收录当前工程版本的诊断和影响分析。单次最多选择 32 条，每条序列化记录上限 2 MiB。导出后用 `gx_handover_verify` 同时指定交接包 `path` 和源文件 `source_path`。

## 兼容档位的工程与通信

- 用 `gx_gxw_capabilities` 查看支持的 CPU 和格式，传 `path` 检查实际工程的可读块、访问限制和可用操作。
- 为现有 `.gxw` 传入 `native_sfc_preflight=true` 可检查原生 SFC 模板和安装库的指纹。预检分别显示模板的缺块、多余块或扫描块不匹配，以及 GX Works2 1.620.0.1 所需原生库的匹配结果。
- 修改已有 FX3U/FX3UC 单 MAIN 简单梯形图时，先用 `gx_gxw_patch_preview` 读指令 ID，再带 `operations` 审阅差异。确认差异后，把同一组操作、`sourceSha256` 和 `previewId` 传给 `gx_gxw_patch_save`，以 `source_sha256` 和 `preview_id` 传入标识，并指定 `confirm=true` 和新的 `output_path`。源工程换版后需重新预览。
- Q03UDV/Q06UDV 的 ST 正文、标识符和行级比较使用 `gx_gxw_st_read`、`gx_gxw_st_compare`。连续取页沿用相同参数，回传 `nextCursor`。
- FX3U/FX3UC 梯形图用 `gx_build_ladder(dry_run=true)` 预览回路并检查源码编码。用 `start`、`limit` 查看后续回路，最长串联触点数用于定位拥挤回路。提交同一份 `il` 或 `rungs`、新的 `path` 和 `confirm=true` 可原生编译、检查并独立重开。FX2N、FX3G 的校验及 CSV 交付使用 `gx_program_prepare`。
- 原生 SFC 先把 `spec` 交给 `gx_sfc_preview`，查看 Mermaid 流程图、每步动作、转移顺序和跳转。确认后把同一份 `spec` 交给 `gx_sfc_write`，指定兼容模板和新的 `path`。动作说明保存在预览的 `actionNotes` 和保存回执的 `reviewNotes`，供审阅与交接使用。
- 修改兼容的 FX3U/FX3UC SFC 工程时，`gx_sfc_write` 的 `action_edit` 可以替换一个已有动作的回路。按 `gx_sfc_read` 的结果填写完整 `block`、`action_number` 和替换用 `rungs`。目标动作须有独立的原生子对象。GX Works2 1.620.0.1 编译整个工程后，工具核对动作登记、SFC 图形、其余动作与转移条件及所有非目标程序块，再独立重开另存的副本。
- 修改已有 SFC 转移条件时，使用 `gx_sfc_write` 的 `transition_edit`。从 `gx_sfc_read` 获取完整的 `block` 和 `transitions` 中的 `transition` 编号，并以 `transition_number` 传入，`when` 填完整的新条件。原生编译另存后核对图形、连接、动作和其他转移条件。连续扫描块可以使用 `action_edit`。
- 修改已有单目标跳转时，从 `gx_sfc_read` 获取转移编号，并用 `transition_edit.to` 填同块已登记的目标状态，如 `S20`。只填 `to` 会沿用原条件。也可同时填写 `when`，将目标和条件一起编译另存。
- `gx_sfc_read` 分别报告 SFC 拓扑与源码读回状态。遇到有完整帧但无法识别的动作或条件时，仍返回可核对的拓扑，`bodyRead` 记录部分指令、停止偏移、原因和原始动作或条件的 SHA-256。停止偏移以该动作或条件正文为起点。
- 同一 SFC 动作绑定多个子段时，`bodyRead.fragments` 分别显示各子段的状态、偏移和可读指令。`partialIl` 只包含第一个解码缺口之前的连续指令。
- `plc_probe_serial` 默认后台独占用户指定的 COM 口，只读探测；`connected` 取决于实际设备响应。
- MC 网络通信使用 `GXWORKS2_PLC_ALLOWLIST`，由操作员设置允许的精确协议、单播 IPv4 和端口。实体写入或远程控制需要 `confirm=true`、`allow_write=true` 和由操作员在服务外创建的一次性 JSON 授权。授权内容须与 `approvalRequest` 中的工具、目标及参数完全匹配。通过 `GXWORKS2_PLC_APPROVAL_FILE` 指定授权文件的绝对路径。授权在连接前消耗，远程启停另需设置 `GXWORKS2_PLC_REMOTE_CONTROL=1`。
- GX Simulator2 的设备接口使用同目录的模拟器工作进程。默认通路已在 GX Works2 1.620W 随附的 FX 引擎上验证，可在未安装 MX Component 的环境进行虚拟输入、设备读回与批量验收。设置 `GXWORKS2_SIMULATOR_BACKEND=mx` 可使用已安装的三菱 MX Component 模拟器接口。

## 从源码测试与打包

使用 Rust stable、Visual Studio MSVC x64/x86 编译工具及 Windows SDK。安装目标并在仓库根目录执行以下命令。ZIP 路径须位于已有目录且尚未存在。

```powershell
rustup target add x86_64-pc-windows-msvc i686-pc-windows-msvc
cargo run --release --locked --manifest-path rust/package/Cargo.toml -- release D:/Builds/gxworks2-mcp.zip
```

打包器从各 crate 的锁文件构建，运行 Rust 测试，核对四个 EXE 的 PE 架构和 ZIP 条目数据。通过解压目录的独立进程验收后发布 ZIP，附带项目与依赖许可证资料。

使用 `GXWORKS2_LADDER_NATIVE_TEST_ROOT`、`GXWORKS2_SFC_TEST_TEMPLATE`、`GXW_REAL_Q_DIR` 和 `GXW_SFC_SAMPLE` 指定本机真实工程验收环境。填入厂商 `GD2.exe` 路径到 `GXW_UI_TEST_EXE` 和 `GXW_SIM_TEST_EXE` 可分别执行隔离桌面和虚拟 CPU 验收，两项测试使用自建工程与独立桌面。原有测试场景的迁移对照见 ZIP 内的 `TEST-COVERAGE.md`。
