use crate::{
    win::{self, Library, P},
    workspace::{self, Block, BlockChange, Body},
    Result,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::{mem, path::Path};

macro_rules! export {
    ($lib:expr, $name:ident, $($ty:ty),* => $ret:ty) => {{
        let address=$lib.export(concat!(stringify!($name),"\0").as_bytes())?;
        unsafe{mem::transmute::<P,unsafe extern "C" fn($($ty),*)->$ret>(address)}
    }}
}
fn code(label: &str, status: u32, detail: i16) -> Result<()> {
    if status != 0 || detail != 0 {
        Err(format!("{label}:{status:08X}:{detail}"))
    } else {
        Ok(())
    }
}
fn bytes(value: &Value) -> Result<Vec<u8>> {
    let input = value.as_str().ok_or("缺少 base64 字段")?;
    if input.len() > 87376 {
        return Err("字节串超界".into());
    }
    let out = STANDARD.decode(input).map_err(|e| e.to_string())?;
    if out.len() > 65530 {
        return Err("程序体过大".into());
    }
    Ok(out)
}
fn number(value: &Value, key: &str) -> Result<u16> {
    value[key]
        .as_u64()
        .and_then(|n| n.try_into().ok())
        .ok_or_else(|| format!("无效字段 {key}"))
}
fn output(input: &[u8], len: usize) -> Result<Vec<u8>> {
    if len > input.len() {
        return Err("原生返回尺寸超界".into());
    }
    Ok(input[..len].to_vec())
}
fn replace(buffer: &mut [u8], bytes: &[u8]) -> Result<()> {
    if bytes.len() > buffer.len() {
        return Err("SFC 写入超过缓冲区".into());
    }
    buffer.fill(0);
    buffer[..bytes.len()].copy_from_slice(bytes);
    Ok(())
}
#[test]
fn bounded_native_copy() {
    let mut b = [9; 3];
    assert!(replace(&mut b, &[0; 4]).is_err());
    assert_eq!(b, [9; 3]);
    assert!(output(&b, 4).is_err());
    assert_eq!(output(&vec![0; 70000], 70000).unwrap().len(), 70000);
    replace(&mut b, &[1, 2]).unwrap();
    assert_eq!(b, [1, 2, 0]);
}
fn encode(lib: &Library, p: P, buffer: &mut [u8]) -> Result<Vec<u8>> {
    let f = export!(lib,ConvertSFCToPcode,P,P,*mut u32,*mut u32=>u32);
    let (mut steps, mut size) = (0, 0);
    code(
        "ConvertSFCToPcode",
        unsafe { f(p, buffer.as_mut_ptr().cast(), &mut steps, &mut size) },
        0,
    )?;
    output(buffer, size as usize)
}
fn cells(lib: &Library, p: P) -> Result<Vec<Value>> {
    let f = export!(lib,ReadSymbol,P,i16,i16,*mut i16,*mut i16,*mut i16,*mut i16,*mut i16,*mut i16=>u32);
    let mut out = Vec::new();
    for y in 0..306i16 {
        for x in 0..10i16 {
            let (mut t, mut undefined, mut sub, mut num, mut branch, mut result) =
                (0, 0, 0, 0, 0, 0);
            code(
                "ReadSymbol",
                unsafe {
                    f(
                        p,
                        x,
                        y,
                        &mut t,
                        &mut undefined,
                        &mut sub,
                        &mut num,
                        &mut branch,
                        &mut result,
                    )
                },
                0,
            )?;
            if result != 0 {
                out.push(json!({"x":x,"y":y,"type":if result==1{t}else{0},"substep":if result==1{sub}else{0},
            "number":if result==3{0}else{num},"branch":if result==3{branch}else{0},"result":result}));
            }
        }
    }
    Ok(out)
}
fn bind_symbol(lib: &Library, p: P, row: &Value) -> Result<()> {
    let mut r = 0;
    let n = |key| number(row, key);
    let kind = row["kind"].as_str().ok_or("缺少符号类型")?;
    let x = |key| {
        n(key).and_then(|v| {
            if v < 10 {
                Ok(v)
            } else {
                Err("SFC 横坐标超界".to_string())
            }
        })
    };
    let y = |key| {
        n(key).and_then(|v| {
            if v < 306 {
                Ok(v)
            } else {
                Err("SFC 纵坐标超界".to_string())
            }
        })
    };
    let status = match kind {
        "step" => {
            let f = export!(lib,WriteStepSymbol,P,u16,u16,u16,u16,u16,u16,u16,*mut i16=>u32);
            let symbol_type = n("type")?;
            if !matches!(symbol_type, 4 | 15 | 26) {
                return Err("未验证的 SFC 步骤类型".into());
            }
            unsafe {
                f(
                    p,
                    x("x")?,
                    y("y")?,
                    symbol_type,
                    0,
                    n("action")?,
                    n("number")?,
                    1,
                    &mut r,
                )
            }
        }
        "transition" => {
            let f = export!(lib,WriteTransitionSymbol,P,u16,u16,u16,u16,*mut i16=>u32);
            unsafe { f(p, x("x")?, y("y")?, n("number")?, 1, &mut r) }
        }
        "line" => {
            let f = export!(lib,WriteVerticalLine,P,u16,u16,u16,*mut i16=>u32);
            let (start, end) = (y("start")?, y("end")?);
            if start > end {
                return Err("SFC 连接范围无效".into());
            }
            unsafe { f(p, x("x")?, start, end, &mut r) }
        }
        "branch" => {
            let f = export!(lib,WriteSelectiveBranch,P,u16,u16,u16,u16,*mut i16=>u32);
            let (start, end) = (x("start")?, x("end")?);
            if start > end {
                return Err("SFC 分支范围无效".into());
            }
            unsafe { f(p, start, end, y("y")?, 1, &mut r) }
        }
        _ => return Err("未知图形符号".into()),
    };
    code(kind, status, r)
}
fn graph_frame(block: &Value, graph: &[u8]) -> Result<Vec<u8>> {
    let original = bytes(&block["graphTemplate"])?;
    let word = |offset: usize| -> Result<usize> {
        let data = original.get(offset..offset + 4).ok_or("图形模板截断")?;
        Ok(u32::from_le_bytes(data.try_into().unwrap()) as usize)
    };
    let n = word(12)?;
    let offset = 12usize.checked_add(n).ok_or("图形模板长度溢出")?;
    if n < 4
        || offset > original.len()
        || word(0)? != original.len()
        || word(offset)? != original.len() - offset
    {
        return Err("图形模板边界无效".into());
    }
    let length = 16 + graph.len() + original.len() - offset;
    let mut replacement = vec![0u8; 16];
    replacement[..4].copy_from_slice(&(length as u32).to_le_bytes());
    replacement[12..16].copy_from_slice(&((4 + graph.len()) as u32).to_le_bytes());
    replacement.extend_from_slice(graph);
    replacement.extend_from_slice(&original[offset..]);
    Ok(replacement)
}

#[derive(Clone, Copy)]
struct ExistingEdit<'a> {
    name: &'a str,
    action: bool,
    number: i32,
    write_body: bool,
}

fn workspace_block(block: &Value, graph: &[u8], edit: Option<ExistingEdit<'_>>) -> Result<Block> {
    let graph = block
        .get("graphTemplate")
        .map(|_| graph_frame(block, graph))
        .transpose()?;
    let numbers = block["actionNumbers"].as_array().ok_or("缺少动作编号")?;
    let mut bodies = Vec::new();
    for row in block["bodies"].as_array().ok_or("缺少程序体")? {
        let action = row["kind"] == "action";
        let mut n = number(row, "number")? as i32;
        if action {
            n = numbers
                .get(n as usize)
                .and_then(Value::as_i64)
                .and_then(|v| v.try_into().ok())
                .ok_or("动作编号无效")?;
        }
        if edit.is_some_and(|edit| !edit.write_body || (edit.action, edit.number) != (action, n)) {
            continue;
        }
        let token = bytes(&row["body"])?;
        let mut data = vec![0; 20];
        data[..4].copy_from_slice(&((20 + token.len()) as u32).to_le_bytes());
        data[4] = 1;
        data[8] = 12;
        data[16..20].fill(255);
        data.extend_from_slice(&token);
        bodies.push(Body {
            action,
            number: n,
            data,
        });
    }
    let change = if let Some(edit) = edit {
        let body = if edit.write_body {
            let [body] = bodies
                .try_into()
                .map_err(|_| "待写动作或转移须唯一对应原生子对象")?;
            Some(body)
        } else {
            None
        };
        if graph.is_none() && body.is_none() {
            return Err("待写原生块缺少图形或程序体".into());
        }
        BlockChange::EditExisting { graph, body }
    } else {
        BlockChange::Rebuild {
            graph: graph.ok_or("需要原生图形模板")?,
            bodies,
        }
    };
    Ok(Block {
        name: block["name"].as_str().ok_or("缺少块名")?.to_owned(),
        change,
    })
}
pub fn run(
    directory: &Path,
    root: &Path,
    scratch: Option<&Path>,
    request: &Value,
) -> Result<Value> {
    let blocks = request["blocks"].as_array().ok_or("缺少程序块")?;
    const GRAPH_STRIDE: usize = 0x5408;
    const BODY_STRIDE: usize = 0xfffc;
    const ARENA: usize = 1 << 20;
    if !(1..=6).contains(&blocks.len())
        || [GRAPH_STRIDE, BODY_STRIDE].iter().any(|stride| {
            blocks
                .len()
                .checked_mul(*stride)
                .is_none_or(|size| size > ARENA)
        })
    {
        return Err("原生编译块数或缓冲区超界".into());
    }
    let mut names = std::collections::BTreeSet::new();
    for block in blocks {
        let name = block["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("原生块名缺失")?;
        if !names.insert(name.to_lowercase()) {
            return Err("原生块名重复".into());
        }
    }
    let selected = if let Some(edit) = request.get("bodyEdit") {
        let name = edit["block"].as_str().ok_or("待写程序块名称无效")?;
        if scratch.is_none() || blocks.iter().filter(|block| block["name"] == name).count() != 1 {
            return Err("待写程序块须唯一对应隔离工程的一个程序块".into());
        }
        let action = match edit["kind"].as_str() {
            Some("action") => true,
            Some("transition") => false,
            _ => return Err("待写子对象类型无效".into()),
        };
        let write_body = edit
            .get("writeBody")
            .map(|flag| flag.as_bool().ok_or("待写程序体标记无效"))
            .transpose()?
            .unwrap_or(true);
        Some(ExistingEdit {
            name,
            action,
            number: i32::from(number(edit, "number")?),
            write_body,
        })
    } else {
        None
    };
    win::dll_dir(directory)?;
    let lib = Library::load(&directory.join("ECCodeGeneratorFX2.dll"))?;
    let new = export!(lib,ObjectNew,=>P);
    let delete = export!(lib,ObjectDelete,P=>());
    let p = unsafe { new() };
    if p.is_null() {
        return Err("原生对象创建失败".into());
    }
    let mut storage: Vec<Vec<u8>> = (0..11).map(|_| vec![0; ARENA]).collect();
    let open = export!(lib, Open, P, u16, P => u32);
    let opened = unsafe { open(p, 0x208, storage[8].as_mut_ptr().cast()) };
    code("Open", opened, 0)?;
    for (index, a, b) in [(0, 10u16, 306u16), (4, 512, 512), (6, 4096, 512)] {
        storage[index][..2].copy_from_slice(&a.to_le_bytes());
        storage[index][2..4].copy_from_slice(&b.to_le_bytes());
    }
    let sap = export!(lib,SAPOpen,P,P,P,P,P,P,P,u16=>u32);
    code(
        "SAPOpen",
        unsafe {
            sap(
                p,
                storage[0].as_mut_ptr().cast(),
                storage[1].as_mut_ptr().cast(),
                storage[2].as_mut_ptr().cast(),
                storage[3].as_mut_ptr().cast(),
                storage[4].as_mut_ptr().cast(),
                storage[6].as_mut_ptr().cast(),
                3,
            )
        },
        0,
    )?;
    let init = export!(lib,InitializeCm,P,*mut i16=>u32);
    let decode = export!(lib,ConvertPcodeToSFC,P,P,*mut i16=>u32);
    let check = export!(lib,CheckSFCError,P,P,*mut i16=>u32);
    let write_action = export!(lib,WriteOperationOutput,P,u16,P,u16,*mut i16=>u32);
    let write_cond = export!(lib,WriteTransitionCondition,P,u16,P,u16,*mut i16=>u32);
    let action_len = export!(lib,GetSizeOperationOutput,P,u16,*mut u16,*mut i16=>u32);
    let cond_len = export!(lib,GetSizeTransitionCondition,P,u16,*mut u16,*mut i16=>u32);
    let read_action = export!(lib,ReadOperationOutput,P,u16,P,*mut i16=>u32);
    let read_cond = export!(lib,ReadTransitionCondition,P,u16,P,*mut i16=>u32);
    let (mut outputs, mut edits) = (Vec::new(), Vec::new());
    for (i, block) in blocks.iter().enumerate() {
        let mut r = 0;
        code("InitializeCm", unsafe { init(p, &mut r) }, r)?;
        if let Some(tokens) = block.get("tokens") {
            replace(&mut storage[7], &bytes(tokens)?)?;
            code(
                "DecodeSource",
                unsafe { decode(p, storage[7].as_mut_ptr().cast(), &mut r) },
                r,
            )?;
        } else {
            let symbols = block["symbols"].as_array().ok_or("缺少图形")?;
            if symbols.len() > 1024 {
                return Err("图形超界".into());
            }
            for row in symbols {
                bind_symbol(&lib, p, row)?;
            }
        }
        code(
            "GraphCheck",
            unsafe { check(p, storage[5].as_mut_ptr().cast(), &mut r) },
            r,
        )?;
        let graph = encode(&lib, p, &mut storage[7])?;
        let bodies = block["bodies"].as_array().ok_or("缺少程序体")?;
        for row in bodies {
            let token = bytes(&row["body"])?;
            replace(&mut storage[5], &token)?;
            let f = match row["kind"].as_str() {
                Some("action") => write_action,
                Some("transition") => write_cond,
                _ => return Err("未知程序体类型".into()),
            };
            code(
                "WriteBody",
                unsafe {
                    f(
                        p,
                        number(row, "number")?,
                        storage[5].as_mut_ptr().cast(),
                        token.len() as u16,
                        &mut r,
                    )
                },
                r,
            )?;
        }
        code(
            "BoundGraphCheck",
            unsafe { check(p, storage[5].as_mut_ptr().cast(), &mut r) },
            r,
        )?;
        let compiled = encode(&lib, p, &mut storage[7])?;
        code("ClearForReadback", unsafe { init(p, &mut r) }, r)?;
        replace(&mut storage[7], &compiled)?;
        code(
            "DecodeCompiled",
            unsafe { decode(p, storage[7].as_mut_ptr().cast(), &mut r) },
            r,
        )?;
        let mut actual = Vec::new();
        for row in bodies {
            let n = number(row, "number")?;
            let mut len = 0;
            let (size, read) = if row["kind"] == "action" {
                (action_len, read_action)
            } else {
                (cond_len, read_cond)
            };
            code("BodySize", unsafe { size(p, n, &mut len, &mut r) }, r)?;
            storage[5].fill(0);
            if len > 0 {
                code(
                    "ReadBody",
                    unsafe { read(p, n, storage[5].as_mut_ptr().cast(), &mut r) },
                    r,
                )?;
            }
            let body = &storage[5][..len as usize];
            if body != bytes(&row["body"])? {
                return Err("原生动作或转移条件读回不一致".into());
            }
            actual.push(json!({"kind":row["kind"],"number":n,"body":STANDARD.encode(body)}));
        }
        let (from, to) = storage.split_at_mut(9);
        to[0][i * GRAPH_STRIDE..(i + 1) * GRAPH_STRIDE].copy_from_slice(&from[0][..GRAPH_STRIDE]);
        to[1][i * BODY_STRIDE..(i + 1) * BODY_STRIDE].copy_from_slice(&from[1][..BODY_STRIDE]);
        outputs.push(json!({"name":block["name"],"graph":STANDARD.encode(&graph),"compiled":STANDARD.encode(compiled),"cells":cells(&lib,p)?,"bodies":actual}));
        if scratch.is_some() && selected.is_none_or(|edit| block["name"] == edit.name) {
            edits.push(workspace_block(block, &graph, selected)?);
        }
    }
    let assemble = export!(lib,ChangeSFCToPcode,P,i32,P,P,*mut i32,P=>u32);
    let mut len = i32::try_from(storage[7].len()).map_err(|_| "汇总缓冲区过大")?;
    code(
        "CompileBlocks",
        unsafe {
            assemble(
                p,
                blocks.len() as i32,
                storage[9].as_mut_ptr().cast(),
                storage[10].as_mut_ptr().cast(),
                &mut len,
                storage[7].as_mut_ptr().cast(),
            )
        },
        0,
    )?;
    let program = output(
        &storage[7],
        usize::try_from(len).map_err(|_| "编译结果长度无效")?,
    )?;
    unsafe {
        delete(p);
    }
    let mut response = json!({"ok":true,"blocks":outputs,"program":STANDARD.encode(program),"compileKind":"native-sfc-common-program"});
    if let Some(dir) = scratch {
        let mut report = json!({});
        if let Err(error) = workspace::run(
            root,
            dir,
            Some(&edits),
            false,
            &mut report,
            &request["expectedGxEditors"],
        ) {
            return Ok(json!({"ok":false,"error":error,"project":report}));
        }
        response["project"] = report;
    }
    Ok(response)
}
