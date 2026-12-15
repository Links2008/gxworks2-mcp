# GX Works2 跨版本编辑器自检

## 从自检到编译

main 的 0.2.0-beta.3-dev 内置第 4 版自检与四个固定样本。已发布的 beta.2 使用原来的第 3 版独立自检包，凭据不可互换。已验证环境为 GX Works2 1.620.0.1 简体中文版。其他版本和界面语言需在各自的 Windows 环境验证。

保存并关闭 GX Works2 与 GX Simulator2，在可写的主包目录运行以下命令。

```powershell
.\gxworks2-mcp.exe compat-test
```

可传 `--report-dir DIR` 指定目录。默认在 EXE 所在目录创建报告，若因权限或只读文件系统失败，尝试使用当前工作目录。显式指定的目录不可用时直接返回错误，不静默改变输出位置。

多套安装可加 `--root "D:\MELSOFT"`，指定包含 GPPW2、DNaviZero 和 Easysocket 的已登记根目录。`--offline` 只检查样本解析和预览。`--case L`、`--case S2`、`--case S6`、`--case S6B` 用于单项复测。单测 S6B 时会先生成本机 S6 基准。单项或离线测试不能签发凭据。

| 样本 | 通过条件 |
|---|---|
| L | 替换梯形图源码，确认转换后编译流变化、解码等于预期、独立重开一致 |
| S2、S6 | 由不同编辑器进程先后编译并保存，检查源码、拓扑、注册与允许变化的数据流，核对两次编译程序段一致，独立重开 |
| S6B | 用本机 S6 编译流构造测试副本，替换指定 Block5 源码。新结果必须符合源图形与动作、转移条件，并且只有 Block5 的编译片段变化 |

固定样本的输入 SHA-256 始终核对。MAIN.res 的两段变长文本及其后 42 字节头不参与程序段哈希。源码与编译片段的比较允许可解码、同类型且等值的操作数长度差异，指令、步数、图形标记与常量类型不能改变。无法识别的格式仍拒绝。实际编译字节单独用于检查非目标块。检查时临时补齐五个检查选项，读回确认后执行，再恢复原选择。自检要求零错误、零警告和独立重开。

完整通过后在 `%LOCALAPPDATA%\GXWorks2-MCP\editor-v4` 写入绑定当前 Windows 用户和安装指纹的本地记录。请通过 `summary.editorBackendVerified` 核实凭据写入成功。`fullSuitePassed` 仅说明四项工程检查完成。重新连接 MCP 后查看 `gx_workspace_status` 的 `nativeCompile.compileBackend`。修改组件、语言、用户或安装路径后需重测。

默认 `auto` 优先选择完整匹配的简中 `direct-dll`，否则在验证通过时使用 `isolated-editor`。也可用 `GXWORKS2_COMPILE_BACKEND` 显式选用其一。自检不能授权不匹配的 DLL 调用。编译锁使用 Windows 实际本地应用数据目录，不受不同 TEMP 影响。

## 反馈

`blockDiagnostic` 使用 `header`、`block:1` 到 `block:6`、`trailer` 标记程序头、按任务排序的块序号和结束标记。`projectHeaderDiff` 只比较 .prj 三个变长字符串后的前 46 字节。流增删只记录数量，未知字段和数据流改动仍须另行核实。失败时可检查阶段、控件层级与 ID、过滤后的提示词、代码页、MAIN.res 固定头差异及程序块摘要。无法读取头或未生成输出时可能没有差异数据。不要分享 DPAPI 凭据、个人工程或授权资料。请先人工检查 JSON，再用 `feedbackUrl` 打开预填 Issue 并自行决定是否附上报告。程序不自动发送或上传。

## 构建

主程序与独立入口共用 `rust/native-host/src/compat.rs`。`rust/compat/samples` 下四份合成 GXW 来自已发布的 beta.2 自检包，编译时嵌入。可运行 `cargo run --locked --manifest-path rust/server/Cargo.toml -- compat-test --offline`。正式打包会用解压后的主程序验证内置离线样本。需要独立入口时构建 `rust/native-host/Cargo.toml` 的 `gxworks2-compat` 二进制即可，无需外置样本。
