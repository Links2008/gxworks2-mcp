use serde_json::{Value, json};
use sha2::Digest;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};
mod support;

struct Client {
    child: Child,
    writer: ChildStdin,
    reader: Receiver<String>,
    _workspace: tempfile::TempDir,
}

impl Client {
    fn initialize(&mut self) {
        let init = self.request(
            0,
            "initialize",
            json!({"protocolVersion":"2025-11-25","capabilities":{},
            "clientInfo":{"name":"gx-rust-acceptance","version":"1"}}),
        );
        assert_eq!(init["result"]["serverInfo"]["name"], "gxworks2", "{init}");
        self.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    }
    fn tool(&mut self, id: u32, name: &str, args: Value) -> Value {
        let answer = self.request(id, "tools/call", json!({"name":name,"arguments":args}));
        assert!(
            answer["error"].is_null() && answer["result"]["isError"] != true,
            "{answer}"
        );
        serde_json::from_str(answer["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
    }
    fn start_with(settings: &[(&str, &str)]) -> Self {
        Self::spawn(Some("legacy"), settings)
    }
    fn spawn(profile: Option<&str>, settings: &[(&str, &str)]) -> Self {
        let workspace = tempfile::tempdir().unwrap();
        let mut command = support::mcp_command();
        if let Some(profile) = profile {
            command.env("GXWORKS2_MCP_TOOL_PROFILE", profile);
        }
        let mut child = command
            .current_dir(workspace.path())
            .env("GXWORKS2_MCP_HOME", workspace.path())
            .envs(settings.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let writer = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (sender, reader) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            writer,
            reader,
            _workspace: workspace,
        }
    }
    fn send(&mut self, msg: Value) {
        writeln!(self.writer, "{msg}").unwrap();
        self.writer.flush().unwrap();
    }
    fn request(&mut self, id: u32, method: &str, params: Value) -> Value {
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}));
        let deadline = Instant::now() + Duration::from_secs(45);
        loop {
            let line = self
                .reader
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("MCP response");
            let msg: Value = serde_json::from_str(&line).unwrap();
            if msg["id"] == id {
                return msg;
            }
        }
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn project_review_is_read_only_in_both_profiles() {
    let dir = tempfile::tempdir().unwrap();
    for profile in ["core", "legacy"] {
        let mut client = Client::spawn(Some(profile), &[]);
        client.initialize();
        let file = dir.path().join(format!("{profile}.gxw"));
        let built=client.tool(1,"gx_build_ladder",json!({"cpu":"FX3U","path":file,"dry_run":false,"confirm":true,
            "compile_native":false,"il":"LD X0\nOUT M10\nLD M10\nAND X1\nOUT M20\nLD M20\nOUT Y0\nEND"}));
        assert!(file.is_file(), "{built}");
        let before = std::fs::read(&file).unwrap();
        let scan = client.tool(2, "gx_project_scan", json!({"path":file,"limit":1}));
        assert_eq!(scan["coverage"]["completeBlocks"], 1, "{scan}");
        assert_eq!(scan["nextStart"], 1);
        let xref = client.tool(
            3,
            "gx_project_xref",
            json!({"path":file,"device":"M20","source_sha256":scan["sourceSha256"]}),
        );
        assert_eq!(xref["counts"], json!({"R":1,"W":1}), "{xref}");
        let notes = client.tool(4, "gx_project_explain", json!({"path":file,"device":"Y0"}));
        assert_eq!(notes["devices"][0]["draftSource"], "logic_only", "{notes}");
        let trace=client.tool(5,"gx_fault_trace",json!({"path":file,"device":"Y0","snapshot":{"M8000":1,"Y0":0,"M20":0,"M10":0,"X0":0,"X1":1}}));
        assert_eq!(trace["status"], "blocked", "{trace}");
        assert_eq!(
            trace["candidates"][0]["path"],
            json!(["Y0", "M20", "M10", "X0"])
        );
        let missing = client.tool(6, "gx_fault_trace", json!({"path":file,"device":"Y0"}));
        assert_eq!(missing["status"], "needs_snapshot");
        assert_eq!(missing["physicalPlc"], false);
        assert_eq!(std::fs::read(&file).unwrap(), before);
    }
}

#[test]
fn maintenance_tools_replay_and_restore_across_processes() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_str().unwrap();
    let env = [("GXWORKS2_MCP_HOME", home), ("GXWORKS2_EVIDENCE_DIR", home)];
    let mut client = Client::spawn(Some("core"), &env);
    client.initialize();
    let base = dir.path().join("A.gxw");
    let current = dir.path().join("B.gxw");
    for (file, il) in [
        (&base, "LD X0\nANI X1\nOUT Y0\nEND"),
        (
            &current,
            "LD X0\nANI X1\nOR X2\nOUT Y0\nLD M8411\nMOV H1087 D8400\nEND",
        ),
    ] {
        let built=client.tool(1,"gx_build_ladder",json!({"cpu":"FX3U","il":il,"path":file,"dry_run":false,"confirm":true,"compile_native":false}));
        assert!(file.is_file(), "{built}");
    }
    let before = std::fs::read(&current).unwrap();
    let plan = client.tool(
        2,
        "gx_retest_plan",
        json!({"path":current,"baseline_path":base}),
    );
    assert!(
        plan["cases"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["code"] == "interlock_contact_removed"),
        "{plan}"
    );
    let saved = client.tool(
        3,
        "gx_project_context",
        json!({"action":"save","path":current,"source_sha256":plan["sourceSha256"],
        "pending":["复核 X2"],"watch":["Y0"],"evidence_ids":plan["currentEvidenceIds"]}),
    );
    assert_eq!(saved["status"], "saved", "{saved}");
    drop(client);
    let mut client = Client::spawn(Some("legacy"), &env);
    client.initialize();
    let recovered = client.tool(1, "gx_project_context", json!({"path":current}));
    assert_eq!(recovered["status"], "restored", "{recovered}");
    assert_eq!(recovered["context"]["pending"][0], "复核 X2");
    assert_eq!(recovered["verifiedEvidence"].as_array().unwrap().len(), 2);
    let replay = client.tool(
        2,
        "gx_fault_replay",
        json!({"path":current,"device":"Y0","expected":1,
        "csv":"atMs,Y0,X0,X1,X2,M8000\n0,1,1,0,0,1\n8,0,1,1,0,1\n15,1,1,0,0,1"}),
    );
    assert_eq!(replay["firstObservedMismatch"]["frame"], 1, "{replay}");
    assert_eq!(replay["focus"]["diagnosis"]["status"], "blocked");
    let review = client.tool(
        3,
        "gx_comm_review",
        json!({"path":current,"serial":{"D8400":{"baud":19200}}}),
    );
    assert_eq!(
        review["entries"][0]["findings"][0]["code"], "serial_mismatch",
        "{review}"
    );
    assert_eq!(std::fs::read(&current).unwrap(), before);
}

#[test]
fn default_core_catalog_is_compact_and_hides_legacy_calls() {
    let mut client = Client::spawn(None, &[]);
    let init = client.request(
        0,
        "initialize",
        json!({"protocolVersion":"2025-11-25","capabilities":{},
            "clientInfo":{"name":"gx-core-profile-test","version":"1"}}),
    );
    client.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    let listing = client.request(1, "tools/list", json!({}));
    let wire = client.request(
        27,
        "tools/call",
        json!({"name":"gx_device_describe","arguments":{"device":"STN2"}}),
    );
    assert!(wire["result"]["structuredContent"].is_null(), "{wire}");
    assert!(
        wire["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("word")
    );
    let tools = listing["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 39);
    assert!(serde_json::to_vec(&listing).unwrap().len() <= 26_500);
    assert!(init["result"]["instructions"].as_str().unwrap().len() <= 1_100);
    for name in [
        "gx_project_read",
        "gx_gxw_patch",
        "gx_safety_audit",
        "gx_io_table_check",
        "gx_baseline_drift",
        "gx_simulator_session",
    ] {
        assert!(tools.iter().any(|tool| tool["name"] == name), "{name}");
    }
    for (id, name) in [
        (2, "gx_import_csv"),
        (3, "gx_program_create"),
        (4, "plc_write"),
    ] {
        assert!(tools.iter().all(|tool| tool["name"] != name), "{name}");
        let refused = client.request(id, "tools/call", json!({"name":name,"arguments":{}}));
        assert_eq!(refused["error"]["code"], -32602);
        assert!(
            refused["error"]["message"]
                .as_str()
                .unwrap()
                .contains("Unknown tool")
        );
    }
}

#[test]
fn unknown_runtime_can_emit_source_but_never_silently_downgrades() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Client::spawn(
        None,
        &[("GXWORKS2_INSTALL_ROOT", dir.path().to_str().unwrap())],
    );
    c.initialize();
    let file = dir.path().join("source.gxw");
    let mut args = json!({"cpu":"FX3U","il":"LD M112\nOUT M382\nEND","path":file,"confirm":true});
    let rejected = c.tool(1, "gx_build_ladder", args.clone());
    assert_eq!(rejected["ok"], false, "{rejected}");
    assert!(!file.exists());
    args["compile_native"] = json!(false);
    let source = c.tool(2, "gx_build_ladder", args.clone());
    assert_eq!(source["ok"], true, "{source}");
    assert_eq!(source["nativeProcessCount"], 0);
    assert_eq!(source["requiresCompile"], true);
    assert_eq!(source["compiledReadback"], false);
    assert_eq!(source["runnable"], false);
    let read = c.tool(3, "gx_project_read", json!({"path":file}));
    assert_eq!(read["body"]["il"], "LD M112\nOUT M382\nEND");
    assert_eq!(c.tool(4, "gx_build_ladder", args)["ok"], false);
}
#[test]
fn core_file_tools_share_a_source_without_a_workspace_project() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("源工程.gxw");
    let archive = dir.path().join("交接.zip");
    let raw = include_bytes!("../../../src/gxworks2_mcp/data/fx3u-ladder.gxw");
    std::fs::write(&source, raw).unwrap();
    let mut client = Client::spawn(
        None,
        &[("GXWORKS2_INSTALL_ROOT", dir.path().to_str().unwrap())],
    );
    client.initialize();
    let status = client.tool(1, "gx_workspace_status", json!({}));
    assert_eq!(status["toolProfile"], "core");
    assert_eq!(status["offline"]["read"], true);
    assert_eq!(status["nativeCompile"]["ready"], false);
    let capabilities = client.tool(2, "gx_gxw_capabilities", json!({"path":source}));
    let program = capabilities["programs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "MAIN.Program.pou")
        .unwrap();
    assert_eq!(program["readTool"], "gx_project_read");
    assert_eq!(program["save"]["tool"], "gx_gxw_patch");
    let read = client.tool(3, "gx_project_read", json!({"path":source}));
    assert_eq!(read["body"]["il"], "END", "{read}");
    let sha = &read["sourceSha256"];
    assert_eq!(sha, &capabilities["sourceSha256"]);
    let index = client.tool(4, "gx_gxw_patch", json!({"path":source}));
    assert_eq!(index["dryRun"], true);
    let edit = json!([{"op":"insert_before","target_id":index["instructions"][0]["id"],
        "il":"LD X0\nOUT M20"}]);
    let preview = client.tool(5, "gx_gxw_patch", json!({"path":source,"operations":edit}));
    assert_eq!(preview["ok"], true, "{preview}");
    assert_eq!(preview["changes"][0]["added"], "LD X0\nOUT M20");
    let draft = client.tool(
        6,
        "gx_sfc_write",
        json!({"spec":{"initial":"S0","steps":[
            {"state":"S0","transitions":[{"to":"S20","when":"X0"}]},
            {"state":"S20","transitions":[{"to":"S0","when":"X1"}]}
        ]}}),
    );
    assert_eq!(draft["dryRun"], true);
    assert!(draft["diagram"].as_str().unwrap().contains("flowchart TD"));
    let diagnosis = client.tool(
        7,
        "gx_diagnose_output",
        json!({"path":source,"device":"M20","snapshot":{"M20":0}}),
    );
    assert_eq!(diagnosis["ok"], true, "{diagnosis}");
    assert_eq!(&diagnosis["sourceSha256"], sha);
    let impact = client.tool(
        8,
        "gx_change_impact",
        json!({"before_path":source,"after_path":source}),
    );
    assert_eq!(impact["ok"], true, "{impact}");
    assert_eq!(&impact["beforeSourceSha256"], sha);
    assert_eq!(&impact["afterSourceSha256"], sha);
    let saved = client.tool(
        9,
        "gx_handover_export",
        json!({"path":source,"output_path":archive}),
    );
    assert_eq!(saved["ok"], true, "{saved}");
    let verified = client.tool(
        10,
        "gx_handover_verify",
        json!({"path":archive,"source_path":source}),
    );
    assert_eq!(verified["integrityVerified"], true, "{verified}");
    assert_eq!(verified["sourceMatch"], true, "{verified}");
    assert_eq!(&verified["sourceGxw"]["sha256"], sha);
    assert_eq!(verified["evidenceCount"], 3, "{verified}");
    for id in 50..81 {
        let result = client.tool(
            id,
            "gx_diagnose_output",
            json!({"path":source,"device":"M20","snapshot":{"M20":0}}),
        );
        assert_eq!(result["ok"], true);
    }
    let retained = client.tool(
        81,
        "gx_handover_export",
        json!({"path":source,"output_path":dir.path().join("近期.zip")}),
    );
    assert_eq!(retained["evidenceCount"], 32, "{retained}");
    assert_eq!(retained["evictedRecords"], 2, "{retained}");
    let copy = dir.path().join("同内容副本.gxw");
    std::fs::copy(&source, &copy).unwrap();
    let backup = client.tool(
        11,
        "gx_handover_export",
        json!({"path":copy,"output_path":dir.path().join("副本.zip")}),
    );
    assert_eq!(backup["evidenceCount"], 0, "{backup}");
    let mut other = Client::spawn(None, &[]);
    other.initialize();
    let isolated = other.tool(
        1,
        "gx_handover_export",
        json!({"path":source,"output_path":dir.path().join("独立会话.zip")}),
    );
    assert_eq!(isolated["evidenceCount"], 0, "{isolated}");
    assert_eq!(std::fs::read(&source).unwrap(), raw);
}

#[test]
fn discovery_and_native_rust_tool_call() {
    let mut client = Client::start_with(&[]);
    let init = client.request(
        1,
        "initialize",
        json!({"protocolVersion":"2025-11-25","capabilities":{},
        "clientInfo":{"name":"gx-rust-acceptance","version":"1"}}),
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "gxworks2", "{init}");
    client.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    let listed = client.request(2, "tools/list", json!({}));
    let reference: Vec<Value> = serde_json::from_str(include_str!("../contracts.json")).unwrap();
    assert_eq!(
        listed["result"]["tools"].as_array().unwrap().len(),
        reference.len()
    );
    for tool in listed["result"]["tools"].as_array().unwrap() {
        let prior = reference
            .iter()
            .find(|old| old["name"] == tool["name"])
            .unwrap();
        assert_eq!(tool["inputSchema"], prior["inputSchema"]);
        assert_eq!(tool["outputSchema"], prior["outputSchema"]);
    }
    let answer = client.request(
        3,
        "tools/call",
        json!({"name":"gx_device_describe","arguments":{"device":"X1F","count":2,"cpu":"Q"}}),
    );
    let info: Value =
        serde_json::from_str(answer["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(info["points"], json!(["X1F", "X20"]));
    let catalog = client.tool(5, "gx_skill_list", json!({}));
    assert_eq!(catalog["skills"].as_array().unwrap().len(), 3);
    let skill = client.tool(6, "gx_skill_read", json!({"name":"mitsubishi-io-planner"}));
    let digest = sha2::Sha256::digest(skill["content"].as_str().unwrap().as_bytes());
    assert_eq!(skill["sha256"], format!("{digest:x}"));
    assert_eq!(
        client.tool(7, "gx_skill_read", json!({"name":"../contracts.json"}))["ok"],
        false
    );
    let ports = client.tool(8, "plc_list_ports", json!({}));
    assert_eq!(ports["openedPorts"], 0, "{ports}");
    assert_eq!(ports["writes"], 0, "{ports}");
    let invalid = client.request(
        4,
        "tools/call",
        json!({"name":"gx_skill_read","arguments":{}}),
    );
    assert!(invalid["error"].is_object());
}

#[test]
fn tool_catalog_and_field_errors_over_stdio() {
    let mut client = Client::start_with(&[]);
    client.initialize();
    let list = client.request(1, "tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 77);
    let mut titles = std::collections::BTreeSet::new();
    for tool in tools {
        let title = tool["title"].as_str().expect("missing tool title");
        let description = tool["description"].as_str().unwrap();
        assert!(
            titles.insert(title) && title.chars().count() <= 24,
            "{tool}"
        );
        assert!(
            description.contains(|c: char| ('\u{4e00}'..='\u{9fff}').contains(&c)),
            "{tool}"
        );
        assert!(tool["annotations"]["readOnlyHint"].is_boolean(), "{tool}");
        assert!(tool["annotations"]["openWorldHint"].is_boolean(), "{tool}");
    }
    let lookup = |name: &str| &tools.iter().find(|t| t["name"] == name).unwrap()["annotations"];
    assert_eq!(lookup("gx_sfc_preview")["readOnlyHint"], true);
    assert_eq!(lookup("gx_build_ladder")["readOnlyHint"], false);
    assert_eq!(lookup("plc_write")["destructiveHint"], true);
    assert_eq!(lookup("plc_write")["openWorldHint"], true);
    for (id, name, args, field) in [
        (
            2,
            "gx_build_ladder",
            json!({"dry_run":true,"il":"END"}),
            "cpu",
        ),
        (
            3,
            "gx_build_ladder",
            json!({"cpu":"FX3U","dry_run":true,"il":["END"]}),
            "il",
        ),
        (
            4,
            "gx_gxw_patch_preview",
            json!({"path":"fixture.gxw","limit":201}),
            "limit",
        ),
        (
            5,
            "gx_gxw_patch_preview",
            json!({"path":"fixture.gxw","operations":[{"op":"edit","target_id":"t"}]}),
            "operations[0].op",
        ),
        (
            6,
            "gx_sfc_preview",
            json!({"spec":{"steps":[{"state":"S0","transitions":[{"to":"S1"}]}]}}),
            "spec.steps[0].transitions[0].when",
        ),
    ] {
        let v = client.request(id, "tools/call", json!({"name":name,"arguments":args}));
        assert_eq!(v["error"]["code"], -32602, "{v}");
        assert_eq!(v["error"]["data"]["field"], field, "{v}");
        assert!(v["error"]["data"]["expected"].is_string(), "{v}");
    }
}

#[test]
fn native_authoring_previews_use_the_write_inputs_without_creating_files() {
    let mut client = Client::start_with(&[]);
    client.initialize();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("未生成.gxw");
    let ladder = client.tool(1, "gx_build_ladder", json!({"cpu":"FX3U","dry_run":true,
        "path":out,"confirm":true,"il":"LD X0\nAND X1\nAND X2\nAND X3\nAND X4\nOUT M20 // 启动许可\nEND"}));
    assert_eq!(ladder["ok"], true, "{ladder}");
    assert_eq!(ladder["mode"], "ladder_preview");
    assert_eq!(ladder["rungs"][0]["seriesContacts"], 5);
    assert_eq!(ladder["rungs"][0]["comment"], "启动许可");
    assert_eq!(ladder["summary"]["longRungs"], 1);
    assert!(!out.exists());
    let spec = json!({"initial":"S0","steps":[
        {"state":"S0","transitions":[{"to":"S20","when":"X0"},{"to":"S30","when":"X1"}]},
        {"state":"S20","actions":[{"out":"M20","logic":"X2"}],"transitions":[{"to":"S30","when":"X3"}]},
        {"state":"S30","transitions":[{"to":"S0","when":"X4"}]}
    ]});
    let sfc = client.tool(2, "gx_sfc_preview", json!({"spec":spec}));
    assert_eq!(sfc["valid"], true, "{sfc}");
    assert_eq!(sfc["mode"], "native_sfc_preview");
    assert_eq!(sfc["steps"][0]["transitions"][1]["priority"], 2);
    assert_eq!(sfc["steps"][0]["transitions"][1]["to"], "S30");
    assert!(sfc["diagram"].as_str().unwrap().contains("S30 -->"));
    assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
}

#[test]
fn workspace_patch_diagnosis_and_handover_over_stdio() {
    let mut client = Client::start_with(&[]);
    client.initialize();
    let name = "verify_ready";
    let prepared = client.tool(
        1,
        "gx_program_prepare",
        json!({"name":name,"cpu":"FX3U","il":"LDD< D0 K0\nOUT Y0\nEND","preview":true}),
    );
    assert_eq!(prepared["prepared"], true, "{prepared}");
    let csv = std::fs::read(prepared["csv"].as_str().unwrap()).unwrap();
    assert!(csv.starts_with(&[0xff, 0xfe]));
    let before = client.tool(2, "gx_program_slice", json!({"name":name}));
    let edits = json!({"name":name,"expected_version":before["version"],"operations":[
        {"op":"replace","target_id":before["instructions"][1]["id"],"il":"OUT Y1"}
    ]});
    let applied = client.tool(3, "gx_program_patch", edits.clone());
    assert_eq!(applied["applied"], true, "{applied}");
    assert_eq!(client.tool(4, "gx_program_patch", edits)["conflict"], true);
    let readback = client.tool(5, "gx_program_read", json!({"name":name}));
    assert_eq!(readback["il"], "LDD< D0 K0\nOUT Y1\nEND");
    let evidence = client.tool(
        6,
        "gx_diagnose_output",
        json!({"name":name,"device":"Y1","snapshot":{"M8000":1,"Y1":0,"D0":65535,"D1":65535}}),
    );
    assert_eq!(evidence["status"], "condition_disagrees", "{evidence}");
    assert_eq!(evidence["writers"][0]["evidence"]["leftActual"], -1);
    let archive = client.tool(7, "gx_handover_export", json!({"name":name}));
    assert_eq!(archive["evidenceCount"], 1, "{archive}");
    let checked = client.tool(
        8,
        "gx_handover_verify",
        json!({"name":name,"path":archive["path"]}),
    );
    assert_eq!(checked["workspaceMatch"], true, "{checked}");
    assert_eq!(checked["sha256"], archive["sha256"]);
}

#[test]
fn operator_approval_is_bound_and_consumed_on_loopback() {
    use std::io::Read;
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    tcp.set_nonblocking(true).unwrap();
    let port = tcp.local_addr().unwrap().port();
    let allow = format!("tcp://127.0.0.1:{port}");
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("op.json");
    let mut client = Client::start_with(&[
        ("GXWORKS2_PLC_ALLOWLIST", &allow),
        ("GXWORKS2_PLC_REMOTE_CONTROL", "1"),
        ("GXWORKS2_PLC_APPROVAL_FILE", file.to_str().unwrap()),
    ]);
    client.request(1,"initialize",json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}));
    client.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    let approval = json!({"tool":"plc_write","host":"127.0.0.1","port":port,"transport":"tcp","device":"D100","values":[7]});
    std::fs::write(&file, approval.to_string()).unwrap();
    let send = |c: &mut Client, id, value| -> Value {
        let m = c.request(
            id,
            "tools/call",
            json!({"name":"plc_write","arguments":{"port":port,"device":"D100",
            "values":[value],"confirm":true,"allow_write":true}}),
        );
        serde_json::from_str(
            m["result"]["content"][0]["text"]
                .as_str()
                .expect("tool reply"),
        )
        .unwrap()
    };
    assert_eq!(send(&mut client, 2, 8)["ok"], false);
    assert!(file.exists() && tcp.accept().unwrap_err().kind() == std::io::ErrorKind::WouldBlock);
    let peer = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut stream = loop {
            if let Ok((s, _)) = tcp.accept() {
                break s;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut packet = [0; 23];
        stream.read_exact(&mut packet).unwrap();
        assert_eq!(&packet[11..], &[1, 20, 0, 0, 100, 0, 0, 0xa8, 1, 0, 7, 0]);
        stream
            .write_all(&[0xd0, 0, 0, 0xff, 0xff, 3, 0, 2, 0, 0, 0])
            .unwrap();
    });
    let written = send(&mut client, 3, 7);
    assert_eq!(written["written"], 1, "{written}");
    peer.join().unwrap();
    assert!(!file.exists());
    assert_eq!(send(&mut client, 4, 7)["ok"], false);
}

#[test]
fn remote_run_checks_enablement_and_reads_the_simulated_contact() {
    for fx in [false, true] {
        check_loopback_status(fx);
    }
}
fn check_loopback_status(fx: bool) {
    use std::io::Read;
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    tcp.set_nonblocking(true).unwrap();
    let port = tcp.local_addr().unwrap().port();
    let allow = format!("tcp://127.0.0.1:{port}");
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("run.json");
    let mut operation = json!({"tool":"plc_remote_control","host":"127.0.0.1",
        "port":port,"transport":"tcp","action":"run"});
    if fx {
        operation["cpu"] = json!("FX3U");
    }
    let arguments = json!({"port":port,"action":"run","confirm":true,"allow_write":true});
    std::fs::write(&file, operation.to_string()).unwrap();
    let mut disabled = Client::start_with(&[
        ("GXWORKS2_PLC_ALLOWLIST", &allow),
        ("GXWORKS2_PLC_APPROVAL_FILE", file.to_str().unwrap()),
    ]);
    disabled.initialize();
    assert_eq!(
        disabled.tool(1, "plc_remote_control", arguments.clone())["ok"],
        false
    );
    assert!(file.is_file());
    assert_eq!(
        tcp.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    let mut enabled = Client::start_with(&[
        (
            "GXWORKS2_MC_FX3U_ENDPOINTS",
            if fx { &allow } else { "udp://127.0.0.1:5556" },
        ),
        ("GXWORKS2_PLC_ALLOWLIST", &allow),
        ("GXWORKS2_PLC_REMOTE_CONTROL", "1"),
        ("GXWORKS2_PLC_APPROVAL_FILE", file.to_str().unwrap()),
    ]);
    enabled.initialize();
    let peer = std::thread::spawn(move || {
        let until = Instant::now() + Duration::from_secs(8);
        let mut stream = loop {
            if let Ok((stream, _)) = tcp.accept() {
                break stream;
            }
            assert!(Instant::now() < until, "expected a local request");
            std::thread::sleep(Duration::from_millis(10));
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut run = [0; 19];
        stream.read_exact(&mut run).unwrap();
        // 默认远程 RUN 的 Clear Mode 必须为 0（不清除软元件）
        assert_eq!(&run[11..], &[1, 16, 0, 0, 1, 0, 0, 0]);
        stream
            .write_all(&[0xd0, 0, 0, 0xff, 0xff, 3, 0, 2, 0, 0, 0])
            .unwrap();
        let mut read = [0; 21];
        stream.read_exact(&mut read).unwrap();
        let expected = if fx {
            [1, 4, 1, 0, 0x40, 0x1f, 0, 0x90, 1, 0]
        } else {
            [1, 4, 1, 0, 0, 0, 0, 0x91, 1, 0]
        };
        assert_eq!(&read[11..], &expected);
        stream
            .write_all(&[0xd0, 0, 0, 0xff, 0xff, 3, 0, 3, 0, 0, 0, 0])
            .unwrap();
    });
    let result = enabled.tool(1, "plc_remote_control", arguments.clone());
    peer.join().unwrap();
    assert_eq!(result["end_code"], 0, "{result}");
    if fx {
        assert_eq!(result["verified"]["device"], "M8000", "{result}");
        assert_eq!(result["verified"]["state"], "STOP");
    } else {
        assert_eq!(result["verified"]["sm0"], 0, "{result}");
        assert_eq!(result["verified"]["device"], "SM0");
        assert_eq!(result["verified"]["value"], 0);
        assert_eq!(result["verified"]["state"], "unknown");
    }
    assert!(!file.exists());
    assert_eq!(
        enabled.tool(2, "plc_remote_control", arguments)["ok"],
        false
    );
}

#[test]
fn gxw_review_and_capability_over_stdio() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("原工程.gxw");
    let target = dir.path().join("新工程.gxw");
    let raw = include_bytes!("../../../src/gxworks2_mcp/data/fx3u-ladder.gxw");
    std::fs::write(&source, raw).unwrap();
    let mut client = Client::start_with(&[]);
    client.initialize();
    let profiles = client.tool(1, "gx_gxw_capabilities", json!({}));
    assert_eq!(profiles["readOnly"], true, "{profiles}");
    assert!(
        profiles["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["format"] == "structured-text" && p["cpus"] == json!(["Q03UDV", "Q06UDV"]))
    );
    let caps = client.tool(2, "gx_gxw_capabilities", json!({"path":source}));
    assert_eq!(caps["cpu"], "FX3U/FX3UC", "{caps}");
    let main = caps["programs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "MAIN.Program.pou")
        .unwrap();
    assert_eq!(main["previewTool"], "gx_gxw_patch_preview", "{caps}");
    assert_eq!(main["save"]["tool"], "gx_gxw_patch_save", "{caps}");
    let view = client.tool(3, "gx_gxw_patch_preview", json!({"path":source,"limit":1}));
    assert_eq!(view["ok"], true, "{view}");
    assert_eq!(view["sourceSha256"], caps["sourceSha256"]);
    assert_eq!(view["instructions"][0]["il"], "END");
    let ops = json!([{"op":"insert_before","target_id":view["instructions"][0]["id"],
        "il":"LD X0\nOUT T5 K10"}]);
    let preview = client.tool(
        4,
        "gx_gxw_patch_preview",
        json!({"path":source,"operations":ops}),
    );
    assert_eq!(preview["validation"]["ok"], true, "{preview}");
    assert_eq!(preview["changes"][0]["added"], "LD X0\nOUT T5 K10");
    assert!(preview["previewId"].as_str().is_some_and(|p| p.len() == 64));
    let mut save = json!({"path":source,"output_path":target,"operations":ops,
        "source_sha256":preview["sourceSha256"],"preview_id":preview["previewId"]});
    assert_eq!(
        client.tool(5, "gx_gxw_patch_save", save.clone())["ok"],
        false
    );
    save["confirm"] = true.into();
    save["operations"][0]["il"] = "LD X0\nOUT T5 K11".into();
    assert_eq!(
        client.tool(6, "gx_gxw_patch_save", save.clone())["code"],
        "stale_preview"
    );
    save["operations"] = ops;
    save["output_path"] = json!(source);
    assert_eq!(
        client.tool(7, "gx_gxw_patch_save", save.clone())["ok"],
        false
    );
    assert_eq!(std::fs::read(&source).unwrap(), raw);
    save["output_path"] = json!(target);
    std::fs::write(&target, b"reserved").unwrap();
    assert_eq!(
        client.tool(8, "gx_gxw_patch_save", save.clone())["ok"],
        false
    );
    assert_eq!(std::fs::read(&target).unwrap(), b"reserved");
    let fresh = dir.path().join("未生成.gxw");
    save["output_path"] = json!(fresh);
    std::fs::write(&source, b"new generation").unwrap();
    assert_eq!(
        client.tool(9, "gx_gxw_patch_save", save)["code"],
        "stale_source"
    );
    assert!(!fresh.exists());
    assert_eq!(std::fs::read(&source).unwrap(), b"new generation");
}

#[test]
fn native_sfc_preflight_explains_template_and_fingerprint_mismatches() {
    let mut client = Client::start_with(&[]);
    client.initialize();
    let folder = tempfile::tempdir().unwrap();
    let compiler = folder
        .path()
        .join("Easysocket/CodeGenerator/ECCodeGeneratorFX2.dll");
    std::fs::create_dir_all(compiler.parent().unwrap()).unwrap();
    std::fs::write(&compiler, b"unverified test library").unwrap();
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../src/gxworks2_mcp/data/fx3u-ladder.gxw"
    );
    let result = client.tool(
        1,
        "gx_gxw_capabilities",
        json!({"path":path,
        "native_sfc_preflight":true,"installation_root":folder.path()}),
    );
    let preflight = &result["nativeSfcPreflight"];
    assert_eq!(preflight["ready"], false, "{result}");
    assert_eq!(
        preflight["template"]["missingBlocks"],
        json!(["Block.Program.pou", "Block1.Program.pou"])
    );
    assert_eq!(
        preflight["template"]["extraBlocks"],
        json!(["MAIN.Program.pou"])
    );
    assert_eq!(preflight["runtime"]["verifiedProfile"], "1.620.0.1");
    assert_eq!(preflight["runtime"]["libraries"][0]["status"], "mismatch");
    assert_eq!(preflight["nativeProcessCount"], 0);
    let out = folder.path().join("must-not-publish.gxw");
    let refused = client.tool(
        2,
        "gx_sfc_write",
        json!({"template_path":path,"path":out,
        "spec":{"initial":"S0","steps":[
            {"state":"S0","transitions":[{"to":"S20","when":"X0"}]},
            {"state":"S20","transitions":[{"to":"S0","when":"X1"}]}
        ]},"confirm":true,"installation_root":folder.path()}),
    );
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(
        refused["nativeProjectCompile"]["stage"], "template-preflight",
        "{refused}"
    );
    assert_eq!(
        refused["nativeProjectCompile"]["template"]["missingBlocks"],
        preflight["template"]["missingBlocks"]
    );
    assert!(!out.exists());
}

#[test]
fn fx_parallel_preview_requires_both_states() {
    let mut client = Client::spawn(None, &[]);
    client.initialize();
    let il = include_str!("../../native-host/tests/fixtures/fx-parallel.il");
    let planned=client.tool(1,"gx_build_ladder",json!({"cpu":"FX3U","dry_run":true,"il":il,"device_comments":{"X0":"启动","S29":"一号完成","S49":"二号完成"}}));
    assert_eq!(
        planned["sequence"]["joins"][0]["allOf"],
        json!(["S29", "S49"]),
        "{planned}"
    );
    let rung = planned["rungs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["output"] == "SET S60")
        .unwrap();
    assert_eq!(rung["logic"], "(S29 & S49 & X3)");
    assert_eq!(planned["deviceComments"]["S29"], "一号完成");
    for (id, invalid) in [
        "STL S0\nOUT M1\nEND",
        "RET\nEND",
        "STL X0\nOUT M1\nRET\nEND",
        "LD X0\nMOV K4X378 D100\nEND",
        "LD X0\nMOV D100Z9 D2\nEND",
    ]
    .iter()
    .enumerate()
    {
        let v = client.tool(
            2 + id as u32,
            "gx_build_ladder",
            json!({"cpu":"FX3U","dry_run":true,"il":invalid}),
        );
        assert_ne!(v["ok"], true, "{invalid} {v}");
    }
}

#[test]
#[ignore = "live offline compiler and FX3U template"]
fn fx_parallel_compile_comment_and_patch() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("parallel.gxw");
    let output = tmp.path().join("reviewed.gxw");
    let il = include_str!("../../native-host/tests/fixtures/fx-parallel.il").trim();
    let mut client = Client::spawn(None, &[]);
    client.initialize();
    let comments = json!({"X0":"启动","X10":"信号","S29":"一号完成","S49":"二号完成","D100":"配方基址","M60":"循环完成"});
    let compiled = client.tool(
        1,
        "gx_build_ladder",
        json!({"cpu":"FX3U","path":path,"il":il,"confirm":true,"device_comments":comments}),
    );
    assert_eq!(compiled["compiledReadback"], true, "{compiled}");
    let before = std::fs::read(&path).unwrap();
    let seen = client.tool(2, "gx_project_read", json!({"path":path,"limit":100}));
    assert_eq!(seen["body"]["deviceComments"], comments);
    let expected_il = il.replace("\r\n", "\n");
    assert_eq!(seen["body"]["il"], expected_il);
    let index = client.tool(3, "gx_gxw_patch", json!({"path":path}));
    let cmd = index["instructions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["il"].as_str().unwrap().starts_with("DDRVI "))
        .unwrap();
    let ops = json!([{"op":"replace","target_id":cmd["id"],"il":"DDRVI K72000 K2000 Y0 Y4"}]);
    let plan = client.tool(4, "gx_gxw_patch", json!({"path":path,"operations":ops}));
    assert_eq!(plan["ok"], true, "{plan}");
    let save=client.tool(5,"gx_gxw_patch",json!({"path":path,"operations":ops,"preview_id":plan["previewId"],"source_sha256":plan["sourceSha256"],"output_path":output,"dry_run":false,"confirm":true}));
    assert_eq!(save["compiledReadback"], true, "{save}");
    assert_eq!(save["nativeProjectCompile"]["reopenStatus"], "verified");
    let seen = client.tool(6, "gx_project_read", json!({"path":output,"limit":100}));
    assert_eq!(seen["body"]["deviceComments"], comments);
    assert_eq!(seen["body"]["il"], expected_il.replace("K70000", "K72000"));
    assert_eq!(std::fs::read(path).unwrap(), before);
}

#[test]
#[ignore = "requires GXWORKS2_LADDER_NATIVE_TEST_ROOT and the x86 Rust bridge"]
fn compile_save_reopen_over_stdio() {
    let root = std::env::var("GXWORKS2_LADDER_NATIVE_TEST_ROOT")
        .expect("provide the GX Works2 1.620 installation root");
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("真实编译.gxw");
    let mut client = Client::start_with(&[]);
    client.initialize();
    let il = "LD X0\nOUT T0 K5\nLD T0\nOUT M0 // 到时提示\nEND";
    let planned = client.tool(
        14,
        "gx_build_ladder",
        json!({"cpu":"FX3U","dry_run":true,"il":il}),
    );
    assert_eq!(planned["nativeSourceVerified"], true, "{planned}");
    assert!(
        planned["rungs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|rung| rung["comment"] == "到时提示")
    );
    let result = client.tool(
        1,
        "gx_build_ladder",
        json!({"cpu":"FX3U","path":out,"installation_root":root,"confirm":true,
        "il":il}),
    );
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["nativeProjectCompile"]["reopenStatus"], "verified");
    assert!(out.is_file() && result["compiledReadback"] == true);
    let refused = client.tool(
        2,
        "gx_build_ladder",
        json!({"cpu":"FX3U","path":out,"installation_root":root,"confirm":true,"il":"END"}),
    );
    assert_eq!(refused["ok"], false);

    let mut core = Client::spawn(None, &[]);
    core.initialize();
    let core_patch = tmp.path().join("核心梯形图另存.gxw");
    let index = core.tool(1, "gx_gxw_patch", json!({"path":out}));
    let ending = index["instructions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["il"] == "END")
        .unwrap();
    let operations = json!([{"op":"insert_before","target_id":ending["id"],"il":"LD X2\nOUT M2"}]);
    let draft = core.tool(
        2,
        "gx_gxw_patch",
        json!({"path":out,"operations":operations}),
    );
    assert_eq!(draft["ok"], true, "{draft}");
    assert!(!core_patch.exists());
    let patch = core.tool(
        3,
        "gx_gxw_patch",
        json!({
            "path":out,"operations":operations,"source_sha256":draft["sourceSha256"],
            "preview_id":draft["previewId"],"output_path":core_patch,"installation_root":root,
            "dry_run":false,"confirm":true
        }),
    );
    assert_eq!(patch["ok"], true, "{patch}");
    let audit_source = tmp.path().join("诊断原工程.gxw");
    std::fs::copy(&out, &audit_source).unwrap();
    let diagnosis = core.tool(
        30,
        "gx_diagnose_output",
        json!({
            "path":audit_source,"device":"M0","snapshot":{"T0":0,"M0":0}
        }),
    );
    assert_eq!(diagnosis["ok"], true, "{diagnosis}");
    std::fs::copy(&core_patch, &audit_source).unwrap();
    let newer = core.tool(
        31,
        "gx_handover_export",
        json!({
            "path":audit_source,"output_path":tmp.path().join("改版交接.zip")
        }),
    );
    assert_eq!(newer["evidenceCount"], 0, "{newer}");
    assert_eq!(newer["excludedVersionRecords"], 1, "{newer}");
    let read = core.tool(4, "gx_project_read", json!({"path":core_patch}));
    assert!(
        read["body"]["il"]
            .as_str()
            .unwrap()
            .contains("LD X2\nOUT M2")
    );

    if let Ok(template) = std::env::var("GXWORKS2_SFC_TEST_TEMPLATE") {
        let out = tmp.path().join("顺序流程.gxw");
        let readiness = client.tool(
            16,
            "gx_gxw_capabilities",
            json!({"path":template,
            "native_sfc_preflight":true,"installation_root":root}),
        );
        assert_eq!(
            readiness["nativeSfcPreflight"]["ready"], true,
            "{readiness}"
        );
        assert_eq!(readiness["nativeSfcPreflight"]["nativeProcessCount"], 0);
        let spec = json!({"initial":"S0","steps":[
            {"state":"S0","transitions":[{"to":"S20","when":"X0"},{"to":"S30","when":"X1"}]},
            {"state":"S20","actions":[{"out":"M20","logic":"X2","comment":"运行指示"}],"transitions":[{"to":"S30","when":"X3"}]},
            {"state":"S30","transitions":[{"to":"S0","when":"X4"}]}
        ]});
        let planned = client.tool(15, "gx_sfc_preview", json!({"spec":spec}));
        assert_eq!(planned["valid"], true, "{planned}");
        assert_eq!(planned["steps"][1]["actionNotes"][0]["comment"], "运行指示");
        assert!(planned["diagram"].as_str().unwrap().contains("运行指示"));
        let sfc = client.tool(
            3,
            "gx_sfc_write",
            json!({
                "confirm":true,"path":out,"template_path":template,"installation_root":root,
                "spec":spec
            }),
        );
        assert_eq!(sfc["ok"], true, "{sfc}");
        assert_eq!(sfc["nativeProjectCompile"]["errors"], 0);
        assert_eq!(sfc["nativeBindingsReadback"], true);
        assert_eq!(sfc["reviewNotes"]["S20"][0]["comment"], "运行指示");
        let reopened = client.tool(4, "gx_sfc_read", json!({"path":out}));
        assert_eq!(reopened["topologyVerified"], true, "{reopened}");
        let block = reopened["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|block| block["scanBlock"] == false)
            .unwrap();
        let steps = block["steps"].as_array().unwrap();
        for step in planned["steps"].as_array().unwrap() {
            let readback = steps
                .iter()
                .find(|row| row["state"] == step["state"])
                .unwrap();
            assert_eq!(readback["il"], step["actionIl"], "{step}");
            let outgoing: Vec<_> = block["transitions"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|link| link["source"] == readback["number"])
                .collect();
            let expected = step["transitions"].as_array().unwrap();
            assert_eq!(outgoing.len(), expected.len());
            for (actual, proposed) in outgoing.iter().zip(expected) {
                let target = steps
                    .iter()
                    .find(|row| row["number"] == actual["target"])
                    .unwrap();
                assert_eq!(target["state"], proposed["to"]);
                assert_eq!(actual["whenIl"], proposed["conditionIl"]);
            }
        }
        let caps = client.tool(11, "gx_gxw_capabilities", json!({"path":out}));
        let graphs: Vec<_> = caps["programs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["format"] == "native-sfc-graph")
            .collect();
        assert!(!graphs.is_empty(), "{caps}");
        assert!(
            graphs.iter().all(|p| p["readTool"] == "gx_sfc_read"
                && p["topologyVerified"] == true
                && p["previewTool"].is_null()),
            "{caps}"
        );
        let program_bytes = |file: &std::path::Path, name: &str| {
            let mut project = gxw_reader::project::Project::open(file.to_str().unwrap()).unwrap();
            let entry = project
                .entries
                .iter()
                .find(|e| !e.scrap && e.name == name)
                .unwrap()
                .clone();
            project.payload(&entry).unwrap()
        };
        let original_gxw = std::fs::read(&out).unwrap();
        let baseline_scan = program_bytes(&out, "Block1.Program.pou");
        let baseline_block =
            gxw_reader::sfc::source(&program_bytes(&out, "Block.Program.pou")).unwrap();
        let edited_file = tmp.path().join("定向修改另一块.gxw");
        let saved = client.tool(
            17,
            "gx_sfc_write",
            json!({"confirm":true,"path":edited_file,
            "template_path":out,"installation_root":root,"action_edit":{
                "block":"Block.Program.pou","action_number":20,
                "rungs":[{"out":"M21","logic":"X2"},{"out":"M22","logic":"X5"}]
            }}),
        );
        assert_eq!(saved["ok"], true, "{saved}");
        assert_eq!(saved["editedBlock"], "Block.Program.pou");
        assert_eq!(saved["nativeProjectCompile"]["errors"], 0);
        assert_eq!(saved["nativeProjectCompile"]["warnings"], 0);
        assert_eq!(saved["nativeProjectCompile"]["reopenStatus"], "verified");
        assert_eq!(saved["compiledReadback"], true);
        assert_eq!(
            saved["unchangedBlocks"],
            json!([{
                "name":"Block1.Program.pou","sha256":gxw_reader::project::sha(&baseline_scan)
            }])
        );
        assert_eq!(
            program_bytes(&edited_file, "Block1.Program.pou"),
            baseline_scan
        );
        assert_eq!(std::fs::read(&out).unwrap(), original_gxw);
        let updated_block =
            gxw_reader::sfc::source(&program_bytes(&edited_file, "Block.Program.pou")).unwrap();
        assert_eq!(updated_block.header, baseline_block.header);
        assert_eq!(updated_block.graph, baseline_block.graph);
        assert_eq!(updated_block.cache, baseline_block.cache);
        assert_eq!(updated_block.tail, baseline_block.tail);
        assert_eq!(updated_block.actions.len(), baseline_block.actions.len());
        for (number, before) in &baseline_block.actions {
            let after = &updated_block.actions[number];
            assert_eq!(after.name, before.name, "action {number} registration");
            assert_eq!(
                after.zooms, before.zooms,
                "action {number} child registration"
            );
            if *number == 20 {
                assert_ne!(after.body.len(), before.body.len());
            } else {
                assert_eq!(after.body, before.body, "action {number} body");
            }
        }
        assert_eq!(
            updated_block.transitions.len(),
            baseline_block.transitions.len()
        );
        for (number, before) in &baseline_block.transitions {
            let after = &updated_block.transitions[number];
            assert_eq!(after.name, before.name, "transition {number} registration");
            assert_eq!(after.body, before.body, "transition {number} body");
        }
        let readback = client.tool(18, "gx_sfc_read", json!({"path":edited_file}));
        assert_eq!(readback["topologyVerified"], true, "{readback}");
        let changed = readback["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == "Block.Program.pou")
            .unwrap();
        assert_eq!(changed["transitions"], block["transitions"]);
        let updated = changed["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["action"] == 20)
            .unwrap();
        assert_eq!(updated["il"], "LD X2\nOUT M21\nLD X5\nOUT M22");
        let invalid_target = tmp.path().join("无效目标.gxw");
        let rejected = client.tool(
            19,
            "gx_sfc_write",
            json!({"confirm":true,"path":invalid_target,
            "template_path":out,"installation_root":root,"action_edit":{
                "block":"Block2.Program.pou","action_number":20,
                "rungs":[{"out":"M21","logic":"X2"}]
            }}),
        );
        assert_eq!(rejected["ok"], false, "{rejected}");
        assert!(!invalid_target.exists());

        let condition_file = tmp.path().join("定向修改转移.gxw");
        let diagnostic=core.tool(51,"gx_diagnose_output",json!({"path":out,"program":"Block.Program.pou","device":"M20","snapshot":{"S20":1,"X2":0,"M20":0}}));
        assert_eq!(diagnostic["status"], "blocked", "{diagnostic}");
        let chart = core.tool(10, "gx_project_read", json!({"path":out}));
        assert_eq!(
            chart["sourceSha256"],
            gxw_reader::project::sha(&original_gxw)
        );
        assert_eq!(chart["topologyVerified"], true);
        let saved = client.tool(
            20,
            "gx_sfc_write",
            json!({"confirm":true,"path":condition_file,
            "template_path":out,"installation_root":root,"transition_edit":{
                "block":"Block.Program.pou","transition_number":0,
                "when":{"and":["X0",{"not":"X6"}]}
            }}),
        );
        assert_eq!(saved["ok"], true, "{saved}");
        assert_eq!(saved["editedBlock"], "Block.Program.pou");
        assert_eq!(saved["editedTransitionNumber"], 0);
        assert_eq!(saved["nativeProjectCompile"]["errors"], 0);
        assert_eq!(saved["nativeProjectCompile"]["warnings"], 0);
        assert_eq!(saved["nativeProjectCompile"]["reopenStatus"], "verified");
        assert_eq!(saved["compiledReadback"], true);
        assert_eq!(
            program_bytes(&condition_file, "Block1.Program.pou"),
            baseline_scan
        );
        assert_eq!(std::fs::read(&out).unwrap(), original_gxw);
        let changed_conditions =
            gxw_reader::sfc::source(&program_bytes(&condition_file, "Block.Program.pou")).unwrap();
        let impact = core.tool(
            52,
            "gx_change_impact",
            json!({"before_path":out,"after_path":condition_file,"program":"Block.Program.pou"}),
        );
        assert_eq!(impact["transitionChanges"]["changed"], true, "{impact}");
        for state in ["S0", "S20"] {
            assert!(
                impact["affectedSteps"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(state)),
                "{impact}"
            );
        }
        assert!(
            impact["retestRecommendations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["kind"] == "sequence"),
            "{impact}"
        );
        let bundle = tmp.path().join("SFC交接.zip");
        let export = core.tool(
            53,
            "gx_handover_export",
            json!({"path":out,"program":"Block.Program.pou","output_path":bundle}),
        );
        assert_eq!(export["evidenceCount"], 2, "{export}");
        let verified = core.tool(
            54,
            "gx_handover_verify",
            json!({"path":bundle,"source_path":out}),
        );
        assert_eq!(verified["sourceMatch"], true, "{verified}");
        assert_eq!(changed_conditions.header, baseline_block.header);
        assert_eq!(changed_conditions.graph, baseline_block.graph);
        assert_eq!(changed_conditions.cache, baseline_block.cache);
        assert_eq!(changed_conditions.tail, baseline_block.tail);
        assert!(changed_conditions.actions == baseline_block.actions);
        assert_eq!(
            changed_conditions.transitions.len(),
            baseline_block.transitions.len()
        );
        for (number, before) in &baseline_block.transitions {
            let after = &changed_conditions.transitions[number];
            assert_eq!(after.name, before.name, "transition {number} registration");
            if *number == 0 {
                assert_eq!(
                    gxw_reader::sfc::body_il(&after.body).unwrap(),
                    "LD X0\nANI X6"
                );
            } else {
                assert_eq!(after.body, before.body, "transition {number} body");
            }
        }
        let unused_transition = tmp.path().join("无效转移编号.gxw");
        let rejected = client.tool(
            21,
            "gx_sfc_write",
            json!({"confirm":true,"path":unused_transition,
            "template_path":out,"installation_root":root,"transition_edit":{
                "block":"Block.Program.pou","transition_number":600,
                "when":"X0"
            }}),
        );
        assert_eq!(rejected["ok"], false, "{rejected}");
        assert!(!unused_transition.exists());
        let scan_transition = tmp.path().join("扫描块转移.gxw");
        let rejected = client.tool(
            22,
            "gx_sfc_write",
            json!({"confirm":true,"path":scan_transition,
            "template_path":out,"installation_root":root,"transition_edit":{
                "block":"Block1.Program.pou","transition_number":0,"when":"X0"
            }}),
        );
        assert_eq!(rejected["ok"], false, "{rejected}");
        assert!(!scan_transition.exists());

        let jump_file = tmp.path().join("定向修改跳转.gxw");
        let before_jump = std::fs::read(&condition_file).unwrap();
        let mut request = json!({"template_path":condition_file,"transition_edit":{
            "block":"Block.Program.pou","transition_number":3,"to":"S20"
        }});
        let draft = core.tool(5, "gx_sfc_write", request.clone());
        assert_eq!(draft["transitionTargetAfter"], "S20", "{draft}");
        let mut by_subfolder = request.clone();
        by_subfolder["installation_root"] = json!(std::path::Path::new(&root).join("GPPW2"));
        let same = core.tool(14, "gx_sfc_write", by_subfolder);
        assert_eq!(
            draft["previewId"], same["previewId"],
            "equivalent installation roots"
        );
        assert_eq!(draft["nativeProcessCount"], 0);
        assert!(!jump_file.exists());
        request["dry_run"] = json!(false);
        request["confirm"] = json!(true);
        request["path"] = json!(jump_file);
        request["installation_root"] = json!(root);
        request["preview_id"] = draft["previewId"].clone();
        request["source_sha256"] = json!("0".repeat(64));
        let stale = core.tool(6, "gx_sfc_write", request.clone());
        assert_eq!(stale["ok"], false, "{stale}");
        assert!(!jump_file.exists());
        request["source_sha256"] = draft["sourceSha256"].clone();
        assert!(
            draft["previewId"].as_str().is_some_and(|id| id.len() == 64),
            "{draft}"
        );
        let mut changed_request = request.clone();
        changed_request["transition_edit"]["when"] = json!("X5");
        let changed = core.tool(9, "gx_sfc_write", changed_request);
        assert_eq!(changed["code"], "stale_preview", "{changed}");
        assert!(!jump_file.exists());
        let saved = core.tool(7, "gx_sfc_write", request);
        assert_eq!(saved["ok"], true, "{saved}");
        assert_eq!(saved["editedTransitionNumber"], 3);
        assert_eq!(saved["transitionTargetBefore"], "S0");
        assert_eq!(saved["transitionTargetAfter"], "S20");
        assert_eq!(saved["nativeProjectCompile"]["errors"], 0);
        assert_eq!(saved["nativeProjectCompile"]["warnings"], 0);
        assert_eq!(saved["nativeProjectCompile"]["reopenStatus"], "verified");
        assert_eq!(saved["compiledReadback"], true);
        assert_eq!(std::fs::read(&condition_file).unwrap(), before_jump);
        assert_eq!(
            program_bytes(&jump_file, "Block1.Program.pou"),
            baseline_scan
        );
        let jump_body = program_bytes(&jump_file, "Block.Program.pou");
        let changed_jump = gxw_reader::sfc::source(&jump_body).unwrap();
        assert_eq!(changed_jump.header, changed_conditions.header);
        assert_eq!(changed_jump.cache, changed_conditions.cache);
        assert_eq!(changed_jump.tail, changed_conditions.tail);
        assert!(changed_jump.actions == changed_conditions.actions);
        assert!(changed_jump.transitions == changed_conditions.transitions);
        assert_eq!(changed_jump.graph.len(), changed_conditions.graph.len());
        assert_eq!(
            changed_jump
                .graph
                .iter()
                .zip(&changed_conditions.graph)
                .filter(|(new, old)| new != old)
                .count(),
            1
        );
        let mut expected =
            gxw_reader::sfc::block(&program_bytes(&condition_file, "Block.Program.pou")).unwrap();
        let edge = expected["transitions"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|edge| edge["transition"] == 3)
            .unwrap();
        assert_eq!(edge["source"], 2);
        assert_eq!(edge["target"], 0);
        assert_eq!(edge["whenIl"], "LD X4");
        edge["target"] = json!(1);
        assert_eq!(gxw_reader::sfc::block(&jump_body).unwrap(), expected);

        let combined_file = tmp.path().join("一起修改目标与条件.gxw");
        let saved = client.tool(
            24,
            "gx_sfc_write",
            json!({"confirm":true,"path":combined_file,
            "template_path":jump_file,"installation_root":root,"transition_edit":{
                "block":"Block.Program.pou","transition_number":3,"to":"S0",
                "when":{"and":["X4",{"not":"X7"}]}
            }}),
        );
        assert_eq!(saved["ok"], true, "{saved}");
        assert_eq!(saved["transitionTargetBefore"], "S20");
        assert_eq!(saved["transitionTargetAfter"], "S0");
        assert_eq!(saved["nativeProjectCompile"]["reopenStatus"], "verified");
        assert_eq!(saved["compiledReadback"], true);
        assert_eq!(
            program_bytes(&combined_file, "Block1.Program.pou"),
            baseline_scan
        );
        let combined =
            gxw_reader::sfc::source(&program_bytes(&combined_file, "Block.Program.pou")).unwrap();
        assert_eq!(combined.graph, changed_conditions.graph);
        assert!(combined.actions == changed_conditions.actions);
        assert_eq!(
            combined.transitions.len(),
            changed_conditions.transitions.len()
        );
        for (number, before) in &changed_conditions.transitions {
            let after = &combined.transitions[number];
            assert_eq!(after.name, before.name, "transition {number} registration");
            if *number == 3 {
                assert_eq!(
                    gxw_reader::sfc::body_il(&after.body).unwrap(),
                    "LD X4\nANI X7"
                );
            } else {
                assert_eq!(after.body, before.body, "transition {number} body");
            }
        }

        let invalid_jump_file = tmp.path().join("无效跳转.gxw");
        for (id, number, destination, error) in
            [(25, 3, "S500", "同一块"), (26, 0, "S30", "单目标跳转")]
        {
            let rejected = client.tool(
                id,
                "gx_sfc_write",
                json!({"confirm":true,"path":invalid_jump_file,
                "template_path":condition_file,"installation_root":root,"transition_edit":{
                    "block":"Block.Program.pou","transition_number":number,"to":destination
                }}),
            );
            assert_eq!(rejected["ok"], false, "{rejected}");
            assert!(
                rejected["error"].as_str().unwrap().contains(error),
                "{rejected}"
            );
            assert!(!invalid_jump_file.exists());
        }
    }
    if let Some(q_dir) = std::env::var_os("GXW_REAL_Q_DIR") {
        let path = std::path::PathBuf::from(&q_dir).join("ChangeMapping_Q_a.gxw");
        let matches = client.tool(
            5,
            "gx_gxw_st_read",
            json!({
                "path":path,"query":"bInitialize","mode":"identifier","limit":1
            }),
        );
        assert_eq!(matches["cpu"], "Q03UDV");
        assert_eq!(matches["totalOccurrences"], 12, "{matches}");
        let core_st = core.tool(
            8,
            "gx_project_read",
            json!({
                "path":path,"query":"bInitialize","mode":"identifier","limit":1
            }),
        );
        assert_eq!(core_st["totalOccurrences"], 12, "{core_st}");
        assert_eq!(
            core_st["sourceSha256"],
            gxw_reader::project::sha(&std::fs::read(&path).unwrap())
        );
        let expired = core.tool(
            11,
            "gx_project_read",
            json!({
                "path":path,"query":"bDifferent","mode":"identifier","cursor":core_st["nextCursor"]
            }),
        );
        assert_eq!(expired["code"], "stale_cursor", "{expired}");
        let next = client.tool(6, "gx_gxw_st_read", json!({
            "path":path,"query":"bInitialize","mode":"identifier","limit":1,"cursor":matches["nextCursor"]
        }));
        assert_eq!(next["ok"], true, "{next}");
        assert_ne!(matches["matches"], next["matches"]);
        for (id, name, cpu, known) in [
            (12, "ChangeMapping_Q_a.gxw", "Q03UDV", 4),
            (13, "MotionControl_JEC_FBs_Q_a.gxw", "Q06UDV", 1),
        ] {
            let path = std::path::PathBuf::from(&q_dir).join(name);
            let before = std::fs::read(&path).unwrap();
            let caps = client.tool(id, "gx_gxw_capabilities", json!({"path":path}));
            assert_eq!(caps["cpu"], cpu, "{caps}");
            let programs = caps["programs"].as_array().unwrap();
            assert_eq!(
                programs
                    .iter()
                    .filter(|p| p["format"] == "structured-text"
                        && p["readStatus"] == "complete"
                        && p["readTool"] == "gx_gxw_st_read")
                    .count(),
                known,
                "{caps}"
            );
            assert!(
                programs.iter().any(|p| p["readStatus"] == "unsupported"),
                "{caps}"
            );
            assert!(
                programs
                    .iter()
                    .all(|p| p["previewTool"].is_null() && p["save"].is_null())
            );
            assert_eq!(std::fs::read(path).unwrap(), before);
        }
    }

    let before = std::fs::read(&out).unwrap();
    let page = client.tool(7, "gx_gxw_patch_preview", json!({"path":out}));
    let timer = page["instructions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["il"] == "OUT T0 K5")
        .unwrap();
    let ops = json!([{"op":"replace","target_id":timer["id"],"il":"OUT T0 K20"}]);
    let review = client.tool(
        8,
        "gx_gxw_patch_preview",
        json!({"path":out,"operations":ops}),
    );
    assert_eq!(review["changes"][0]["removed"], "OUT T0 K5", "{review}");
    let patched = tmp.path().join("审阅另存.gxw");
    let saved = client.tool(
        9,
        "gx_gxw_patch_save",
        json!({"path":out,"output_path":patched,
        "source_sha256":review["sourceSha256"],"preview_id":review["previewId"],
        "operations":ops,"confirm":true,"installation_root":root}),
    );
    assert_eq!(saved["ok"], true, "{saved}");
    assert_eq!(saved["compiledReadback"], true);
    assert_eq!(saved["nativeProjectCompile"]["errors"], 0);
    assert_eq!(saved["nativeProjectCompile"]["warnings"], 0);
    assert_eq!(saved["nativeProjectCompile"]["reopenStatus"], "verified");
    assert_eq!(std::fs::read(&out).unwrap(), before);
    let reopened = client.tool(10, "gx_gxw_open", json!({"path":patched}));
    let bodies = reopened["decodedPrograms"].as_array().unwrap();
    assert_eq!(bodies.len(), 2, "{reopened}");
    assert!(
        bodies.iter().any(|body| body["name"] == "MAIN.Program.pou"
            && body["il"].as_str().unwrap().contains("到时提示")),
        "{reopened}"
    );
    assert!(
        bodies
            .iter()
            .all(|p| p["il"].as_str().unwrap().contains("OUT T0 K20")),
        "{reopened}"
    );
}

#[test]
fn both_profiles_advertise_guarded_writes_and_validate_limits() {
    for profile in [None, Some("legacy")] {
        let mut client = Client::spawn(profile, &[]);
        client.initialize();
        let list = client.request(1, "tools/list", json!({}));
        let schema = |name: &str| {
            &list["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["name"] == name)
                .unwrap()["inputSchema"]
        };
        let spec = schema("gx_sfc_write");
        for key in ["dry_run", "source_sha256", "preview_id"] {
            assert!(spec["properties"][key].is_object());
        }
        assert!(
            !spec["required"]
                .as_array()
                .is_some_and(|a| a.iter().any(|k| k == "path"))
        );
        assert!(schema("gx_build_ladder")["properties"]["compile_native"].is_object());
        for (n, (tool,arguments)) in [
            ("gx_sfc_write",json!({"template_path":"unused.gxw","dry_run":true,"action_edit":{"block":"Block.Program.pou","action_number":0,"il":"LD X0","rungs":[]}})),
            ("gx_build_ladder",json!({"cpu":"FX3U","dry_run":true,"device_comments":{}})),
            ("gx_build_ladder",json!({"cpu":"FX3U","dry_run":true,"device_comments":{"M1":"a".repeat(33)}})),
        ].into_iter().enumerate(){
            let reply=client.request(n as u32+2,"tools/call",json!({"name":tool,"arguments":arguments}));
            assert_eq!(reply["error"]["code"],-32602,"{reply}");
        }
    }
}

#[test]
fn star_invitation_is_optional_localized_and_shared_between_profiles() {
    let dir = tempfile::tempdir().unwrap();
    for (language, profile) in [("zh-CN", Some("legacy")), ("en", None)] {
        let home = dir.path().join(language);
        let status = |profile, disabled| {
            let mut client = Client::spawn(
                profile,
                &[
                    ("GXWORKS2_MCP_HOME", home.to_str().unwrap()),
                    ("GXWORKS2_DISABLE_STAR_PROMPT", disabled),
                    ("GXWORKS2_MCP_LANG", language),
                ],
            );
            client.initialize();
            client.tool(1, "gx_workspace_status", json!({}))["firstRunNotice"].clone()
        };
        assert!(status(profile, "1").is_null());
        assert!(!home.join(".star-prompted").exists());
        let notice = status(profile, "0");
        assert_eq!(notice["language"], language);
        assert_eq!(notice["optional"], true);
        assert!(notice["message"].as_str().unwrap().contains("⭐ Star"));
        assert_eq!(
            notice["repository"],
            "https://github.com/Links2008/gxworks2-mcp"
        );
        assert!(
            status(
                if profile.is_none() {
                    Some("legacy")
                } else {
                    None
                },
                "0"
            )
            .is_null()
        );
    }
}

#[test]
fn first_run_notice_appears_once_and_safety_audit_runs_over_stdio() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let mut client = Client::spawn(
        None,
        &[
            ("GXWORKS2_MCP_HOME", home.to_str().unwrap()),
            ("GXWORKS2_DISABLE_STAR_PROMPT", "0"),
        ],
    );
    client.initialize();
    let first = client.tool(1, "gx_workspace_status", json!({}));
    assert_eq!(first["firstRunNotice"]["once"], true, "{first}");
    assert!(
        first["firstRunNotice"]["repository"]
            .as_str()
            .unwrap()
            .contains("Links2008/gxworks2-mcp")
    );
    let second = client.tool(2, "gx_workspace_status", json!({}));
    assert!(second["firstRunNotice"].is_null(), "{second}");

    let gxw = dir.path().join("audit_case.gxw");
    let built = client.tool(
        3,
        "gx_build_ladder",
        json!({
            "cpu": "FX3U",
            "path": gxw,
            "dry_run": false,
            "confirm": true,
            "compile_native": false,
            "il": "LD X0\nDMOV K70000 D10\nLD X1\nMOV K1 D11\nLD X2\nOUT Y0\nEND"
        }),
    );
    assert_eq!(built["ok"], true, "{built}");
    let audit = client.tool(
        4,
        "gx_safety_audit",
        json!({
            "path": gxw,
            "estop_devices": ["X7"],
            "mutex_pairs": [["Y0", "Y1"]]
        }),
    );
    assert_eq!(audit["ok"], true, "{audit}");
    assert_eq!(audit["passed"], false, "{audit}");
    assert!(audit["checks"]["wordOverlap"].as_u64().unwrap() >= 1);
    assert!(audit["checks"]["estopCoverage"].as_u64().unwrap() >= 1);
    assert!(audit["checks"]["mutexInterlock"].as_u64().unwrap() >= 1);

    // 验证电气 I/O 点表核验与防篡改基线比对
    let io_check = client.tool(
        5,
        "gx_io_table_check",
        json!({
            "path": gxw,
            "io_csv": "软元件,类型,注释\nX0,输出,测试输入\nY0,输出,主轴\n"
        }),
    );
    assert_eq!(io_check["ok"], true, "{io_check}");
    assert_eq!(io_check["consistent"], false, "{io_check}");
    assert_eq!(io_check["counts"]["directionConflicts"], 1);
    assert!(io_check["counts"]["undeclaredInSheet"].as_u64().unwrap() >= 2);

    let gxw_site = dir.path().join("site_tampered.gxw");
    let built_site = client.tool(
        6,
        "gx_build_ladder",
        json!({
            "cpu": "FX3U",
            "path": gxw_site,
            "dry_run": false,
            "confirm": true,
            "compile_native": false,
            "il": "LD X0\nDMOV K70000 D10\nLD X1\nMOV K1 D11\nLD X2\nOR M8000\nOUT Y0\nLD X3\nOUT Y5\nEND"
        }),
    );
    assert_eq!(built_site["ok"], true, "{built_site}");
    let drift = client.tool(
        7,
        "gx_baseline_drift",
        json!({"baseline_path": gxw, "current_path": gxw_site}),
    );
    assert_eq!(drift["ok"], true, "{drift}");
    assert_eq!(drift["drifted"], true, "{drift}");
    assert_eq!(drift["riskLevel"], "high", "{drift}");
    assert!(drift["riskCounts"]["high"].as_u64().unwrap() >= 2);
}

#[test]
fn audit_receipt_reconnect_scope_and_explicit_selection() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("evidence");
    let env = [("GXWORKS2_EVIDENCE_DIR", store.to_str().unwrap())];
    let file = dir.path().join("audit.gxw");
    let other = dir.path().join("copy.gxw");
    let mut c = Client::spawn(None, &env);
    c.initialize();
    let st = c.tool(1, "gx_workspace_status", json!({}));
    assert_eq!(st["serverVersion"], env!("CARGO_PKG_VERSION"));
    assert_eq!(st["toolCount"], 39);
    let result = c.tool(
        2,
        "gx_build_ladder",
        json!({"path":file,"cpu":"FX3U","dry_run":false,"confirm":true,
       "compile_native":false,"il":"LD X0\nOUT Y0\nEND"}),
    );
    assert_eq!(result["ok"], true, "{result}");
    std::fs::copy(&file, &other).unwrap();
    let a = c.tool(
        3,
        "gx_safety_audit",
        json!({"path":file,"estop_devices":["X7"]}),
    );
    assert_eq!(a["persisted"], true, "{a}");
    assert_eq!(a["passed"], false);
    let b = c.tool(
        4,
        "gx_safety_audit",
        json!({"path":file,"estop_devices":["X0"]}),
    );
    assert_eq!(b["passed"], true, "{b}");
    let ambiguous = c.tool(
        5,
        "gx_handover_export",
        json!({"path":file,"output_path":dir.path().join("ambiguous.zip")}),
    );
    assert_eq!(
        ambiguous["auditSummary"]["status"], "not_evaluated",
        "{ambiguous}"
    );
    let io=c.tool(6,"gx_io_table_check",json!({"path":file,"io_csv":"device,direction\nX0,input\nY0,output\nY1,output","spare_devices":["Y1"]}));
    assert_eq!(io["consistent"], true, "{io}");
    drop(c);
    let mut c = Client::spawn(None, &env);
    c.initialize();
    let zip = dir.path().join("receipt.zip");
    let id = &a["archiveEvidenceId"];
    let out = c.tool(
        1,
        "gx_handover_export",
        json!({"path":file,"output_path":zip,"evidence_ids":[id]}),
    );
    assert_eq!(out["auditSummary"]["status"], "failed", "{out}");
    let check = c.tool(
        2,
        "gx_handover_verify",
        json!({"path":zip,"source_path":file}),
    );
    assert_eq!(check["ok"], true, "{check}");
    assert_eq!(check["sourceMatch"], true);
    assert_eq!(check["auditSummary"]["passed"], false);
    for (i, source) in [&other, &file].iter().enumerate() {
        if i == 1 {
            std::fs::write(store.join(format!("{}.json", id.as_str().unwrap())), b"{}").unwrap();
        }
        let target = dir.path().join("refused.zip");
        let r = c.request(
            3 + i as u32,
            "tools/call",
            json!({"name":"gx_handover_export","arguments":{
           "path":source,"output_path":target,"evidence_ids":[id]}}),
        );
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert!(!target.exists());
    }
}
