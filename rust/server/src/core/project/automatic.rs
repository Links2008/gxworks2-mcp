//! Generate bounded, reviewable steady-state tests for ordinary FX/Q ladder outputs.
use super::*;
use gx_author::{LogicNode, Rung, build_logic, point_for};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
type Bits = BTreeMap<String, i64>;
enum Expr {
    Run,
    Input(String),
    Not(Box<Expr>),
    Join(bool, Vec<Expr>),
}
impl Expr {
    fn value(&self, x: &Bits) -> bool {
        match self {
            Self::Run => true,
            Self::Input(s) => x[s] != 0,
            Self::Not(child) => !child.value(x),
            Self::Join(and, c) => {
                if *and {
                    c.iter().all(|e| e.value(x))
                } else {
                    c.iter().any(|e| e.value(x))
                }
            }
        }
    }
}
#[derive(Default)]
struct Tree {
    q: bool,
    path: BTreeSet<String>,
    inputs: BTreeSet<String>,
    count: usize,
    delay: u64,
}
fn logic(s: &LadderSource) -> Result<Vec<Rung>> {
    if gx_author::native_ladder_group(&s.snapshot.cpu).is_none()
        || s.snapshot.chart.is_some()
        || !s.literal_warnings.is_null()
    {
        return Err("自动复测需要可完整解码的 FX/Q 梯形图".into());
    }
    let code = &s.snapshot.instructions;
    if gx_author::has_unreachable_code(code) {
        return Err("CODE_AFTER_END: END 后仍有指令，无法可靠生成自动复测步骤".into());
    }
    if code.len() > 8192
        || code.iter().any(|i| {
            !matches!(
                i.op.as_str(),
                "LD" | "LDI"
                    | "AND"
                    | "ANI"
                    | "OR"
                    | "ORI"
                    | "ANB"
                    | "ORB"
                    | "MPS"
                    | "MRD"
                    | "MPP"
                    | "INV"
                    | "OUT"
                    | "END"
                    | "NOP"
            ) && !(matches!(i.op.as_str(), "MOV" | "DMOV")
                && i.args.len() == 2
                && i.args[1].starts_with('D')
                && i.args[1][1..].bytes().all(|c| c.is_ascii_digit()))
        })
    {
        return Err("含控制流、保持、边沿或未建模指令，请使用显式仿真步骤".into());
    }
    build_logic(code, true)
}
impl Tree {
    fn tick(&mut self, depth: usize) -> Result<()> {
        self.count += 1;
        if depth > 56 || self.count > 4096 {
            return Err("逻辑深度或展开量超限".into());
        }
        Ok(())
    }
    fn resolve(&mut self, rows: &[Rung], dev: &str, depth: usize) -> Result<Expr> {
        self.tick(depth)?;
        let (key, bit, _, _) = point_for(dev, self.q)?;
        if !bit || key != dev {
            return Err(format!("{dev} 非规范位地址"));
        }
        if dev == if self.q { "SM400" } else { "M8000" } {
            return Ok(Expr::Run);
        }
        if dev.starts_with('X') {
            self.inputs.insert(key.clone());
            return Ok(Expr::Input(key));
        }
        if !dev.starts_with(['M', 'Y', 'T']) || !self.path.insert(key.clone()) {
            return Err(format!("{dev} 状态保持或循环依赖"));
        }
        let mut matches = rows
            .iter()
            .filter(|r| r.ins.op == "OUT" && r.ins.args.first() == Some(&key));
        let r = matches
            .next()
            .ok_or_else(|| format!("{dev} 缺少本块驱动"))?;
        if matches.next().is_some() {
            return Err(format!("{dev} 多处驱动"));
        }
        if dev.starts_with('T') {
            let preset = r
                .ins
                .args
                .get(1)
                .and_then(|p| p.strip_prefix('K'))
                .and_then(|k| k.parse::<u64>().ok());
            if dev[1..].parse::<u32>().unwrap_or(512) > 199 || !matches!(preset, Some(1..=40)) {
                return Err(format!("{dev} 需人工核对时基和预置"));
            }
            self.delay += 100 * preset.unwrap();
        }
        let expr = self.node(rows, r.node.as_ref().ok_or("缺少条件")?, depth + 1)?;
        self.path.remove(&key);
        Ok(expr)
    }
    fn node(&mut self, rows: &[Rung], n: &LogicNode, d: usize) -> Result<Expr> {
        self.tick(d)?;
        Ok(match n {
            LogicNode::Leaf(c) if c.edge.is_none() => {
                let e = self.resolve(rows, &c.device, d + 1)?;
                if c.negated { Expr::Not(Box::new(e)) } else { e }
            }
            LogicNode::Leaf(_) => return Err("边沿需要历史输入".into()),
            LogicNode::Inv(c) => Expr::Not(Box::new(self.node(rows, c, d + 1)?)),
            LogicNode::Join(and, children) => Expr::Join(
                *and,
                children
                    .iter()
                    .map(|c| self.node(rows, c, d + 1))
                    .collect::<Result<_>>()?,
            ),
        })
    }
}
pub(in crate::core) fn run(a: &Value, store: &EvidenceStore) -> Result<Value> {
    if a.get("artifact_path").is_some() && a.get("build_id").is_none() {
        return Err("artifact_path 需要 build_id".into());
    }
    let mut query = a.clone();
    query["limit"] = json!(200);
    let plan = super::retest::plan(&query, store)?;
    let old = selected(a, "baseline_path")?;
    let new = selected(a, "path")?;
    if plan["sourceSha256"] != new.sha256 || plan["baselineSha256"] != old.sha256 {
        return Err("source_changed".into());
    }
    let current = a["expect_from"] == "current";
    let q = new.snapshot.cpu.starts_with('Q');
    let after = logic(&new)?;
    let before = if current { None } else { Some(logic(&old)?) };
    let targets = a["outputs"]
        .as_array()
        .or_else(|| plan["affectedOutputs"].as_array())
        .ok_or("请指定 outputs")?;
    if targets.len() > 64 || targets.is_empty() {
        return Err("请指定 1–64 个要测的 Y 输出".into());
    }
    let mut expressions = BTreeMap::new();
    let mut inputs = BTreeSet::new();
    let mut skipped = vec![];
    let mut delay = 0;
    for v in targets {
        let y = v.as_str().ok_or("无效输出")?;
        if !y.starts_with('Y') || point_for(y, q)?.0 != y {
            return Err("自动复测只接受规范 Y 地址".into());
        }
        let mut tree = Tree {
            q,
            ..Tree::default()
        };
        let now = tree.resolve(&after, y, 0);
        let expected = now.and_then(|e| {
            if let Some(rows) = &before {
                let old_delay = tree.delay;
                tree.delay = 0;
                let expr = tree.resolve(rows, y, 0)?;
                tree.delay = tree.delay.max(old_delay);
                Ok(expr)
            } else {
                Ok(e)
            }
        });
        match expected {
            Ok(e) => {
                expressions.insert(y.to_owned(), e);
                inputs.extend(tree.inputs);
                delay = delay.max(tree.delay);
            }
            Err(reason) => skipped.push(json!({"device":y,"reason":reason})),
        }
    }
    if inputs.len() > 6 || expressions.is_empty() || delay > 4000 {
        return Err(format!(
            "请缩小输出范围，最多 6 个独立 X，定时预算 4 秒，未覆盖 {skipped:?}"
        ));
    }
    let mut steps = vec![];
    for i in 0..(1usize << inputs.len()) {
        let mask = i ^ (i >> 1);
        let x: Bits = inputs
            .iter()
            .enumerate()
            .map(|(j, k)| (k.clone(), ((mask >> j) & 1) as i64))
            .collect();
        let mut expect = x.clone();
        expect.insert((if q { "SM400" } else { "M8000" }).into(), 1);
        for (k, e) in &expressions {
            expect.insert(k.clone(), e.value(&x) as i64);
        }
        let mut row = json!({"label":format!("vector-{i}"),"expect":expect,"timeout_ms":650+delay,"hold_ms":delay+a["hold_ms"].as_u64().unwrap_or(100)});
        if !x.is_empty() {
            row["inputs"] = json!(x)
        }
        steps.push(row);
    }
    let mut request = json!({"path":a["path"],"program":new.block,"steps":steps,"sample_ms":20,"restore_inputs":true});
    // Pure schema/budget validation. No transport or input access in preview.
    let mut validation = request.clone();
    validation["confirm"] = true.into();
    gx_simulator::Request::parse_for("gx_simulator_verify", &validation, q)?;
    let preview = format!(
        "{:x}",
        Sha256::digest(
            json!([
                env!("CARGO_PKG_VERSION"),
                plan["planId"],
                current,
                request,
                skipped,
                a["build_id"],
                a["artifact_path"]
            ])
            .to_string()
        )
    );
    let mut out = json!({"ok":true,"physicalPlc":false,"previewId":preview,"planId":plan["planId"],"baselineSha256":old.sha256,"sourceSha256":new.sha256,
        "expectFrom":if current{"current"}else{"baseline"},"changedOutputs":plan["affectedOutputs"],"coveredOutputs":expressions.keys().collect::<Vec<_>>(),"skipped":skipped,
        "scope":"Selected block, steady-state truth table only. Timing, scan order and other plan items require separate checks.",
        "programMatchVerified":false,"binaryReadbackVerified":false,"steps":steps,"status":"preview","executed":false,
        "testedVectorsPassed":null,"passed":false,"simulationPassed":false,"vectorStatus":"not_run",
        "versionStatus":if a.get("build_id").is_some(){"pending"}else{"not_checked"},
        "processAcceptance":"not_evaluated","acceptanceScope":"simulation_only","buildId":a["build_id"]});
    if a["confirm"] != true {
        return Ok(out);
    }
    if a["preview_id"] != preview || !a["pid"].is_u64() {
        return Err("请核对当前预览，提供 preview_id 和虚拟 CPU pid".into());
    }
    let live = tools::call("gx_simulator_status", &json!({}))?;
    if (q && (live["cpu"] != new.snapshot.cpu || live["backend"] != "q-simulator2"))
        || (!q && live["backend"] == "q-simulator2")
        || live["pid"] != a["pid"]
        || live["physicalPlc"] != false
        || live["runState"] != "run"
    {
        return Err("虚拟 CPU 未运行或已切换".into());
    }
    let verify = || {
        let mut check = a.clone();
        check["action"] = "check".into();
        check["source_sha256"] = json!(new.sha256);
        super::runtime::run(&check, store)
    };
    let pinned = a.get("build_id").is_some();
    if pinned {
        let binding = verify()?;
        if binding["programMatchVerified"] != true {
            return Err(format!("版本未匹配，未改变输入 {}", binding["status"]));
        }
        out["before"] = binding;
    }
    request["expected_pid"] = a["pid"].clone();
    request["confirm"] = json!(true);
    request["source_sha256"] = json!(new.sha256);
    let result = simulation(&request, store)?;
    if result["pid"] != a["pid"] || result["inputsRestored"] != true {
        return Err(format!(
            "仿真执行未完成，请检查虚拟输入。{}",
            result["error"]
        ));
    }
    let unchanged = selected(a, "baseline_path").is_ok_and(|s| s.sha256 == old.sha256)
        && selected(a, "path").is_ok_and(|s| s.sha256 == new.sha256);
    let count = result["trace"].as_array().map_or(0, Vec::len);
    // A matching trace alone cannot establish which program ran.
    let mut verified = false;
    if pinned {
        let binding = verify().unwrap_or_else(|e| json!({"programMatchVerified":false,"error":e}));
        verified = binding["programMatchVerified"] == true;
        out["programMatchVerified"] = json!(verified);
        out["after"] = binding;
    }
    let vectors = result["ok"] == true
        && count == steps.len()
        && count > 0
        && result["trace"]
            .as_array()
            .is_some_and(|rows| rows.iter().all(|r| r["passed"] == true));
    let covered = skipped.is_empty();
    let status = verdict(vectors, verified, unchanged, covered);
    let passed = status == "simulation_passed";
    out["executed"] = true.into();
    out["sourceUnchanged"] = unchanged.into();
    out["programMatchVerified"] = verified.into();
    out["versionStatus"] = json!(if !pinned {
        "not_checked"
    } else if verified {
        "marker_matched"
    } else {
        "unconfirmed"
    });
    out["vectorStatus"] = json!(if vectors { "passed" } else { "failed" });
    out["testedVectorsPassed"] = vectors.into();
    out["allRequestedOutputsCovered"] = covered.into();
    out["simulationPassed"] = passed.into();
    out["passed"] = passed.into();
    out["status"] = status.into();
    out["remainingChecks"] = json!([
        "工艺验收未评定。仅验证所列输出的稳态用例。",
        "运行标记只核对仿真构建身份，未逐字读回 CPU。simulation 内是独立采样记录，版本依据见外层 before 和 after。"
    ]);
    out["untestedSteps"] = json!(steps.len().saturating_sub(count));
    out["simulation"] = result;
    Ok(out)
}

fn verdict(vectors: bool, verified: bool, unchanged: bool, covered: bool) -> &'static str {
    if !unchanged {
        "source_changed"
    } else if !vectors {
        "failed"
    } else if !covered {
        "partial"
    } else if !verified {
        "version_unconfirmed"
    } else {
        "simulation_passed"
    }
}
#[cfg(test)]
mod tests {
    use super::verdict;
    #[test]
    fn no_unverified_acceptance() {
        for bits in 0..16 {
            let status = verdict(bits & 1 != 0, bits & 2 != 0, bits & 4 != 0, bits & 8 != 0);
            assert_eq!(status == "simulation_passed", bits == 15);
        }
        assert_eq!(verdict(true, false, true, true), "version_unconfirmed");
        assert_eq!(verdict(false, false, true, true), "failed");
        assert_eq!(verdict(true, true, true, false), "partial");
        assert_eq!(verdict(true, true, false, true), "source_changed");
    }
}
