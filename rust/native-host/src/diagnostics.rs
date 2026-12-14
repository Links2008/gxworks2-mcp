use gx_author::Instruction;
use regex::Regex;
use serde_json::{json, Value};
use std::{
    collections::{BTreeSet, HashMap},
    sync::LazyLock,
};

static CATALOG: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str::<Value>(include_str!(
        "../../../src/gxworks2_mcp/data/fx3u_step_widths.json"
    ))
    .unwrap()["step_width_profile"]
        .clone()
});
static RULES: LazyLock<Vec<(Regex, Value)>> = LazyLock::new(|| {
    CATALOG["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                Regex::new(&format!("^(?:{})$", r["operands"].as_str().unwrap())).unwrap(),
                r.clone(),
            )
        })
        .collect()
});
static SIMPLE_MOV: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:K[+-]?\d+|D[0-7]?\d{1,3}) D[0-7]?\d{1,3}$").unwrap());

fn width(i: &Instruction) -> Option<u64> {
    if i.op == "STL" && i.args.len() == 1 && i.args[0].starts_with('S') {
        return Some(1);
    }
    if i.op == "RET" && i.args.is_empty() {
        return Some(1);
    }
    if i.args.len() == 1
        && matches!(i.op.as_str(), "LD" | "LDI" | "AND" | "ANI" | "OR" | "ORI")
        && i.args[0]
            .strip_prefix('M')
            .and_then(|s| s.parse::<u16>().ok())
            .is_some_and(|n| (8000..=8255).contains(&n))
    {
        return Some(1);
    }
    if i.op == "RST" && i.args.len() == 1 {
        if i.args[0]
            .strip_prefix('T')
            .and_then(|n| n.parse::<u16>().ok())
            .is_some_and(|n| n < 512)
        {
            return Some(2);
        }
        if let Some(id) = i.args[0]
            .strip_prefix('C')
            .and_then(|s| s.parse::<u16>().ok())
        {
            return Some(if id >= 200 { 3 } else { 2 });
        }
    }
    if i.args.len() == 1 && matches!(i.op.as_str(), "OUT" | "SET" | "RST") {
        let arg = &i.args[0];
        if arg
            .strip_prefix('S')
            .and_then(|n| n.parse::<u16>().ok())
            .is_some_and(|n| n < 4096)
            || arg
                .strip_prefix('M')
                .and_then(|n| n.parse::<u16>().ok())
                .is_some_and(|n| matches!(n,1536..=7679|8000..=8511))
        {
            return Some(2);
        }
    }
    for form in CATALOG["exact_forms"].as_array()? {
        if form["opcode"] == i.op && form["operands"] == json!(i.args) {
            return form["steps"].as_u64();
        }
    }
    let args = i.args.join(" ");
    if i.op == "MOV" && SIMPLE_MOV.is_match(&args) {
        return Some(5);
    }
    if i.args.iter().any(|s| {
        s.strip_prefix('M')
            .and_then(|v| v.parse::<u32>().ok())
            .is_some_and(|n| n >= 8000)
    }) {
        return None;
    }
    let values: BTreeSet<_> = RULES
        .iter()
        .filter(|(regex, r)| {
            r["arity"] == i.args.len()
                && r["opcodes"].as_array().unwrap().iter().any(|v| v == &i.op)
                && regex.is_match(&args)
        })
        .filter_map(|(_, r)| r["steps"].as_u64())
        .collect();
    if values.len() == 1 {
        values.first().copied()
    } else {
        None
    }
}
fn rendered(i: &Instruction) -> String {
    let mut v = i.body();
    if let Some(note) = &i.note {
        v.push_str("  // ");
        v.push_str(note);
    }
    v
}
pub fn annotate(report: &mut Value, program: &[Instruction], encoding: &str) {
    if !["compileReports", "checkReports"]
        .iter()
        .filter_map(|k| report[k].as_array())
        .flatten()
        .any(|r| matches!(r["kind"].as_u64(), Some(2 | 3)))
    {
        return;
    }
    let mut map = HashMap::new();
    let mut step = 0u64;
    for (pos, i) in program.iter().enumerate() {
        if i.label.is_some() {
            break;
        }
        map.insert(step, (pos + 1, i));
        let Some(mut delta) = width(i) else { break };
        if let Some(note) = &i.note {
            if i.op != "OUT" || i.args.len() != 1 || encoding != "gb18030" {
                break;
            }
            let (a, _, invalid) = encoding_rs::GBK.encode(note);
            let (b, _, bad) = encoding_rs::GB18030.encode(note);
            if invalid || bad || a != b || a.len() > 60 {
                break;
            }
            delta += a.len() as u64;
        }
        step += delta;
    }
    let source = program.iter().map(rendered).collect::<Vec<_>>().join("\n");
    report["diagnosticSourceIlSha256"] = gxw_reader::project::sha(source.as_bytes()).into();
    for key in ["compileReports", "checkReports"] {
        let Some(rows) = report[key].as_array_mut() else {
            continue;
        };
        for row in rows {
            if !matches!(row["kind"].as_u64(), Some(2 | 3)) {
                continue;
            }
            let location = row["step"]
                .as_u64()
                .and_then(|s| map.get(&s))
                .filter(|_| row["name"] == "MAIN");
            row["sourceLocation"] = match location {
                Some((n, i))
                    if row["code"] == 84710144
                        && matches!(i.op.as_str(), "OUT" | "SET")
                        && row["arguments"] == json!(i.args)
                        || row["code"] == 84710178 && *n == 1 && i.op == "AND" =>
                {
                    json!({"status":"exact","instructionNumber":n,"il":rendered(i)})
                }
                Some(_) => {
                    json!({"status":"unresolved","reason":"diagnostic-or-operand-unverified"})
                }
                None => json!({"status":"unresolved","reason":"program-or-step-unverified"}),
            };
        }
    }
}

#[cfg(test)]
#[path = "diagnostics_tests.rs"]
mod tests;
