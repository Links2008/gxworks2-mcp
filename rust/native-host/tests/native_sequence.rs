//! Scan-model regression for the saved native SFC. This only interprets the
//! instruction subset of the reference start/reverse-stop example.
use gx_author::{parse_il, Instruction};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};
use tempfile::TempDir;

struct Sample {
    _directory: TempDir,
    path: PathBuf,
    root: String,
    readback: Value,
}
fn save(spec: Value, template: &Path, path: &Path, root: &str) -> Value {
    gx_native_host::call("gx_sfc_write",&json!({"confirm":true,"spec":spec,"path":path,"template_path":template,"installation_root":root})).unwrap().unwrap()
}
fn sample() -> &'static Sample {
    static SAMPLE: OnceLock<Sample> = OnceLock::new();
    SAMPLE.get_or_init(|| {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("actual.gxw");
        let root = std::env::var("GXWORKS2_LADDER_NATIVE_TEST_ROOT").expect("set native test root");
        let template = PathBuf::from(
            std::env::var_os("GXWORKS2_SFC_TEST_TEMPLATE").expect("set native SFC test template"),
        );
        let original = fs::read(&template).unwrap();
        let spec = serde_json::from_str(include_str!("fixtures/native-sequence.json")).unwrap();
        let result = save(spec, &template, &path, &root);
        assert_eq!(result["ok"], true, "{result}");
        assert_eq!(result["nativeProjectCompile"]["errors"], 0);
        assert_eq!(result["nativeProjectCompile"]["warnings"], 0);
        assert_eq!(fs::read(template).unwrap(), original);
        let readback = gxw_reader::sfc::read_project(path.to_str().unwrap()).unwrap();
        assert_eq!(readback["ok"], true, "{readback}");
        Sample {
            _directory: directory,
            path,
            root,
            readback,
        }
    })
}
#[derive(Clone)]
struct Step {
    bit: String,
    program: Vec<Instruction>,
}
#[derive(Clone)]
struct Edge {
    source: usize,
    dest: usize,
    condition: Vec<Instruction>,
}
struct Scan {
    steps: Vec<Step>,
    edges: Vec<Edge>,
    startup: Vec<Instruction>,
    bits: HashMap<String, bool>,
    timers: HashMap<String, u32>,
    ms: u32,
}
type Outputs = [bool; 3];
impl Scan {
    fn new() -> Self {
        let blocks = sample().readback["blocks"].as_array().unwrap();
        let chart = blocks.iter().find(|b| b["scanBlock"] == false).unwrap();
        let startup = blocks.iter().find(|b| b["scanBlock"] == true).unwrap();
        let mut steps = vec![];
        for s in chart["steps"].as_array().unwrap() {
            assert_eq!(s["number"].as_u64().unwrap() as usize, steps.len());
            steps.push(Step {
                bit: s["state"].as_str().unwrap().into(),
                program: parse_il(s["il"].as_str().unwrap()).unwrap(),
            });
        }
        let edges = chart["transitions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| Edge {
                source: e["source"].as_u64().unwrap() as usize,
                dest: e["target"].as_u64().unwrap() as usize,
                condition: parse_il(e["whenIl"].as_str().unwrap()).unwrap(),
            })
            .collect();
        Self {
            steps,
            edges,
            startup: parse_il(startup["steps"][0]["il"].as_str().unwrap()).unwrap(),
            bits: HashMap::new(),
            timers: HashMap::new(),
            ms: 0,
        }
    }
    fn get(&self, d: &str) -> bool {
        *self.bits.get(d).unwrap_or(&false)
    }
    fn evaluate(&mut self, code: &[Instruction], action: bool) -> Option<bool> {
        let mut acc: Option<bool> = None;
        let mut stack = vec![];
        for i in code {
            let op = i.op.as_str();
            match op {
                "LD" | "LDI" => {
                    if let Some(previous) = acc {
                        stack.push(previous);
                    }
                    acc = Some(self.get(&i.args[0]) ^ (op == "LDI"));
                }
                "AND" | "ANI" | "OR" | "ORI" => {
                    let b = self.get(&i.args[0]) ^ matches!(op, "ANI" | "ORI");
                    let a = acc.unwrap();
                    acc = Some(if matches!(op, "AND" | "ANI") {
                        a && b
                    } else {
                        a || b
                    });
                }
                "ANB" | "ORB" => {
                    let b = acc.unwrap();
                    let a = stack.pop().unwrap();
                    acc = Some(if op == "ANB" { a && b } else { a || b });
                }
                "OUT" | "SET" | "RST" => {
                    let enabled = acc.take().unwrap_or(action);
                    let d = &i.args[0];
                    if i.args.len() == 2 {
                        assert!(
                            ["T0", "T1", "T2", "T3"].contains(&d.as_str()) && i.args[1] == "K10"
                        );
                        let ms = self.timers.entry(d.clone()).or_default();
                        *ms = if enabled { *ms + 10 } else { 0 };
                        self.bits.insert(d.clone(), *ms >= 1000);
                    } else if op == "OUT" {
                        self.bits.insert(d.clone(), enabled);
                    } else if enabled {
                        self.bits.insert(d.clone(), op == "SET");
                    }
                }
                other => panic!("unexpected instruction in saved example: {other}"),
            }
        }
        assert!(stack.is_empty());
        acc
    }
    fn tick(&mut self, start: bool, stop: bool) -> Outputs {
        self.bits.extend([
            ("X0".into(), start),
            ("X1".into(), stop),
            ("M8002".into(), self.ms == 0),
        ]);
        let active: Vec<_> = self
            .steps
            .iter()
            .enumerate()
            .filter(|(_, s)| self.get(&s.bit))
            .map(|(n, _)| n)
            .collect();
        for &n in &active {
            self.evaluate(&self.steps[n].program.clone(), true);
        }
        for &n in &active {
            for edge in self.edges.clone().into_iter().filter(|e| e.source == n) {
                if self.evaluate(&edge.condition, false) == Some(true) {
                    self.bits.insert(self.steps[n].bit.clone(), false);
                    for i in &self.steps[n].program {
                        if i.op == "OUT" && i.args[0].starts_with('T') {
                            self.bits.insert(i.args[0].clone(), false);
                            self.timers.remove(&i.args[0]);
                        }
                    }
                    self.bits.insert(self.steps[edge.dest].bit.clone(), true);
                    break;
                }
            }
        }
        self.evaluate(&self.startup.clone(), false);
        assert_eq!(self.steps.iter().filter(|s| self.get(&s.bit)).count(), 1);
        self.ms += 10;
        [self.get("Y0"), self.get("Y1"), self.get("Y2")]
    }
    fn run(&mut self, ms: u32, start: bool) -> Vec<Outputs> {
        (0..ms / 10).map(|_| self.tick(start, false)).collect()
    }
    fn ready() -> Self {
        let mut s = Self::new();
        assert_eq!(s.tick(false, false), [false; 3]);
        s.tick(true, false);
        assert_eq!(s.tick(false, false), [true, false, false]);
        s
    }
}

#[test]
#[ignore = "requires local GX Works2 and compatible native SFC template"]
fn saved_sfc_start_and_reverse_stop_timing() {
    let mut s = Scan::ready();
    let forward = s.run(2100, false);
    assert_eq!(forward[98], [true, false, false]);
    assert_eq!(forward[99], [true, true, false]);
    assert_eq!(forward[199], [true, true, true]);
    assert_eq!(s.tick(false, true), [true, true, false]);
    let reverse = s.run(2100, false);
    assert_eq!(reverse[98], [true, true, false]);
    assert_eq!(reverse[99], [true, false, false]);
    assert_eq!(reverse[199], [false; 3]);
}
#[test]
#[ignore = "requires local GX Works2 and compatible native SFC template"]
fn stop_while_starting_and_simultaneous_inputs() {
    for (elapsed, immediate) in [(200, [false; 3]), (1200, [true, false, false])] {
        let mut s = Scan::ready();
        s.run(elapsed, false);
        assert_eq!(s.tick(false, true), immediate);
        assert!(s.run(2200, false).iter().all(|o| !o[2]));
        assert_eq!(s.tick(false, false), [false; 3]);
    }
    let mut s = Scan::new();
    s.tick(false, false);
    assert_eq!(s.tick(true, true), [false; 3]);
    assert!(s.run(2200, false).iter().all(|o| *o == [false; 3]));
}
#[test]
#[ignore = "requires local GX Works2 and compatible native SFC template"]
fn held_start_latched_previous_states_and_restart_interlock() {
    let mut s = Scan::ready();
    s.run(2200, true);
    s.tick(true, true);
    assert_eq!(s.run(2200, true).last(), Some(&[false; 3]));
    s.tick(false, false);
    s.tick(true, false);
    assert_eq!(s.tick(false, false), [true, false, false]);
    let mut s = Scan::new();
    for bit in ["S20", "S22", "S31", "M1000"] {
        s.bits.insert(bit.into(), true);
    }
    assert_eq!(s.tick(true, false), [false; 3]);
    assert_eq!(s.run(2100, true).last(), Some(&[false; 3]));
    s.tick(false, false);
    s.tick(true, false);
    assert_eq!(s.tick(false, false), [true, false, false]);
    let mut s = Scan::ready();
    s.run(2200, false);
    s.tick(false, true);
    s.tick(true, false);
    assert_eq!(s.run(2200, false).last(), Some(&[false; 3]));
}
#[test]
#[ignore = "requires local GX Works2 and compatible native SFC template"]
fn repeated_template_preserves_document_and_bad_coils_refuse_publication() {
    let s = sample();
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("second.gxw");
    let spec = serde_json::from_str(include_str!("fixtures/native-sequence.json")).unwrap();
    let v = save(spec, &s.path, &out, &s.root);
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(
        gxw_reader::sfc::read_project(out.to_str().unwrap()).unwrap()["blocks"],
        s.readback["blocks"]
    );
    let out = tmp.path().join("bad.gxw");
    let bad = serde_json::from_str(include_str!("fixtures/duplicate-coils.json")).unwrap();
    let v = save(bad, &s.path, &out, &s.root);
    assert_eq!(v["ok"], false, "{v}");
    assert!(!out.exists());
}
