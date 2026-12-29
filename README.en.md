# GX Works2 MCP

[![Rust Offline CI](https://github.com/Links2008/gxworks2-mcp/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Links2008/gxworks2-mcp/actions/workflows/ci.yml)
[![Windows x64](https://img.shields.io/badge/Windows-x64-0078D4)](https://github.com/Links2008/gxworks2-mcp/releases)
[![MIT License](https://img.shields.io/badge/license-MIT-475569)](LICENSE)
[![GitHub Stars](https://img.shields.io/github/stars/Links2008/gxworks2-mcp?style=social)](https://github.com/Links2008/gxworks2-mcp)

[简体中文](README.md) · **English** · [Public releases](https://github.com/Links2008/gxworks2-mcp/releases) · [Runtime notes (Chinese)](rust/README.md)

Use an MCP client to read Mitsubishi GX Works2 projects, explain output conditions, compare revisions, and save approved edits to a separate project.

A search may find `Y1` in both revisions even when a new parallel branch bypasses that contact. Baseline review shows the affected output, the conditions in each revision and the source lines.

**[Windows x64 download](https://github.com/Links2008/gxworks2-mcp/releases/latest) · [Installation and upgrades](docs/install.md) · [Changelog](CHANGELOG.md) · [v1.8.1 source](https://github.com/Links2008/gxworks2-mcp/tree/v1.8.1)**

If this saved you time reviewing ladder logic or finding a fault, please consider clicking **⭐ Star** on [GitHub](https://github.com/Links2008/gxworks2-mcp). Thank you!

## What changed in v1.8.1

- **Ladder logic.** `NOP` preserves conditions. Instructions after the first `END` no longer count as drivers or resets. FX3U/FX3UC IL and structured rungs share `OUT` target and preset checks.
- **Affected devices.** Double-word comparisons include the high word. Indexed products and quotients include all result words. Baseline review identifies output bits written by pulses, comparison results and grouped transfers. Device comment edits alone create a review item.
- **Evidence.** Audit reports separate latch and reset conditions. Sparse recordings mark uncertain events. SFC previews separate spec validity from template readiness. Patch previews reject stale source digests.
- **Upgrades.** The installer parses Codex TOML tables, inline tables and dotted keys. It changes only a direct launcher command and preserves custom launchers.

> This guide covers `1.8.1`. Check the connected version and tool list first. Existing clients may still run an earlier server.

## Instructions for AI agents

1. **Identify the server.** Initialize MCP, request `tools/list`, then call `gx_workspace_status`. Record the version, profile and available backends. For older builds, read `serverInfo.version` from the initialization response.
2. **Identify the target.** Use the supplied file, CPU, block and task. Call `gx_gxw_capabilities` with an absolute `path`. Select the exact block name from `programs`. Ask if multiple candidates remain. File analysis does not require a physical PLC connection.
3. **Start read-only.** Report evidence, unresolved scope and proposed changes. Separate original comments from inferred meanings. Never invent missing signal values. If `literalWarnings` appears, pause generation and handover until the original instruction list (IL) has been checked.
4. **Stay within authorization.** Stop after analysis for read-only requests. Preview writes and save approved edits to a new path. Simulator inputs, physical communication, device writes and run/stop operations each need explicit authorization. A review request grants none of these.
5. **Report evidence.** Give the file, block, version or digest, relevant instruction locations and recommended retests. Report static checks, native compilation, independent reopen, virtual CPU tests and site acceptance separately. Label untested stages “unverified”.

| Profile | Entry points | Inputs |
| --- | --- | --- |
| `core` · 39 tools by default | `gx_project_read`, `gx_gxw_patch` | Most tools use a `.gxw` file `path`. The examples below use this profile |
| `legacy` · 77 tools | `gx_gxw_st_read`, `gx_sfc_read`, `gx_gxw_patch_preview` / `gx_gxw_patch_save` | Workspace audits use `name`. File tools use `path`. Read each `inputSchema` |

If the client lists 58 tools and lacks `gx_safety_audit`, check the configured executable and version. Never fabricate results for missing tools. The server also reports `executable`, `toolProfile`, `toolCount` and `availableTools`.

**Investigating an existing project in legacy mode.** List blocks with `gx_gxw_inventory`, then read decoded blocks and comments with `gx_gxw_open`. Omit `import_into` for read-only inspection. In a named workspace, use `gx_where_used` for references, `gx_trace_device` for upstream dependencies and `gx_device_usage` for address usage. A file path cannot serve as a workspace name.

Suppose `M20` drives `Y0` in workspace `LineA`, and `M20` requires both `M10` and `X1`. Call `gx_trace_device` with `{"name":"LineA","device":"Y0","max_depth":4}`. Follow `writes[].expands` and check each level against the incident snapshot. Mark each `boundary` as the end of a trace. Dependencies alone cannot identify which signal changed at the time of the fault.

## First calls without editing a project

Each JSON block is the `params` object for one MCP `tools/call` request. The first call needs no file. The second previews two series contacts driving internal relay M20 on an FX3U. Inspect the instructions and diagnostics. No project file should be created.

```json
{"name":"gx_workspace_status","arguments":{}}
```

```json
{"name":"gx_build_ladder","arguments":{"cpu":"FX3U","dry_run":true,"rungs":[{"out":"M20","logic":{"and":["X0","X1"]}}]}}
```

If you have the source tree, substitute the absolute path to the [empty FX3U fixture](src/gxworks2_mcp/data/fx3u-ladder.gxw). Inspect capabilities before reading. Expect `body.il` to be `END` and both calls to return the same `sourceSha256`.

```json
{"name":"gx_gxw_capabilities","arguments":{"path":"C:/PLC/fx3u-ladder.gxw"}}
```

```json
{"name":"gx_project_read","arguments":{"path":"C:/PLC/fx3u-ladder.gxw","program":"MAIN.Program.pou"}}
```

## Taking over an undocumented project

Suppose a line uses `X0 → M10`, `M10 AND X1 → M20` and `M20 → Y0`. Substitute the actual path, verified labels and values sampled at the same time. Both profiles accept these file tools directly.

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

1. Inspect `coverage` and `blocks[].issues`. An unknown instruction preserves the verified prefix, other independently framed networks and other blocks. Cite `blockId`, `section` and the one-based `line` within the section. Never splice across gaps or write recovered fragments back.
2. Inspect `references`. Expect one write and one read of M20. `implicit` marks expanded operands, `binding` a step association and `lexical` an ST token match. Check `coverage.hasIndexGaps` and `indexWarnings`. Zero hits cannot prove an address is free.
3. Read `devices[].conditions` and `drives`. Keep `existingComment` separate from `providedLabel`, `nameConflict` and `draft`. A `logic_only` draft describes program relationships. Confirm equipment functions against drawings. No comments are written.
4. Inspect `trace` and `candidates`. Here `Y0 → M20 → X1` leads to X1 sampled at 0. Preserve `all` and `any` groups in `writers[].unmet`. Collect `missingDevices` and report `stops` or `truncated`. This offline trace targets inactive Y/M bits on FX3U/FX3UC. Omitting `snapshot` identifies what to sample without contacting a simulator or PLC.

The first three calls page with `start`, `limit` (1–200) and `nextStart`. For subsequent calls, pass the initial `sourceSha256` as `source_sha256`. All four tools inspect active POUs and only use compiled programs when no POU exists. Review runtime, wiring and mechanical issues separately.

## Retesting, replay and handover

Both profiles accept the same inputs. These examples use LineA from the previous section, Before with the same block name and a separate FX3U communications project called Comm. None of these tools modifies a GXW file or contacts equipment.

**What should I retest?** For multiple blocks, select a matching `program`. Inspect `cases` for priority, locations, steps and expected results. Every case starts as `not_run`. Check `analysisComplete`, `affectedOutputs` and `ioCheck`. Select one fully decoded block in a supported FX or Q project. Keep `baseline_sha256`, `source_sha256` and the point list fixed when paging. Use `currentEvidenceIds` for the current file.

```json
{"name":"gx_retest_plan","arguments":{"path":"C:/PLC/LineA.gxw","baseline_path":"C:/PLC/Before.gxw","io_csv":"device,direction\nX0,input\nX1,input\nY0,output"}}
```

**When was the deviation first observed?** In this example Y0 first differs from the expected value at 10 ms. Inspect `focus.diagnosis` or select a zero-based `frame`. CSV input starts with `atMs` or `time_ms`. Use nondecreasing timestamps, up to 4,096 frames and 256 points. Empty cells are unknown. Check `quality` for ties, missing values, large gaps and truncation. A single-frame event cannot establish pulse width or cause.

```json
{"name":"gx_fault_replay","arguments":{"path":"C:/PLC/LineA.gxw","device":"Y0","expected":1,"max_gap_ms":20,"csv":"atMs,M8000,Y0,M20,M10,X1,X0\n0,1,1,1,1,1,1\n10,1,0,0,1,0,1\n20,1,1,1,1,1,1"}}
```

Alternatively supply an existing `gx_simulator_verify` result as `recording`. Its timeline only contains changes. With an absolute `GXWORKS2_EVIDENCE_DIR`, add `archive=true` and the current `source_sha256` to save a recording. Each receipt including metadata can be at most 2 MiB. After reconnecting, pass the returned `recordingId` or a persistent simulation receipt for the same project block as `recording_id`. Choose one source per call.

Replay reads each frame’s `types` or the legacy `scenario.steps[step].types`. Keep the full record. Check `focus.types`, `quality.typeChanges` and the observed sample gap. Replay skips numerical differences across a type change. CSV has no double-word type information.

**How do I resume later?** Load first. On `not_found`, save with `action=save` and pass the returned `sourceSha256` as `source_sha256`. Include `notes`, a string array `pending`, a device array `watch` and optional `evidence_ids`. Updates require the previous `revision` and all fields to retain. Checkpoints live under `project-context-v1` in the MCP workspace. Load with the same path in a new session. Recheck the file on `source_changed`. An `evidenceWarning` indicates incomplete evidence verification. Historical notes grant no authorization.

```json
{"name":"gx_project_context","arguments":{"path":"C:/PLC/LineA.gxw","action":"load"}}
```

**Do communication settings match the specification?** Inspect `entries[].detail`, `entries[].findings`, `reviewItems` and `coverage`. The FX3U/FX3UC review covers module buffers, serial transfers, inverter instructions and common ADPRW requests. Compare the station list, literal MOV assignments to D registers and MODBUS serial settings. Verify execution conditions, dynamic addresses, protocol, engineering units and device responses separately. The rules refer to Mitsubishi’s [FX3 programming manual](https://dl.mitsubishielectric.com/dl/fa/document/manual/plc_fx/jy997d16601/jy997d16601r.pdf) and [MODBUS serial communication manual, sections 6.2 and 8.3](https://dl.mitsubishielectric.com/dl/fa/document/manual/plc_fx/jy997d26201/jy997d26201g.pdf).

```json
{"name":"gx_comm_review","arguments":{"path":"C:/PLC/Comm.gxw","stations":[1,2],"parameters":{"D8409":1000},"serial":{"D8400":{"baud":9600,"dataBits":8,"parity":"even","stopBits":1,"interface":"RS485"}}}}
```

On FX3U/FX3UC, `gx_project_xref` reports access from the PLC side. ADPRW function 03/04 writes local registers (W) and 10H reads them (R). Only fixed, in-range ordinary D/R spans expand. For RS/RS2, `bufferScope=head_only` identifies the send or receive head. Verify the packing mode separately. [Mitsubishi data communication manual](https://dl.mitsubishielectric.com/dl/fa/document/manual/plc_fx/jy997d16901/jy997d16901r.pdf)

## Simulation and diagnostics

**Other GX processes**　Native builds check the editor, GX Simulator2 and other bridges. While GX starts, exits or simulates, the build waits without holding the compiler lock so a simulator stop can proceed. When the simulator exits and the editor remains, the guard allows up to 15 seconds for editor shutdown. If the editor exits sooner, a 3-second stability check replaces the remaining delay. The wait uses `GXWORKS2_NATIVE_TIMEOUT_SECS` (default 60 seconds). On `gx_runtime_busy`, recheck the project and virtual CPU. Never dismiss a dialog or close another instance automatically. Once the conflict clears, preview again and stay within the original authorization. Eligible interrupted builds can retry once in a fresh copy if no partial output exists. Check `nativeProjectCompile.externalGxWaitMs` and `editorStartupRecovery` for waiting and recovery details. The MCP cannot prevent external programs from starting during a vendor call.

Use a dedicated GX Simulator2 copy for a supported FX or Q CPU. Check authorization, editor window, file and RUN state before using the virtual CPU's `pid` from `gx_simulator_status`. All four tools work in core and legacy. Set `GXWORKS2_EVIDENCE_DIR` to an absolute local directory for recordings and build receipts.

1. **Run regression vectors.** Call `gx_retest_run` with `path`, `baseline_path`, optional `program` and `outputs`. The baseline supplies steady-state expectations for affected Y outputs. Use `expect_from=current` to test consistency with current logic only. Review `steps`, `skipped` and `coveredOutputs`. Repeat with `preview_id`, `pid` and `confirm=true`. The generator covers modeled combinational circuits and selected non-retentive timers, with at most 6 independent X inputs, 64 vectors and 60 seconds of wait budget. Check `passed`, `untestedSteps` and `simulation.inputsRestored`. Execution stops at the first failure. Recheck inputs after an interruption. Internal CPU state may change.
2. **Record a trigger.** Use `gx_fault_capture` with `action=arm`, `path`, `pid`, `devices` and a trigger such as `{"device":"Y0","op":"falling"}`. Include the trigger point in the device list. For comparisons supply `value`. Configure `pre_samples`, `post_samples`, `sample_ms` and `timeout_ms` as needed. The default trigger wait is 60 seconds and the maximum is one hour. Use `action=status` or `stop` with `job_id` in the same MCP process. Retrieve the previous result before arming again. Inspect `recording.windowComplete`, `maxSampleGapMs` and `persisted`. Pass `recording` or the saved `recordingId` to `gx_fault_replay` as `recording` or `recording_id`. Short pulses may be missed.
3. **Inspect a waiting step.** Call `gx_sfc_stall` with `path`, optional `block` and either a supplied `snapshot` or a virtual `pid` with `observe_ms`. Inspect active steps, targets and `transitions[].condition.unmet`. A continuously blocked step across the observed samples gets `suspectedStall`. Check permitted dwell time independently. Scan blocks are excluded. Unverified topology is rejected.
4. **Check a running build.** Call `gx_runtime_check` with `action=preview`, original `path`, new absolute `artifact_path` and `marker_start`. Use a fully decoded single-MAIN FX or Q ladder project within the supported instruction set. Reserve nine ordinary D words, including external use. Repeat with `action=build`, `preview_id`, `source_sha256` and `confirm=true`. The simulator copy adds eight marker words and a counter before END. Never download this copy to equipment. Load it in GX Simulator2 and switch to RUN. Pass original `path`, `action=check`, `build_id` and `pid`. Supply `build_id` in both regression preview and execution to check before and after the run. Otherwise `programMatchVerified` stays false. The receipt, file hashes and live marker cannot rule out online edits preserving the marker. `binaryReadbackVerified=false` means no byte-by-byte CPU program readback.

## How agents should interpret results

1. **Data flow and communication.** In `gx_dataflow`, `external_send` points to an external endpoint. `external_receive` points back to the program. For example, follow D240 to a TO module and buffer. RS/RS2 track buffer heads only. Transmitted bytes do not directly determine the receive buffer. Read `location.condition` and `location.contacts` for negation and edges. Check each site in `multipleWriters` for the block, line and condition. Writers may be mutually exclusive. List order does not establish execution order.
2. **Sampling gaps.** Both `gx_fault_replay` and `gx_timing_chart` return `quality`. Explicit `max_gap_ms` takes priority. Otherwise the threshold is 1.5 times the recorded period or the median of at least three positive deltas. If at least seven positive deltas have a median over 10% slower than requested and two thirds fall within 25% of the median, use that observed cadence to find local gaps. Report sustained slowdown and the count of intervals exceeding 1.5 times the requested period separately. Check `thresholdSource`, `gapAssessment` and `gapWindows` (first 64). Jump to the ends of each highlighted gap. Event-only data, sparse samples or an unknown cadence cannot establish continuity. Use an explicit threshold for irregular sampling.
3. **Retries.** `gx_comm_diagnose` retains outstanding requests after timeout in the same capture. Check `possibleRetryOf`, `ambiguousResponses` and `findings`. If station, function and payload cannot distinguish two requests, `ambiguous_response` lists up to 16 candidates and excludes that response from the normal count. Disputed requests stay open through the end of the capture, so later compatible replies may also remain ambiguous.
4. **Acceptance status change.** For `gx_retest_run`, `ok` only describes the tool call. `testedVectorsPassed` describes the generated cases. `programMatchVerified` reports marker checks before and after execution. Supply `build_id` in preview and execution for version checks. A stable source, full requested output coverage, all vectors passing and both marker checks are required for `passed=true` and `status=simulation_passed`. This replaces the old success status `passed`. Passing all cases without a marker returns `version_unconfirmed` and `passed=false`. Incomplete coverage returns `partial`, and failing vectors return `failed`. Process acceptance remains separate as `processAcceptance=not_evaluated`.

## Comments, waveforms, data flow and communication

These tools are available in both core and legacy. Read `gx_workspace_status` and the connected schemas first. Set `path` to a local GXW file. Carry `sourceSha256` into the next request as `source_sha256`. Repeat the analysis if the file changes.

| Engineering question | Agent workflow | What to report |
| --- | --- | --- |
| How can I add comments to an existing project? | Call `gx_comment_batch` with a new absolute `output_path` and optional `io_labels` or `io_csv` with `device,comment` or `地址,注释` columns. Select up to 200 addresses per batch with `devices`. Review `changes`, `unusedDevices` and `additions`. | Requires a fully readable FX3U/FX3UC single MAIN ladder and a standard comment table that round-trips losslessly. Existing names stay intact. Logic drafts default to review only. To include them, preview again with `include_inferred=true`. After review, repeat the same arguments with `confirm=true`, `preview_id` and `source_sha256`. Check `readbackVerified` on the new copy. |
| When did an output deviate? | Call `gx_timing_chart` with `device`, `expected` and one of `csv`, `recording` or `recording_id`. Optionally set `devices` and `max_gap_ms`. Read `quality` and `firstObservedMismatch`. Add a new absolute HTML `output_path` and `confirm=true` to export. | Compare up to 64 channels including the target using two cursors. Frames are zero-based. The first observed mismatch may follow the fault onset. Missing samples remain unknown. The HTML embeds selected data and comments. Handle it as project data. |
| Which block writes D200? | Use `gx_dataflow` with `device="D200"`. The default direction is upstream. Use `direction="downstream"` for consumers. Check `edges[].path`, `location`, `kind` and `crossBlock`. Defaults are `depth=6` and `limit=120` edges. | Inspect `truncated`, `coverage` and `unresolved`. For ordinary D registers, `indices={"Z0":2}` assumes an offset. Only the first path to a node is expanded further. Receive buffers, active steps, control and data dependencies have separate labels. Static paths cannot establish execution order or address availability. |
| Why is a station silent? | Pass single-channel Modbus RTU `frames` and a positive integer `timeout_ms` to `gx_comm_diagnose`. A request looks like `{"at_ms":0,"direction":"tx","hex":"02 03 00 64 00 02 85 E7"}`. Use `rx` for replies, nondecreasing times and complete CRC bytes. Optional inputs include `stations`, `max_poll_ms` and observation end `end_ms`. | FX3U/FX3UC, functions 01–06, 0F and 10 in hex, up to 4096 frames. Check `findingCounts`, `transactions`, `polling` and `truncated`. A short final window yields `incomplete_window`. Analysis is offline and transmits nothing. Verify ADPRW matches and D8409/D8429 literals at runtime. |

Protocol references include the [Modbus application protocol](https://www.modbus.org/file/secure/modbusprotocolspecification.pdf), [serial line guide](https://www.modbus.org/file/secure/modbusoverserial.pdf) and [Mitsubishi FX MODBUS manual](https://dl.mitsubishielectric.com/dl/fa/document/manual/plc_fx/jy997d26201/jy997d26201g.pdf).

## Choose tools by task

| Engineering question | Core workflow | Expected output |
| --- | --- | --- |
| Why is Y0 off in an undocumented project? | `gx_project_read` → `gx_diagnose_output` | Inspect `writers`, `missingDevices` and `unsupportedInstructions` for unmet conditions and gaps. Supply `snapshot` offline. Omitting it requests a sample from the current virtual CPU |
| What should I retest after this change? | `gx_baseline_drift` → `gx_change_impact` | Use `baseline_path` and `current_path` for drift, then `before_path` and `after_path` for impact. Report affected outputs and analysis gaps |
| Could a new address overlap existing data? | `gx_io_table_check` → `gx_safety_audit` | Pass the point list in `io_csv`. Check directions, comments, missing points and overlapping multiword writes. An address with no direct references may still have external or indexed writers |
| How do I edit an FX project while preserving the original? | `gx_gxw_patch` or `gx_sfc_write` → read the copy again | Previewed diff, actual compiler result, output path and unverified items |
| How do I check a handover archive? | `gx_handover_export` → `gx_handover_verify` | Export to a new `output_path`. Verify with ZIP `path` and original GXW `source_path`. Inspect `integrityVerified` and `sourceMatch` |

**A task you can paste into an agent**

> Compare the supplied baseline and current project read-only. Start with every direct writer of Y0. For each block and line, show which conditions were mandatory before and after. Flag new parallel paths, possible overlapping writes and missing signal values. Without a snapshot from the incident, give candidate causes and a minimal retest plan. Do not start a simulator or connect to a device.

### Interpret the results

- `ok=true` means that the operation completed. Inspect `passed` and `blockers` for audits, `consistent` for I/O lists and `findings` for drift. A block result covers that block only. Mutex and emergency-stop rules lacking configuration remain unevaluated.
- The server accepts `spare_devices` for listed, unused spares. Handover returns `auditSummary.status` as `passed`, `failed` or `not_evaluated`. If there is no matching audit or multiple policies are present, rerun the audit or select receipts for one policy via `evidence_ids`.
- Sessions cache the latest 32 records. Set `GXWORKS2_EVIDENCE_DIR` to a dedicated absolute directory for persistence. When `persisted=true`, retain `archiveEvidenceId` and pass it in `evidence_ids` after reconnecting. Protect records containing logic, comments and samples. Review what the AI client sends to its model even when file parsing runs locally.

## Authoring and verification limits

**Create ladder logic.** Establish the CPU, I/O, sequence, interlocks and reset conditions first. Preview with `gx_build_ladder`. After approval, reuse the inputs with `dry_run=false`, `confirm=true` and a new `path`. Explicit `compile_native=false` can produce a single-MAIN source copy for a supported FX or Q CPU. A result with `requiresCompile=true` still needs compilation.

**Patch existing ladder logic.** Call `gx_gxw_patch` for instruction IDs, then preview `operations`. After approval, submit identical operations with `sourceSha256` mapped to `source_sha256` and `previewId` to `preview_id`. Use a fresh `output_path`, `dry_run=false` and `confirm=true`. On `stale_source` or `stale_preview`, reread the source and preview again.

| CPU or project | Offline in core and legacy | Native compilation | GX Simulator2 |
| --- | --- | --- | --- |
| FX3U, FX3UC | Single-MAIN ladder creation, patching, readback and regression preview | Baseline 1.620.0.1 Simplified Chinese. Check other installations locally | FX virtual CPU, single-MAIN build markers |
| FX2N, FX2NC | Basic single MAIN using the shared `FX2N/FX2NC` project | Verified Simplified Chinese direct compiler | FX virtual CPU |
| FX3G, FX3GC, FX3GA, FX3GE | Basic single MAIN using the shared `FX3G` project | Same as above | FX virtual CPU |
| Q03UDV, Q04UDV, Q06UDV, Q13UDV, Q26UDV | Separate single-MAIN templates. ST read, search and comparison only on Q03UDV and Q06UDV | Verified Simplified Chinese direct compiler | Q virtual CPU on a verified 1.620.0.1 Simplified Chinese installation with bundled components |
| FX3U/FX3UC graphical SFC | Two-block template generation. Targeted action and transition edits on compatible 2–6 block projects. Jump retargeting requires two blocks | Check template and local runtime separately | Active step observation. Single-MAIN markers do not apply |

`core` primarily takes file paths. Workspace tools in `legacy` take names. Both profiles support basic ladder examples for the 13 CPU names above. A shared project cannot identify the exact hardware variant. Expansion modules, high-speed counters, positioning, communications and acceptance on physical equipment require separate checks.

**Reading the results**

- `ok` describes the operation. Check `specValid` for an SFC spec. With `template_path`, also inspect `templateChecked`, `templateReady`, `missingBlocks` and `nextStep`. `valid` covers the requested preview checks only. A project with `runnable=false` still needs compilation. Stop topology changes when `topologyVerified=false`.
- Audit `passed` covers configured rules. Read `coverage.latchedOutputs` for each stop and reset condition. `historyVerified=false` means running state history was not checked. Indexed overlaps assume zero offset until you verify the Z values.
- For a regression run, check `testedVectorsPassed`, `programMatchVerified` and `passed`. A marker identifies a build. `binaryReadbackVerified=false` means the CPU program was not read back byte by byte. Recording events include `uncertaintyReasons` and `durationVerified=false` when exact pulse width is unknown.

### Q simulator workflow for agents

1. Open the approved simulation copy. Check `gx_simulator_status` for the expected `cpu`, `pid`, `backend=q-simulator2`, `deviceAccess=true` and `runState=run`. Recheck the PID after each restart. This backend accepts no station, IP address or port. MX mode is limited to FX.
2. Call `gx_simulator_read` with `{"devices":["X1A","Y1B","M10","D120"],"types":{"D120":"int32"}}`. X/Y/B/W use hexadecimal indices. M/L/D/SM/SD/T/C/TN/CN use decimal indices. T/C denote contacts. TN/CN are current values. D/W double words use the next word as the high word. Check the project allocation first.
3. After authorization, call `gx_simulator_inputs` with the current numeric `pid`, `confirm=true` and a `values` map. Use uppercase addresses without leading zeros. Each batch accepts up to 128 points. X0–XFFF and M0–M8191 accept 0/1. D0–D12287 accepts 0–65535. Y, system devices and other families are read-only here. Save the starting values, review readback and restore them. A failed direct batch may have changed values. The running program can overwrite them.
4. Preview `gx_retest_run` against the baseline and current project, then confirm the preview ID and PID. Only virtual X inputs are driven and restored. For version evidence, use `gx_runtime_check` on a new simulation-only copy with nine unused D words. The copy uses SM400, MOV and INC. Pass its `build_id` for checks before and after the run. `version_unconfirmed` cannot establish a pass.
5. Arm `gx_fault_capture` using the project path, PID, `devices=["X1A","Y1B"]` and `trigger={"device":"Y1B","op":"rising"}`. Poll or stop with the same MCP process and `job_id`. Reuse the returned `recordingId` as `recording_id` in `gx_fault_replay` or `gx_timing_chart`. Inspect `windowComplete` and `maxSampleGapMs`. Requested intervals are targets. Short pulses may be missed.

### Recording a one-scan pulse

Polling follows monotonic deadlines and skips expired slots. Q reads the GX background monitor cache. Each batch includes the same addresses in reverse order and two fixed reference contacts. If these checks fail, the worker discards the frame and reads the full batch directly from the same virtual CPU. Check `timing.monitorRechecks` for the count. Wait for `baselineReady=true` before applying test inputs. Startup time is reported separately as `timing.baselineSetupMs`. Check `maxSampleGapMs`, `timing.skippedSlots` and, in counter mode, `edgeCounts.sameScanPolls`. Lowering `sample_ms` does not guarantee a fresh PLC scan per frame.

1. Preview a simulation-only copy of a supported single MAIN with `gx_runtime_check`. Supply `action=preview`, original `path`, new `artifact_path`, `marker_start=D7300`, `edge_device=M111` and `edge_memory=M499`. Choose one canonical X, Y or M bit and an independent M0–M499. Check `reserved`, including external use. This example reserves D7300–D7310 and M499. Without edge counting the marker still uses nine D words.
2. After authorization, reuse the parameters with `action=build`, `confirm=true`, `source_sha256` and `preview_id`. Run the new copy in an isolated GX Simulator2 session. Check CPU, RUN and PID. Never download the copy to equipment.
3. Arm `gx_fault_capture` with the original `path`, returned `build_id`, current `pid`, `action=arm`, `devices=["M111"]` and `trigger={"device":"M111","op":"rising"}`. Other supported modes are `falling` and `change`. Reserved D words are read internally. Poll with the same process and `job_id`.
4. `edgeCounts.rising` and `edgeCounts.falling` cover the baseline through the last poll, including early frames evicted from the ring buffer. `timeline[].scanEdges` shows per-frame increments. `triggerEvidence=scan_counter_only` means the chosen edge appeared in the count alone. `triggerAtMs` is the observation time. One check at the end of MAIN cannot detect every sub-scan change or establish exact timing or width. Ordinary capture without a counter copy triggers on sampled levels.

### Selecting a CPU

1. Check `gx_gxw_capabilities`. Set `gx_build_ladder.cpu` to the full model name. For an existing project pass `path` and check the MAIN entry for `previewTool` and `save`. Readback, fragments and decoded extended operands alone cannot establish editability.
2. Try `cpu=FX3GE` with one instruction per line in `il`. Use `LD X10`, `OUT M10`, `LD M10`, `OUT Y0` and `END`. With `dry_run=true`, expect `cpu=FX3GE` and `projectCpu=FX3G`. FX X10 is octal index 8. Q03UDV X10 is hexadecimal index 16. Never silently translate a program or substitute a different CPU template.
3. New profiles support basic contacts, branches, M/Y outputs, SET/RST and 16-bit MOV. The writer limits addresses to M0–1535 and D0–7999. Additional FX operations include M8000 contacts, INC, INV and basic use of T0–199 and C0–199. Q X/Y use 0–FFF. Q line comments are unavailable. Check actual I/O against hardware and project parameters.
4. Native compilation for these profiles requires the verified 1.620.0.1 Simplified Chinese direct compiler. Save to a new path, then check `compiledReadback=true` and `nativeProjectCompile.reopenStatus=verified`. With `compile_native=false` the copy contains source changes only. FX3U-specific communication review, device comment edits and graphical SFC retain their existing scope. Physical devices and process acceptance require separate tests. When compilation overlaps editor startup or exit, check `nativeProjectCompile` for `editorStartupWaitMs` or `editorStartupRecovery`. Only eligible interruptions with unchanged input and no partial output can be retried once on a fresh copy.

## Installation and checks

Windows x64. The portable distribution needs neither Python nor Cargo. Local parsing and previews work offline. Native compilation needs a compatible GX Works2 installation.

1. Check the version on the [releases page](https://github.com/Links2008/gxworks2-mcp/releases) and choose the matching Windows x64 portable ZIP. Match the SHA-256 to the exact filename. Extract to a new directory and keep all four executables together. Check existing registrations before adding a service.
2. Run these commands from the extracted directory. Expect a version string and `offline_pass` for `L`, `S2`, `S6` and `S6B`. Schedule full compatibility testing separately after saving work and closing the editor and simulator.

```powershell
.\gxworks2-mcp.exe --version
.\gxworks2-mcp.exe compat-test --offline
```

3. Replace the sample path with the actual executable. Merge the settings into your client configuration, preserving other servers and existing environment values. For the compatibility profile, set `GXWORKS2_MCP_TOOL_PROFILE=legacy` in the server environment. Reconnect and list tools again.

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

[Installation](docs/install.md) · [Compatibility checks](rust/compat/README.md) · [Simulator](docs/GX_SIMULATOR2.md) · [Test scope](rust/tests-coverage.md) · [Changes](CHANGELOG.md) · [TIA Portal V16 MCP](https://github.com/Links2008/tia-v16-mcp)

Independent third-party project under the [MIT License](LICENSE). Vendor software requires its own license. Static checks and simulation cannot establish site acceptance.

## Star History

<a href="https://www.star-history.com/#Links2008/gxworks2-mcp&Date">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=Links2008/gxworks2-mcp&type=Date&theme=dark" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=Links2008/gxworks2-mcp&type=Date" />
   <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=Links2008/gxworks2-mcp&type=Date" />
 </picture>
</a>
