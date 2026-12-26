//! Isolated GX Works2 1.620 project operations. ABI declarations follow the
//! original native adapter and local type library. See third-party/README.md.
use crate::{
    checked_file,
    fingerprints::{COMPILER_ADAPTER, GX_WORKS2_VERSION, PROJECT_OPERATION, WORKSPACE},
    win::{self, P},
    Result,
};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    fs, mem,
    path::Path,
    ptr, thread,
    time::{Duration, Instant},
};

#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Id([u32; 12]);
#[repr(C)]
struct App {
    kind: i32,
    language: P,
    page: u32,
    project_page: u32,
    series: u32,
    kind_id: u32,
    references: u32,
}
#[repr(C)]
struct Project {
    cpu: P,
    name: P,
    extra: P,
    kind: i32,
    mode: i32,
}
#[repr(C)]
struct BuildInit {
    dir: P,
    id: Id,
}
#[repr(C)]
#[derive(Default)]
struct Attributes {
    id: i32,
    name: P,
    created: i32,
    crypto: i32,
    attribute: i32,
    managed: i32,
    cpu: P,
    title: P,
    mode: i32,
}
const _: () = {
    assert!(mem::size_of::<App>() == 28);
    assert!(mem::size_of::<Id>() == 48);
    assert!(mem::size_of::<Attributes>() == 36);
};
macro_rules! call {
    ($object:expr,$offset:literal,$name:literal $(,$t:ty=>$arg:expr)* $(,)?) => {{
        let object=$object;
        let mut code=0i32;
        let hr=unsafe{
            let f:unsafe extern "system" fn(P,$($t,)* *mut i32)->i32=mem::transmute(win::slot(object,$offset)?);
            f(object,$($arg,)* &mut code)
        };
        win::check($name,hr,code)
    }}
}
macro_rules! direct {
    ($object:expr,$offset:literal,$name:literal $(,$t:ty=>$arg:expr)* $(,)?) => {{
        let object=$object;
        let hr=unsafe{
            let f:unsafe extern "system" fn(P,$($t),*)->i32=mem::transmute(win::slot(object,$offset)?);
            f(object,$($arg),*)
        };
        win::check($name,hr,0)
    }}
}
fn children(ws: P, id: Id) -> Result<Vec<Id>> {
    let mut count = 0;
    call!(ws,24,"ChildCount",Id=>id,*mut i32=>&mut count)?;
    if !(0..=1024).contains(&count) {
        return Err("子对象数量超界".into());
    }
    let mut out = vec![Id::default(); count as usize];
    if count > 0 {
        call!(ws,44,"ChildList",Id=>id,*mut i32=>&mut count,*mut Id=>out.as_mut_ptr())?;
        if count < 0 || count as usize > out.len() {
            return Err("子对象数量改变".into());
        }
        out.truncate(count as usize);
    }
    Ok(out)
}
#[derive(Serialize)]
struct Report {
    kind: i32,
    code: i32,
    name: String,
    step: i32,
    arguments: Vec<String>,
}
impl Report {
    fn rejected(&self) -> bool {
        self.kind == 2 || (self.kind == 1 && self.code == 32)
    }
}
fn poll(compiler: P, checking: bool, ladder: bool) -> Result<Vec<Report>> {
    let offset = if !checking && !ladder { 168 } else { 40 };
    let mut reports = Vec::new();
    let timeout = match std::env::var("GXWORKS2_NATIVE_TIMEOUT_SECS") {
        Ok(s) => s
            .parse::<u64>()
            .ok()
            .filter(|n| (5..=300).contains(n))
            .ok_or("原生编译超时须为 5 至 300 秒")?,
        Err(std::env::VarError::NotPresent) => 60,
        Err(_) => return Err("原生编译超时配置编码无效".into()),
    };
    let deadline = Instant::now() + Duration::from_secs(timeout);
    while Instant::now() < deadline {
        win::pump();
        let (mut pct, mut n, mut code) = (0, 0, 0);
        let mut raw: P = ptr::null_mut();
        let hr = unsafe {
            let f: unsafe extern "system" fn(P, *mut i32, *mut i32, *mut P, *mut i32) -> i32 =
                mem::transmute(win::slot(compiler, offset)?);
            f(compiler, &mut pct, &mut n, &mut raw, &mut code)
        };
        win::check("Progress", hr, code)?;
        if !(0..=100).contains(&pct)
            || n < 0
            || n as usize + reports.len() > 1000
            || (n > 0 && raw.is_null())
        {
            return Err("原生诊断数量或进度超界".into());
        }
        for i in 0..n as usize {
            unsafe {
                let row = raw.cast::<u8>().add(i * 100);
                let list = *row.add(96).cast::<P>();
                let mut arguments = Vec::new();
                if !list.is_null() {
                    let values = *list.cast::<*const P>();
                    let len = *list.cast::<u8>().add(4).cast::<i32>();
                    if !(0..=128).contains(&len) || (len > 0 && values.is_null()) {
                        return Err("诊断参数超界".into());
                    }
                    for j in 0..len as usize {
                        arguments.push(win::text(*values.add(j))?);
                    }
                }
                reports.push(Report {
                    kind: *row.cast(),
                    code: *row.add(4).cast(),
                    step: *row.add(72).cast(),
                    name: win::text(*row.add(8).cast())?,
                    arguments,
                });
            }
        }
        if pct == 100 {
            let rejected = reports.iter().any(Report::rejected);
            // Let the caller attach both ladder and SFC diagnostics to the receipt.
            if rejected || (ladder && !checking) {
                return Ok(reports);
            }
            let ends: Vec<_> = reports
                .iter()
                .filter(|r| r.kind == 1 && r.code == if checking { 0x23 } else { 0x104 })
                .collect();
            if ends.len() != 1 {
                return Err("原生诊断缺少完成记录".into());
            }
            if checking {
                let args = &ends[0].arguments;
                if args.len() != 2
                    || args[0].parse::<i32>() != Ok(0)
                    || args[1].parse::<usize>()
                        != Ok(reports.iter().filter(|r| r.kind == 3).count())
                {
                    return Err("原生诊断计数不完整".into());
                }
            }
            return Ok(reports);
        }
        thread::sleep(Duration::from_millis(10));
    }
    Err("原生检查未在时限内完成".into())
}
pub struct Body {
    pub action: bool,
    pub number: i32,
    pub data: Vec<u8>,
}
pub struct Block {
    pub name: String,
    pub change: BlockChange,
}
pub enum BlockChange {
    Rebuild {
        graph: Vec<u8>,
        bodies: Vec<Body>,
    },
    EditExisting {
        graph: Option<Vec<u8>>,
        body: Option<Body>,
    },
}
fn put(ws: P, id: Id, data: &[u8]) -> Result<()> {
    if !(4..=1_048_576).contains(&data.len())
        || u32::from_le_bytes(data[..4].try_into().unwrap()) as usize != data.len()
    {
        return Err("原生程序体长度无效".into());
    }
    let mut n = data.len() as i32;
    call!(ws,1688,"WriteBody",Id=>id,i32=>n,*const u8=>data.as_ptr())?;
    let mut check = vec![0; data.len()];
    call!(ws,1692,"ReadBody",Id=>id,*mut i32=>&mut n,*mut u8=>check.as_mut_ptr())?;
    if n != data.len() as i32 || check != data {
        return Err("原生程序体读回不一致".into());
    }
    call!(ws,68,"Edited",Id=>id,i32=>1)?;
    call!(ws,1560,"CompileChanged",Id=>id,i32=>1)
}

fn put_child(ws: P, owner: Id, child: &Body) -> Result<()> {
    let mut zoom = Id::default();
    call!(ws,3004,"GetZoom",Id=>owner,i32=>if child.action{2}else{1},i32=>child.number,*mut Id=>&mut zoom)?;
    if zoom.0 == [0; 12] {
        return Err("未找到已注册的原生子对象".into());
    }
    put(ws, zoom, &child.data)
}

fn put_graph(ws: P, project: Id, name: P, graph: &[u8]) -> Result<()> {
    let mut body = Id::default();
    call!(ws,1784,"FindBody",Id=>project,i32=>32,P=>name,*mut Id=>&mut body)?;
    put(ws, body, graph)
}

fn edit(ws: P, id: Id, blocks: &[Block], strings: &mut win::Strings) -> Result<()> {
    for block in blocks {
        let mut owner = Id::default();
        let mut kind = 0;
        let name = strings.add(&block.name)?;
        call!(ws,1784,"FindOwner",Id=>id,i32=>26,P=>name,*mut Id=>&mut owner)?;
        call!(ws,48,"OwnerType",Id=>owner,*mut i32=>&mut kind)?;
        if kind != 60 {
            return Err("目标不是原生 SFC 块".into());
        }
        let (graph, bodies) = match &block.change {
            BlockChange::Rebuild { graph, bodies } => (graph, bodies),
            BlockChange::EditExisting { graph, body } => {
                if let Some(graph) = graph {
                    put_graph(ws, id, name, graph)?;
                }
                if let Some(child) = body {
                    put_child(ws, owner, child)?;
                }
                continue;
            }
        };
        for i in 0..1024 {
            let mut found = false;
            for child in children(ws, owner)? {
                call!(ws,48,"ChildType",Id=>child,*mut i32=>&mut kind)?;
                if matches!(kind, 62 | 66 | 68) {
                    call!(ws,20,"RemoveChild",Id=>child)?;
                    found = true;
                    break;
                }
            }
            if !found {
                break;
            }
            if i == 1023 {
                return Err("子对象清理超界".into());
            }
        }
        put_graph(ws, id, name, graph)?;
        for child in bodies {
            let mut created = Id::default();
            call!(ws,3000,"CreateZoom",Id=>owner,i32=>if child.action{0}else{1},i32=>child.number,*mut Id=>&mut created)?;
            put_child(ws, owner, child)?;
        }
    }
    Ok(())
}

// Never reuse or remove a PID directory left by another GX process.
fn claim_workspace(owned: &Path, receipt: &mut Value) -> Result<()> {
    fs::create_dir(owned).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            receipt["workspacePidCollision"] = true.into();
        }
        format!("原生临时目录：{e}")
    })
}

#[test]
fn existing_workspace_is_never_claimed() {
    let cwd = std::env::current_dir().unwrap();
    let mut receipt = json!({});
    assert!(claim_workspace(&cwd, &mut receipt).is_err());
    assert_eq!(receipt["workspacePidCollision"], true);
    assert!(cwd.is_dir());
}

// Stop only this private request, at a boundary between GX calls. A
// compilation rejection, incomplete output or cleanup error is never retried.
pub(crate) fn external_check(expected: &Value, receipt: &mut Value) -> Result<()> {
    let current = crate::activity::snapshot()?;
    if current.conflict().is_some() || (!expected.is_null() && expected != &json!(current.editors))
    {
        receipt["workspaceExternalTransition"] = true.into();
        return Err("外部 GX 组件发生切换，已让出本次独立编译".into());
    }
    Ok(())
}

pub fn run(
    root: &Path,
    dir: &Path,
    blocks: Option<&[Block]>,
    reopen: bool,
    receipt: &mut Value,
    expected: &Value,
) -> Result<()> {
    external_check(expected, receipt)?;
    let ws_dll = root.join(WORKSPACE.path);
    let op_dll = root.join(PROJECT_OPERATION.path);
    let build_dll = root.join(COMPILER_ADAPTER.path);
    checked_file(&ws_dll, WORKSPACE.sha256)?;
    checked_file(&op_dll, PROJECT_OPERATION.sha256)?;
    checked_file(&build_dll, COMPILER_ADAPTER.sha256)?;
    receipt["workspaceVersion"] = GX_WORKS2_VERSION.into();
    let ladder = blocks.is_none();
    let local = std::env::var_os("LOCALAPPDATA").ok_or("缺少 LOCALAPPDATA")?;
    let base = Path::new(&local).join("MITSUBISHI/SWnDN-GPPW2/Project/DZTempData");
    fs::create_dir_all(&base).map_err(|e| e.to_string())?;
    let owned = base.join(std::process::id().to_string());
    claim_workspace(&owned, receipt)?;
    fs::write(
        owned.join("gxworks2-mcp-owner.txt"),
        dir.to_str().ok_or("临时目录名称无效")?,
    )
    .map_err(|e| e.to_string())?;
    fs::write(
        dir.join("native-temp-path.txt"),
        owned.to_str().ok_or("临时目录名称无效")?,
    )
    .map_err(|e| e.to_string())?;
    win::dll_dir(ws_dll.parent().ok_or("原生工作区路径无效")?)?;
    external_check(expected, receipt)?;
    win::initialize()?;
    // This worker serves one request, then exits without COM teardown. In/out
    // BSTRs may be replaced by the vendor. Never free the original pointers
    // after handing them to COM, including on early returns.
    let mut strings = mem::ManuallyDrop::new(win::Strings::new());
    let init = Instant::now();
    let nav = win::create(
        "0bf65a7e-5f7d-4c34-927a-a24ef88a7c8a",
        "00020400-0000-0000-c000-000000000046",
    )?;
    direct!(nav, 28, "Navigator.Initialize")?;
    let mut extra = strings.add("")?;
    let mut app = App {
        kind: 1,
        language: strings.add("SimpleChinese")?,
        page: 936,
        project_page: 936,
        series: 0,
        kind_id: 0,
        references: 80000,
    };
    call!(nav,400,"Application",*mut App=>&mut app,*mut P=>&mut extra)?;
    app.kind = -1;
    direct!(nav,348,"Support",i32=>1,*mut App=>&mut app,i32=>1)?;
    direct!(nav,360,"ParameterVersion",i32=>59,i32=>0)?;
    let ws = win::create(
        "97de49af-71ee-4f89-b6c3-f8bc47b6f5ad",
        "a5421505-a3a7-4614-8b3e-086afa94c770",
    )?;
    win::verify_loaded(&ws_dll)?;
    let inside = win::query(ws, "2a4da64f-0505-4b64-9414-e5c97594ba51")?;
    call!(inside,16,"SetNavigator",P=>nav)?;
    // The workspace requires an offline communication metadata object. Never open its transport.
    let comm = win::create(
        "98651bdf-9fc8-4a3e-abd3-69892b52a82c",
        "59313063-9d27-4f30-acb6-4e662fffa9ef",
    )?;
    let ci = win::query(comm, "a1b152dd-01e5-4764-893b-91ed0759ef35")?;
    call!(ci,12,"CommNavigator",P=>nav)?;
    call!(ci,32,"CommWorkspace",P=>ws)?;
    call!(inside,36,"SetComm",P=>comm)?;
    call!(ws,3556,"Display",i32=>1)?;
    call!(ws,4288,"MFCMode",i32=>1)?;
    call!(ws, 28, "Workspace.Initialize")?;
    let mut f = ptr::null_mut();
    call!(ws,32,"Common",i32=>0x10003,*mut P=>&mut f)?;
    direct!(ws,4828,"OperationSetting",i32=>2)?;
    call!(ws,32,"Operations",i32=>0x10000,*mut P=>&mut f)?;
    let op = win::query(f, "d4368a41-d713-4013-86f3-9ea1a3922930")?;
    win::verify_loaded(&op_dll)?;
    let mut timings = json!({"initialize":init.elapsed().as_millis() as u64});
    let opening = Instant::now();
    let home_path = dir.join("workspace");
    fs::create_dir(&home_path).map_err(|e| e.to_string())?;
    let home = strings.add(&format!("{}\\", home_path.display()))?;
    let space = strings.add("isolated")?;
    let input = strings.add(dir.join("input.gxw").to_str().ok_or("工程路径无效")?)?;
    let mut name = ptr::null_mut();
    call!(op,424,"ProjectName",P=>input,*mut P=>&mut name)?;
    let project_name = unsafe { win::text(name)? };
    if project_name.is_empty()
        || project_name.contains(['/', '\\', ':', '\0'])
        || project_name == "."
        || project_name == ".."
    {
        return Err("原生工程名无效".into());
    }
    external_check(expected, receipt)?;
    call!(op,416,"Import",P=>home,P=>space,P=>name,P=>input)?;
    external_check(expected, receipt)?;
    timings["importOnly"] = (opening.elapsed().as_millis() as u64).into();
    let open_only = Instant::now();
    let imported = home_path.join("isolated").join(project_name);
    let imported_arg = strings.add(&format!("{}\\", imported.display()))?;
    if fs::metadata(imported.join("Project.gd2"))
        .map(|m| m.len())
        .unwrap_or(0)
        == 0
    {
        call!(op,448,"CreateProjectHash",P=>imported_arg)?;
    }
    let mut attr = Attributes::default();
    call!(op,408,"Attributes",P=>home,P=>space,P=>name,*mut Attributes=>&mut attr)?;
    let model = unsafe { win::text(attr.cpu)? };
    // Keep the imported, native project type. SFC stays on its original profile.
    if model != "FX3U/FX3UC"
        && !(ladder
            && matches!(
                model.as_str(),
                "FX2N/FX2NC" | "FX3G" | "Q03UDV" | "Q04UDV" | "Q06UDV" | "Q13UDV" | "Q26UDV"
            ))
    {
        return Err("原生 CPU 不匹配".into());
    }
    direct!(nav,344,"Controller",i32=>0x1fffff,i32=>1)?;
    let mut language = strings.add("SimpleChinese")?;
    let mut cpu = strings.add(&model)?;
    direct!(nav,76,"Language",*mut P=>&mut language,i32=>1)?;
    direct!(nav,40,"CPU",*mut P=>&mut cpu,i32=>1)?;
    let mut reserved = Id::default();
    let mut project = Project {
        cpu,
        name: strings.add("")?,
        extra: strings.add("")?,
        kind: 3,
        mode: -1,
    };
    call!(nav,288,"Reserve",P=>ptr::null_mut(),*mut Project=>&mut project,*mut Id=>&mut reserved)?;
    call!(inside,12,"Reserved",*mut Id=>&mut reserved)?;
    let mut id = Id::default();
    call!(op,340,"Open",i32=>1,P=>home,P=>space,P=>name,i32=>-1,u32=>16,i32=>0,*mut Id=>&mut id)?;
    timings["importOpen"] = (opening.elapsed().as_millis() as u64).into();
    timings["openOnly"] = (open_only.elapsed().as_millis() as u64).into();
    external_check(expected, receipt)?;
    if reopen {
        fs::copy(imported.join("_hdb"), dir.join("opened-hdb.bin")).map_err(|e| e.to_string())?;
        receipt["timingsMs"] = timings;
        receipt["opened"] = true.into();
        return Ok(());
    }
    let edited = Instant::now();
    if let Some(blocks) = blocks {
        edit(ws, id, blocks, &mut strings)?;
    }
    timings["edit"] = (edited.elapsed().as_millis() as u64).into();
    receipt["stage"] = "compile".into();
    receipt["compileStatus"] = "failed".into();
    let building = Instant::now();
    call!(ws,2560,"Compiler",Id=>id,i32=>0x10001,*mut P=>&mut f)?;
    let compiler = win::query(f, "99db1d02-f474-430d-bc1f-03abf0c7064b")?;
    win::verify_loaded(&build_dll)?;
    if ladder {
        let build_dir = dir.join("compiler");
        fs::create_dir(&build_dir).map_err(|e| e.to_string())?;
        direct_build(
            compiler,
            id,
            strings.add(build_dir.to_str().ok_or("编译目录无效")?)?,
        )?;
    } else {
        call!(compiler, 156, "ChangeSFCProgram")?;
    }
    let compile_reports = poll(compiler, false, ladder)?;
    let rejected = compile_reports.iter().any(Report::rejected);
    receipt["compileReports"] = json!(compile_reports);
    if rejected {
        receipt["compileStatus"] = "rejected".into();
        return Err("GX Works2 原生编译拒绝".into());
    }
    receipt["compileStatus"] = "accepted".into();
    timings["compile"] = (building.elapsed().as_millis() as u64).into();
    receipt["stage"] = "check".into();
    receipt["checkStatus"] = "failed".into();
    let checking = Instant::now();
    let mut resources = Id::default();
    call!(ws,1736,"UpdateCode",Id=>id)?;
    call!(ws,36,"Resources",Id=>id,i32=>7,*mut Id=>&mut resources)?;
    let targets = children(ws, resources)?;
    if targets.len() != 1 {
        return Err("目前仅验证单 MAIN 资源".into());
    }
    call!(ws,2560,"ResourceCompiler",Id=>targets[0],i32=>0x10001,*mut P=>&mut f)?;
    let rc = win::query(f, "99db1d02-f474-430d-bc1f-03abf0c7064b")?;
    call!(rc,180,"ProgramCheck",Id=>targets[0],i32=>-1)?;
    let checks = poll(rc, true, ladder)?;
    receipt["errors"] = json!(checks.iter().filter(|r| r.kind == 2).count());
    receipt["warnings"] = json!(checks.iter().filter(|r| r.kind == 3).count());
    let rejected = checks.iter().any(Report::rejected);
    receipt["checkReports"] = json!(checks);
    if rejected {
        receipt["checkStatus"] = "rejected".into();
        return Err("GX Works2 原生程序检查拒绝".into());
    }
    timings["check"] = (checking.elapsed().as_millis() as u64).into();
    receipt["checkStatus"] = "accepted".into();
    external_check(expected, receipt)?;
    receipt["stage"] = "save".into();
    receipt["saveStatus"] = "failed".into();
    let saving = Instant::now();
    call!(op,24,"Save",P=>home,P=>space,P=>name,u32=>0,Id=>id,i32=>0)?;
    timings["saveOnly"] = (saving.elapsed().as_millis() as u64).into();
    let hashing = Instant::now();
    call!(op,448,"FinalizeProjectHash",P=>imported_arg)?;
    timings["hashOnly"] = (hashing.elapsed().as_millis() as u64).into();
    timings["save"] = (saving.elapsed().as_millis() as u64).into();
    external_check(expected, receipt)?;
    let export = Instant::now();
    let output = strings.add(dir.join("output.gxw").to_str().ok_or("导出路径无效")?)?;
    call!(op,420,"Export",P=>home,P=>space,P=>name,P=>output,i32=>3,i32=>0,u32=>0)?;
    timings["export"] = (export.elapsed().as_millis() as u64).into();
    receipt["saveStatus"] = "saved".into();
    receipt["timingsMs"] = timings;
    Ok(())
}
fn direct_build(compiler: P, id: Id, dir: P) -> Result<()> {
    call!(compiler,236,"ToBackward",i32=>1)?;
    call!(compiler,16,"Compiler.Initialize",BuildInit=>BuildInit{dir,id})?;
    call!(compiler, 132, "PrepareBuildData")?;
    call!(compiler,28,"Build",i32=>0,i32=>-1)
}
