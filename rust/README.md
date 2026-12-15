# GX Works2 MCP for Windows · Rust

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
- FX2N/FX2NC、FX3G/FX3GC/FX3GA/FX3GE 支持共享操作数的兼容读回。`modelVerified=false` 表示尚未在目标机型核验，不能作为下载或原生写入依据。FX5 未纳入这条解码路径。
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
- 诊断可传有符号 D 字。双字示例为 `{"snapshot":{"D0":-70000,"M20":0},"snapshot_types":{"D0":"int32"}}`，按低字在前拆分。证据只保留当前会话最近 32 条，导出时按源指纹与程序块筛选。`evictedRecords` 统计本会话累计淘汰量，重连前请导出。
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

当前开发包默认加载 `core` 档位的 20 个工具。用 `gx_workspace_status` 查看本机原生编译及模拟器能力，工程维护使用 `gx_project_read`、`gx_gxw_patch` 和 `gx_sfc_write`。兼容档位通过 `GXWORKS2_MCP_TOOL_PROFILE=legacy` 启用，提供 0.1.4 的 58 个工具，包括下文的工作区、独立预览、CSV 与界面入口。改档位后需重连 MCP。

## 核心档位的工程维护

用 `gx_project_read` 读取 GXW。Q 系列 ST 搜索支持 `query` 和 `mode="identifier"`，翻页时沿用相同条件并传入 `cursor`。工程或条件更改会返回 `stale_cursor`。

修改梯形图用 `gx_gxw_patch`，修改已有 SFC 用 `gx_sfc_write` 的 `action_edit` 或 `transition_edit`。先预览，再将 `sourceSha256` 和 `previewId` 传为 `source_sha256` 和 `preview_id`。正式保存使用同一操作、`dry_run=false` 和 `confirm=true`，指定新的梯形图 `output_path` 或 SFC `path`。

同一会话中，`gx_handover_export` 可收录当前工程版本的诊断和影响分析。记录最多保留 32 条，单条结果上限 128 KiB。导出后用 `gx_handover_verify` 同时指定交接包 `path` 和源文件 `source_path`。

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
