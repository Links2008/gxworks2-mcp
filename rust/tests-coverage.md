## v1.8.1 离线回归

- `rust/author/tests/scan_semantics.rs` 复核分支、连续输出、步进汇合、原始行号、结束符、输出目标和跨区操作数。
- `rust/server/tests/review_regressions.py` 启动实际 MCP，通过 stdio 测试两种工具档位。每档均比较 24 组真值表，核对高字依赖、变址结果、物理写入、注释复测、备用点、录波置信度、Modbus 填充位、锁存复位和 SFC 模板。测试结束后重新核对全部生成工程的哈希。
- `tests/install-local.ps1` 使用临时用户目录，验证压缩包完整性、离线自检、配置备份、行内 TOML、自定义启动器、其他服务和一次性提示。覆盖 Windows PowerShell 5.1 与 PowerShell 7。
- 以上检查不包含真实设备、工艺验收和新版本的现场编译结果。

# Rust 行为回归对照

## 外部进程并发验收

- 常规测试覆盖进程标识重用、连续切换、模拟器退出后编辑器延迟关闭、专用副本重试和清理失败拒绝。
- 专项测试在独立桌面直接启动已核验的 GD2 和专用工程副本，外部启动器不参与 MCP 的编译锁。分别让原生桥先启动、编辑器先启动，以及虚拟 CPU 运行后再请求编译。按进程时间线核对仿真期间没有启动新的编译桥。
- 核对梯形图重开和 SFC 绑定回读，停止虚拟 CPU 后核对工程散列。另测短超时不生成工程、实例切换拒绝和同一进程恢复。外部程序在不可中断的厂商调用中途启动仍有竞态，不得将失败回执当作成功。

- 六块 SFC 用例核对内置 FX 的多个监视窗口全部停止，再退出模拟器。将关闭编辑器延迟 10 秒，检查通信超时弹窗和退出状态。

## 本机专项验收与打包统计

默认打包把外部样例、隔离编辑器和模拟器用例标为 ignored，避免在没有专用工程的环境误启动软件。1.8 的 40 条记录对应 36 个测试入口。模拟器父子测试各编译两种架构，两个 stdio 测试分别验证开发程序与解压程序。子进程只由对应父测试启动，并以退出码和工作区回读验收，不对缺少 owner.json 的子进程单独执行。

- 静态读取基准用原始 Q03UDV、Q06UDV 示例和十步双块 FX3U 工程。与用于构建的两步空白模板分开指定。旧 Python 读取器曾将编写年月写入头部匹配条件，新版对 Q06UDV 的两个非 ST 块保留具体的记录类型诊断。
- 在本机运行完整 compat-test 并确认四项通过后，才运行 isolated-editor 专项测试。direct-dll 测试和编辑器测试分开执行。多块样本从测试工程在 GX Works2 内新增未转换 SFC 块后另存，再用 populate_native_charts 编译到全新路径。
- 验收脚本按顺序运行原生编译与模拟器，避免多个进程同时启动 GX 组件。MCP 确认启停模拟器时持有编译锁，日常读写和录波不持有此锁。启动模拟器前确认没有正在使用的实例。分别运行 desktop 的 isolated_desktop 和 simulator 的 observe_virtual_cpu，传 --ignored --exact --test-threads=1。运行状态、输入读回、停止和关闭由父子测试共同核对。界面、解析和编译测试的成功不能替代运行态证据。

## 1.8 本地录波

- 自动化测试覆盖监视帧错位、截断、镜像不符、跨 65535 回绕、漏帧计数、过期时隙、恒定电平间的多次变化、心跳停滞、标记篡改和地址重叠。
- 本机独立程序在 M111 交替变化时递增 D301。用录波双沿计数、帧可见上升沿、D301 增量三者交叉检查。监视缓存取样间隔不能等同于仿真扫描周期。

## QnUDV 仿真验收

- 模板分别核对五种 CPU，保留 FX 八进制与 Q 十六进制差异。测试双字范围及重叠、虚拟输入限制、监听端口归属及版本证据。
- 原生验收需独立 GX Works2 和内置模拟器，核对实际型号、RUN/STOP、写后读回和输入恢复。以新旧逻辑差异验证复测失败路径。按触发前后窗口检查回放、超时及取消。物理设备、其他语言及版本不包含在此范围。

## beta.3 的兼容路径

- 内置样本输入固定。S2、S6 核对重复编译、生产读回和重开，S6B 必须只改变 Block5。夹具测试覆盖等值变长地址、错误地址、非目标块改变、元数据差异和报告敏感字段过滤。
- 检查项 12001–12005 全部读回，临时选项需恢复。旧自检记录不能启用新版本。未确认的目标版本、真实锁屏及非简中编辑器仍待实测。
- 内置虚拟 CPU 用 1.620 基准机验收。MX 分流、开关与 M8000 一致性及多语言解析以策略和字符串用例覆盖，不代表在外部安装中成功建立 COM 会话。


## 1.620 内置模拟器与编辑器异常路径

- `simulator/tests/isolated.rs` 的 `observe_virtual_cpu` 在独立桌面的临时工程内将 D8000–D8511 复制到 D100–D611。RUN 下分批对照 512 个字，另核对 D8340 的无符号双字、D8350 的有符号双字、D8510 末端双字及 D8511 高字，并通过 M33/M34 回路验证实时诊断。时钟与扫描时间会动态变化。STOP 后普通寄存器可能清零，不能用该状态的镜像推导布局。测试仅适用于版本哈希匹配的本地虚拟 CPU，样本不用于实体设备。
- `editor_real_pane_rejection` 使用重复线圈和首条 AND 触发 GX Works2 真实检查错误。结果栏只用于拒绝交付，另检查编辑器正常退出且没有目标文件。
- `editor_real_injected_lock` 注入输入桌面拒绝访问及会话锁定判断，后续使用真实独立桌面与 GX Works2。此测试不锁定用户会话，不代表真实锁屏、UAC 或远程断开环境验收。

## beta.2 的存量 SFC 维护

- 在 GX Works2 1.620.0.1 的直接编译路径，使用已有的 2、3、4、5、6 块 FX3U 样本分别替换一个动作。核对另存后独立重开、MAIN.tsk 顺序、POU 登记及 MAIN.res 各块变化。测试使用 `LD M320`、`DMOV H12345 D120`、`LD M8340`、`OUT M321` 组成的两个回路。
- `native-host/tests/multiblock.rs` 对同一个目标分别验证 IL、回路和转移条件，要求非目标块字节相同。另用 `existing_multi_block_scan_in_third_slot` 从六块样本构造扫描块在第三位、动作仅写内部标志的测试副本。源码与编译流不同步时应拒绝。该测试不验证移动原有启动逻辑或任意任务重排。
- 边界观察：只交换任务顺序和编译片段的合成样本在原生保存后未通过 MAIN.res 校验。直接移动原启动动作的合成样本也被原生检查拒绝。两个失败均未交付文件。仍需第三方样本和隔离编辑器路径验证。

## beta.1 与早期版本

beta.1 在 GX Works2 1.620.0.1 打开 FX3U/FX3UC 样本，首梯级显示 `DMOV H12345 D12`，后续 M2000、M8340、M8350 串联 M8340、M8002 和 END 分别从第 10、13、16、21、23 步开始。`native-host/tests/fx_sequence.rs` 覆盖这份 IL 的编译、检查、独立重开和两条程序流的解码。界面实显需另行核验。没有连接实体 PLC。

本清单以本次迁移开始时工作区的 48 个 `tests/test_*.py` 文件为对照。两个文件为可执行 stdio 冒烟，其余文件包含 pytest 测试或参数化场景。一个 Rust 测试可执行多组输入，下表按具体断言对应。发布流程先运行 Rust 测试，再从中文和空格目录中的解压包验证服务、编译桥、工作区操作和 HTTP 传输。

## 原生编译、保存与读回

本机使用 32 位 release Rust 助手和 GX Works2 1.620.0.1。原生集成用例需要 `GXWORKS2_LADDER_NATIVE_TEST_ROOT`、`GXWORKS2_NATIVE_BRIDGE` 及兼容的 `GXWORKS2_SFC_TEST_TEMPLATE`。设置环境后运行 `cargo test --release --manifest-path rust/native-host/Cargo.toml -- --include-ignored --skip existing_multi_block_ --skip populate_native_charts --test-threads=1`。单元/集成测试均用 Rust 执行，时序模型只覆盖示例指令和扫描周期。

发布环境额外覆盖两种实际故障条件。第一种是在独立工作目录清除安装根和 x86 CommonFiles 环境变量，本机注册表发现、编译和冷重开均通过。第二种是厂商先回收 owner 文件再移除 PID 目录：Rust 只观察已确认范围内的 PID，最多等待 750ms，持续存在的无标记目录保留并报告清理问题。原生诊断、保存及冷重开有各自独立回执。共享构建目录下的 `compile_save_reopen_over_stdio` 已用真实 stdio 复验。

Rust 0.1.4 的同一 stdio 用例在本机 FX3U 双块工程上复核动作、转移条件和已有单目标跳转的定向另存，覆盖无效目标拒绝、其余块字节比对、子对象登记核对与独立重开。源码和解压包均执行该原生用例。

核心档位通过 stdio、SSE 和 Streamable HTTP 发现 20 个工具。兼容档位继续核对 58 个原始契约。文件入口测试覆盖同一 GXW 的读回、条件诊断、影响分析、交接包源指纹核验，以及统一预览入口后的原生梯形图和 SFC 另存。

| 原基线 | Rust 测试位置 | 核实的断言与边界 |
|---|---|---|
| test_ladder_native_compile | native-host/tests/ladder.rs、workspace_write.rs；native-host/src/project_tests.rs | 拒绝未确认与已存在目标、陈旧 MAIN.res、真正的编译/检查/保存/独立进程重开、两种 MAIN 流指令读回、重复线圈及不合法首条 AND 拒交。 |
| test_native_diagnostics | native-host/src/diagnostics_tests.rs；native-host/tests/ladder.rs | MOV 后的跨步定位、错误参数或未知步宽返回 unresolved、GB18030 线圈注释偏移、真实重复线圈的两处精确 IL 编号。 |
| test_native_gxw | native-host/src/project_tests.rs；gxw/tests/public.rs | 普通/状态/定时/有符号数编码回读、中文注释、模板内容核对、扇区跨界增长和缩小、无效容器/非目标改动拒绝。旧参数化操作数交叉引用、子网络解码分别属于 author 与 gxw；当前映射仅覆盖其已列出的场景。 |
| test_native_sfc | native-host/src/sfc_tests.rs、project_tests.rs、runtime_tests.rs；native-host/tests/sfc.rs | 初始 SET 的 S 状态专用编码、六步布局及转移优先级、分支和跳转、断连拒绝、字段/非法回路/输入深度限额、确认和临时目录归属；JSON 无法表达对象自循环，Rust 测试使用超过允许深度的有限结构。 |
| test_sfc_readback_sequence | native-host/tests/native_sequence.rs | 从真实保存后的双块 SFC 解码条件与动作，覆盖顺启逆停、启动途中两个停止时刻、同扫启动/停止、按住启动、初始旧状态和重新按下、停止时重启；另测重复线圈拒交与再以已保存工程为模板。 |
| test_cpu_delivery | author/tests/workflow.rs；native-host/tests/ladder.rs | FX2N/FX3G 基本地址、已有文件保护、FX3U 最短无界面编译通路。机型别名矩阵、全部越界组合与 rungs/IL 两种输入需要分别保留验收记录。 |

## 其他模块与已发现的测试入口

此部分是迁移审计清单。映射指向现有 Rust 测试所验证的相关行为；列为待补的 Python 断言仍需逐项迁移或给出等价证据。

| 原模块 | Rust 对照入口 | 当前覆盖及待补 |
|---|---|---|
| test_toolkit、test_control_rungs、test_nested_blocks、test_fx3u_workflow | author/tests/workflow.rs、legacy_contract.rs；server/src/tools/device.rs、mc.rs | LD/AND/OR/分支、ASCII、边沿、定时器等参考工程快照；需核对逐指令非法组合、16 进制/八进制和 MC 每个固定帧。 |
| test_csv_integrity、test_verification | author/tests/workflow.rs；desktop/tests/offline.rs、isolated.rs | UTF-16 CSV 往返、操作数次序、提供的 CSV 与原生新导出来源区分。独立桌面实测 MAIN 由 1 步导入为 3 步，重新导出逐指令 3/3 一致，保存后的 MAIN.res 读回一致。陈旧导出和所有异常形状仍需逐项对照。 |
| test_prepare、test_store_integrity、test_source_integrity | author/tests/workflow.rs、legacy_contract.rs | 创建/保存/读回及失败前置；损坏元数据、丢失源码、外部并发修改、多个写入失败阶段尚需单列用例。 |
| test_workflow_tools、test_patching、test_patch_cleanup、test_mcp_edit_workflow | author/tests/workflow.rs；server/tests/stdio.rs | stdio 真实走通准备、版本补丁、过期版本拒绝、回读、32 位诊断和交接版本核验。进程竞争、回滚失败及已提交后清理故障仍待逐项迁移。 |
| test_general_capabilities、test_change_impact、test_diagnostics、test_numeric_diagnostics、test_followup_reliability | author/tests/workflow.rs、legacy_contract.rs；simulator/tests/contracts.rs | 比较器、双字、数据写入影响传播及代表性读回有对照；全部未知值、时窗、进程/子进程清理和组合逻辑矩阵需补证。 |
| test_handover、test_handover_verify | author/tests/workflow.rs、handover_integrity.rs；server/tests/stdio.rs | 工作区版本匹配、ZIP 截断和 CRC、重复或越界成员、重算摘要后的版本或证据不一致。畸形 ZIP 的体积上限在成员解压前检查。 |
| test_diff_performance | gxw/src/diff.rs；gxw/tests/st_pages.rs、public.rs | 相距较远的重复行修改、插入和删除的全局行号与分页，以及 14,641 组 ST 差异对照。旧 IL 差异性能和大程序回归仍需单独对照。 |
| test_gxw_reader、test_pou_safety | gxw/tests/public.rs | 真实模板目录、源码/编译流、导入及入口拒绝；未知编码/截断、部分覆盖绝不进位到完整等旧反例需逐条比对。 |
| test_structured_st、test_sfc_reading_feedback、test_sfc_binary | gxw/tests/st_pages.rs、public.rs；native-host/tests/sfc.rs | 实际 Q 样本、游标版本、行列、双块 SFC 绑定及新文件读回；SFC 截断、拓扑不明和读权限等反例需补齐独立用例。 |
| test_sfc、test_sequence | author/tests/workflow.rs；native-host/tests/sequence_scan.rs、native_sequence.rs | 普通梯形图与 Rust 生成的 STL 逐扫描比较，700 扫描中的六次输出变化都吻合且差异在 20ms 内；包括顺启逆停、启动途中两种停止时机、冲突请求、保持启动与提早重启。原生 SFC 另作真正保存读回。SFC 预览其余字段仍按旧断言补证。 |
| test_drilling、test_drilling_ladder、test_handling_sfc、test_handling_ladder | native-host/tests/machine_scenarios.rs 与 fixtures | 已从原例程固化输入，Rust 实际生成并读回普通梯形图 POU 及经过 GX Works2 原生编译的双块 SFC。钻孔的六步暂停与计时冻结、超时、复位、工件离站、节拍；搬运的十步闭环、B 台占位等待、遮挡、释放延时、急停、限位冲突、复位及各扫描输出互锁均通过。梯形图四串联触点与注释独立检查通过。 |
| test_finish_handling、test_handling_simulator_runner、test_verification_pipeline | desktop/tests/isolated.rs；simulator/tests/contracts.rs；package/src/main.rs | 隔离运行、模拟参数预检和包校验有相应测试；原机械手证据与 SHA 绑定、失败收尾、时序冻结及工艺全流程需专门迁移。 |
| test_fx_serial、test_serial_probe、test_ports | server/src/tools/serial.rs、device.rs、mc.rs、approval.rs；server/tests/stdio.rs | 后台固定读帧和校验，验证无响应回退、拒绝或忙时停止、无效参数不打开设备。实际 localhost 替身验证读写、启停状态读回、拒绝配置与一次性授权，两个线程不能重复消耗同一授权。真实串口和设备暂停等待现场验收。 |
| test_skill_library | server/src/tools.rs；server/tests/stdio.rs | 固定技能白名单、未知名称拒绝，独立 stdio 读取后复算 SHA-256。 |
| test_simulator、test_simulator_stdio | simulator/tests/contracts.rs、isolated.rs | 可控替身覆盖数值解码、脉冲、预检和约束。独立桌面使用实装 FX Simulator2 及 x86 Rust 进程完成启动与传输，X0 切换驱动 M32、X1 按键保持及释放读回，验证允许/禁止的时序组合及版本绑定归档。省略诊断快照时从同一虚拟实例取数，读回 STOP 状态后正常退出。默认路径无需 MX Component。 |
| test_stdio_e2e | server/tests/stdio.rs、sse.rs；native-host/tests/ladder.rs、sfc.rs | 58 个 MCP 工具发现及参数结构、stdio、SSE、Streamable HTTP。解压后的 EXE 实际完成工作区修改、原生编译与读回、Q 系列 ST 分页及回环授权。HTTP 测试包含异源请求拒绝。 |

## 原生多块与离线诊断

在 1.620 FX3U 副本上通过编辑器依次向标准双块工程的 MAIN 添加默认名称 SFC 块并保存。测试专用的 populate_native_charts 读取 GXW_EMPTY_CHARTS，要求 GXW_TEST_OUTPUT 为未占用的输出文件。它会重建所有测试块，不能用生产工程作输入。正式工具仅作已有工程定向编辑。用该样本作 GXW_MULTIBLOCK_SAMPLE，在配置原生桥后执行下列命令。

```powershell
cargo test --release --manifest-path rust/native-host/Cargo.toml --test multiblock -- --ignored --test-threads=1
```

分别验证预览约束、拒绝不存在的块、扫描块转移和跳转改接，以及末块动作和转移的编译、独立重开和其他程序流保护。未安装 GX Works2 时运行 native-host 的普通单元测试可核对混合指纹、路径选择和去标识报告。单文件诊断 EXE 可在独立目标目录使用 RUSTFLAGS=-Ctarget-feature=+crt-static 构建。交付前用 dumpbin /dependents 核验运行依赖。

## FX 跳转地址回归

SFC 原生测试须同时覆盖局部序号 0 对应非零初始状态，以及跳转实际目标在本块不存在的工程。跳转不能直接使用局部序号。首次运行正常不足以证明回跳正确。应让多个图形块同时进入工作步，保持各自输出，分批回到初始步并再次进入工作步。用物理状态号 S 和独立 M 位回读进行判断，预期不从当前解析结果自动推导。

2026-12-14 的本地 1.620 测试中，对 3、4、5、6 块以及六块动作版、条件版六组副本使用 GX Simulator2 的虚拟 X 输入。只在连续扫描块增加 X 到 M 的映射，所有图形块与对应对照文件的 POU 摘要一致。186 个检查点均通过，结果属于采样级虚拟 CPU 验证。未覆盖任意拓扑、真实生产工程或实体设备。
