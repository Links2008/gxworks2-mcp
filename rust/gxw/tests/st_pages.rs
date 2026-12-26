use cfb::CompoundFile;
use gxw_reader::call;
use serde_json::{json, Value};
use std::{
    fs,
    io::{Cursor, Write},
    path::Path,
};
use tempfile::tempdir;

fn w(data: &mut Vec<u8>, n: usize) {
    data.extend((n as u32).to_le_bytes())
}
fn text(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain(Some(0))
        .flat_map(u16::to_le_bytes)
        .collect()
}
fn field(b: &mut Vec<u8>, s: &str) {
    let s = text(s);
    w(b, s.len() / 2);
    b.extend(s)
}
fn frame(s: &str) -> Vec<u8> {
    let mut b = vec![];
    field(&mut b, "标题");
    field(&mut b, "");
    let mut header = [0; 42];
    header[..26].copy_from_slice(&[
        1, 0, 10, 0, 0, 0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 225, 7, 2, 0,
    ]);
    b.extend(header);
    b.push(193);
    let body = text(s);
    for n in [body.len() + 16, body.len() + 16, 1, body.len() / 2] {
        w(&mut b, n)
    }
    b.extend(body);
    b.extend([0; 28]);
    b
}
fn cfb(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut c = CompoundFile::create(Cursor::new(vec![])).unwrap();
    for (name, raw) in entries {
        c.create_stream(name).unwrap().write_all(raw).unwrap()
    }
    c.into_inner().into_inner()
}
fn write_sample(path: &Path, body: &str, allow: bool) {
    let mut prj = vec![];
    for s in ["project", "Q03UDV", "language"] {
        field(&mut prj, s)
    }
    prj.extend([0; 42]);
    w(&mut prj, 936);
    let hdb = cfb(&[
        ("1", prj),
        ("2", frame(body)),
        ("3", frame("Secret := 8;")),
        ("4", vec![3, 0, 0]),
    ]);
    let mut list = String::new();
    let mut perms = String::new();
    for (id, name) in [
        (1, "sample.prj"),
        (2, "Main.Program.pou"),
        (3, "Private.Program.pou"),
        (4, "Diagram.Program.pou"),
    ] {
        list.push_str(&format!(
            "<row><iID>{id}</iID><szName>{name}</szName><bScrapFlag>false</bScrapFlag></row>"
        ));
        perms.push_str(&format!("<row><iProjectdataID>{id}</iProjectdataID><bScrapFlag>false</bScrapFlag><bDataView>true</bDataView><bListViewPermission>true</bListViewPermission><bReadPermission>{}</bReadPermission></row>",allow&&id!=3));
    }
    let outer=cfb(&[("projectlist.xml",b"<diff><DSPROJECT><row><iID>1</iID><bUserManage>false</bUserManage></row></DSPROJECT></diff>".to_vec()),
        ("projectdatalist.xml",format!("<diff><DSPROJECTDATA>{list}</DSPROJECTDATA></diff>").into_bytes()),
        ("dataprotection.xml",format!("<diff><DSPROJECTDATAPROTECTION>{perms}</DSPROJECTDATAPROTECTION></diff>").into_bytes()),("_hdb",hdb)]);
    fs::write(path, outer).unwrap();
}
fn tool(n: &str, args: Value) -> Value {
    call(n, &args).unwrap().unwrap()
}
#[test]
fn review_respects_permissions_and_st_lexical_boundaries() {
    let tmp = tempdir().unwrap();
    let file = tmp.path().join("mixed.gxw");
    write_sample(
        &file,
        "D10 := X0; // D10\n(* X0 *) Msg := 'D10';\nY0 := D10;",
        true,
    );
    let v = tool("gx_project_xref", json!({"path":file,"device":"D10"}));
    assert_eq!(v["counts"], json!({"lexical":2}), "{v}");
    assert_eq!(v["references"][1]["line"], 3);
    assert_eq!(v["coverage"]["hasIndexGaps"], true);
    let s = tool("gx_project_scan", json!({"path":file}));
    assert_eq!(s["blocks"][1]["status"], "restricted");
    assert!(!s.to_string().contains("Secret"));
    write_sample(&file, "D10 := D10;", false);
    let v = tool("gx_project_xref", json!({"path":file}));
    assert_eq!(v["total"], 0);
    assert_eq!(v["coverage"]["completeBlocks"], 0);
}
#[test]
fn positions_and_continuation_are_bound_to_original_contents() {
    let tmp = tempdir().unwrap();
    let file = tmp.path().join("中文.gxw");
    let body="Run := RunFast; RUN := Run;\r\n(* Run\r\n (* Run *) Run *)\r\nNote := 'x$'Run'; // Run\r\nRun := 1; 中文 := 中文;";
    write_sample(&file, body, true);
    let mut args = json!({"path":file,"query":"run","mode":"identifier","limit":2});
    let a = tool("gx_gxw_st_read", args.clone());
    assert_eq!(a["totalOccurrences"], 4, "{a}");
    assert_eq!(a["skippedPrograms"][0]["status"], "protected");
    assert_eq!(a["skippedPrograms"][1]["status"], "unsupported");
    args["cursor"] = a["nextCursor"].clone();
    let b = tool("gx_gxw_st_read", args.clone());
    assert_eq!(b["matches"][0]["line"], 1);
    assert_eq!(b["matches"][0]["column"], 24);
    assert!(b["nextCursor"].is_null());
    let cn = tool(
        "gx_gxw_st_read",
        json!({"path":file,"query":"中文","mode":"identifier"}),
    );
    assert_eq!(cn["totalOccurrences"], 2);
    let forbidden = tool(
        "gx_gxw_st_read",
        json!({"path":file,"program":"Private.Program.pou"}),
    );
    assert_eq!(forbidden["ok"], false);
    assert!(!forbidden.to_string().contains("Secret"));
    write_sample(&file, "Run := 2;", true);
    assert_eq!(tool("gx_gxw_st_read", args)["code"], "stale_cursor");
}
#[test]
fn exact_changes_and_paging_check_both_files() {
    let tmp = tempdir().unwrap();
    let a = tmp.path().join("a.gxw");
    let b = tmp.path().join("b.gxw");
    write_sample(&a, "A;\r\nB;\r\nC;", true);
    write_sample(&b, "A;\r\nD;\r\nE;", true);
    let mut args = json!({"before_path":a,"after_path":b,"program":"Main.Program.pou","limit":1});
    let first = tool("gx_gxw_st_compare", args.clone());
    assert_eq!(first["status"], "modified", "{first}");
    assert_eq!(first["changes"][0]["beforeText"], "B;\r\n");
    args["cursor"] = first["nextCursor"].clone();
    assert_eq!(
        tool("gx_gxw_st_compare", args.clone())["changes"][0]["afterLine"],
        3
    );
    write_sample(&b, "A := 1;", false);
    assert_eq!(
        tool("gx_gxw_st_compare", args.clone())["code"],
        "stale_cursor"
    );
    args.as_object_mut().unwrap().remove("cursor");
    let hidden = tool("gx_gxw_st_compare", args);
    assert_eq!(hidden["status"], "unavailable");
    assert!(hidden["changes"].as_array().unwrap().is_empty());
}
