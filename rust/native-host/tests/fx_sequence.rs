use gxw_reader::{project::Project, tokens};
use serde_json::json;
use std::path::Path;

fn check(path: &Path, il: &str) -> Result<(), String> {
    let root = std::env::var("GXWORKS2_LADDER_NATIVE_TEST_ROOT").unwrap();
    let v=gx_native_host::call("gx_build_ladder",&json!({"path":path,"cpu":"FX3U","il":il,"device_comments":{"X0":"启动按钮","X1":"工位一到位","X10":"检测信号","Y0":"一轴脉冲","M60":"循环结束","S20":"一号工位","S49":"二号工位就绪","D100":"配方起始地址","D200":"配方缓存"},"confirm":true,"installation_root":root})).unwrap()?;
    if v["compiledReadback"] != true || v["nativeProjectCompile"]["reopenStatus"] != "verified" {
        return Err(v.to_string());
    }
    let mut p = Project::open(path.to_str().unwrap())?;
    let comments = gxw_reader::qcd::read(&mut p)?;
    assert_eq!(comments["X10"], "检测信号");
    assert_eq!(comments.len(), 9);
    for name in ["MAIN.Program.pou", "MAIN.res"] {
        let entry = p.entries.iter().find(|e| e.name == name).unwrap().clone();
        let raw = p.payload(&entry)?;
        let read = if name == "MAIN.res" {
            tokens::main_res(&raw, &p.cpu, &p.encoding)
        } else {
            tokens::pou(&raw, &p.cpu, &p.encoding)
        };
        // The compiler normalizes CRLF. Keep comparing the full instruction text.
        if read["il"] != il.replace("\r\n", "\n") {
            return Err(format!("{name} {read}"));
        }
        if name == "MAIN.res" && il.contains("OUT M1536") {
            for token in [
                &[3, 32, 3, 5, 144, 255, 5, 5][..],
                &[4, 32, 2, 4, 5, 144, 0, 6, 5],
                &[4, 35, 2, 4, 5, 144, 208, 7, 5],
                &[4, 36, 2, 4, 5, 144, 208, 7, 5],
                &[4, 35, 2, 4, 5, 144, 148, 32, 5],
            ] {
                assert!(
                    raw.windows(token.len()).any(|s| s == token),
                    "missing header {token:?}"
                );
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "local GX Works2 FX compile-only acceptance. Never connects to a PLC"]
fn sequence_native_forms() {
    let tmp = tempfile::tempdir().unwrap();
    let mut bad = vec![];
    for (case,il) in [
        ("sequence","LD M8002\nSET S0\nSTL S0\nLD X0\nOUT S20\nSTL S20\nOUT Y0\nRET\nEND"),
        ("contacts","LD X0\nDMOV H12345 D12\nLD M2000\nOUT M10\nLD M8340\nOUT M11\nLDI M8350\nAND M8340\nOUT M12\nLD M8002\nOUT M13\nEND"),
        ("contact_bounds","LD M1535\nAND M1536\nANI M7679\nOR M8000\nORI M8255\nOUT M20\nLD M8256\nAND M8511\nOR M2000\nORI M8340\nOUT M21\nEND"),
        ("relays","LD X0\nOUT M1535\nLD X1\nOUT M1536\nLD X2\nSET M2000\nLD X3\nRST M2000\nLD M8029\nSET M8340\nEND"),
        ("indices","LD X0\nMOV K4M0 D10Z0\nLD X1\nMOV D100Z0 K4M32\nEND"),
        ("pulse","LD X0\nDPLSY K40000 K123456 Y0\nLD X1\nDPLSR K45000 K765432 K500 Y1\nEND"),
        ("modules","LD X4\nFROM K0 K1 D400 K2\nLD X5\nTO K0 K2 D410 K2\nLD X0\nDFROM K0 K1 D200 K1\nLD X1\nDTO K0 K2 D210 K1\nLD X2\nBMOV D200 D300 K8\nLD X3\nFMOV K0 D220 K10\nEND"),
        ("home","LD X0\nDZRN K40000 K500 X4 Y0\nLD X1\nDSZR X2 X3 Y1 Y5\nEND"),
        ("merge",include_str!("fixtures/fx-parallel.il").trim()),
    ]{
        let test=check(&tmp.path().join(format!("{case}.gxw")),il);
        println!("{case}: {test:?}");
        if test.is_err(){bad.push(case);}
    }
    assert!(bad.is_empty(), "{bad:?}");
}
