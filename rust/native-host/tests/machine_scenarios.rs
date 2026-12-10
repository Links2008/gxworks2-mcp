//! Read the actual generated ladder/SFC file, then exercise the original station
//! requirements using a 10 ms scan. These are offline model assertions.
use gx_author::{parse_il, Instruction, Workspace};
use gxw_reader::{project::Project, tokens};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    env, fs,
    sync::{Mutex, OnceLock},
};

#[derive(Copy, Clone, Debug, PartialEq)]
enum Station {
    Drill,
    Handling,
}
#[derive(Clone)]
struct Node {
    bit: String,
    actions: Vec<Instruction>,
    edges: Vec<(usize, Vec<Instruction>)>,
}
struct Machine {
    station: Station,
    nodes: Vec<Node>,
    common: Vec<Instruction>,
    step_count: usize,
}
impl Machine {
    fn load(station: Station, sfc: bool) -> Self {
        let (source, spec, count) = match station {
            Station::Drill => (
                include_str!("fixtures/drilling.il"),
                include_str!("fixtures/drilling.json"),
                8,
            ),
            Station::Handling => (
                include_str!("fixtures/handling.il"),
                include_str!("fixtures/handling.json"),
                10,
            ),
        };
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("工位验收.gxw");
        if sfc {
            let root = env::var("GXWORKS2_LADDER_NATIVE_TEST_ROOT").expect("set native test root");
            let template = env::var("GXWORKS2_SFC_TEST_TEMPLATE").expect("set SFC template");
            let spec: Value = serde_json::from_str(spec).unwrap();
            let r=gx_native_host::call("gx_sfc_write",&json!({"path":path,"template_path":template,"installation_root":root,"spec":spec,"confirm":true})).unwrap().unwrap();
            assert_eq!(r["ok"], true, "{r}");
            assert_eq!(r["compiledReadback"], true);
            let doc = gxw_reader::sfc::read_project(path.to_str().unwrap()).unwrap();
            let blocks = doc["blocks"].as_array().unwrap();
            let chart = blocks.iter().find(|b| b["scanBlock"] == false).unwrap();
            let control = blocks.iter().find(|b| b["scanBlock"] == true).unwrap();
            let mut nodes = vec![];
            for s in chart["steps"].as_array().unwrap() {
                assert_eq!(s["number"], nodes.len());
                nodes.push(Node {
                    bit: s["state"].as_str().unwrap().into(),
                    actions: parse_il(s["il"].as_str().unwrap()).unwrap(),
                    edges: vec![],
                });
            }
            for e in chart["transitions"].as_array().unwrap() {
                let src = e["source"].as_u64().unwrap() as usize;
                let dest = e["target"].as_u64().unwrap() as usize;
                nodes[src]
                    .edges
                    .push((dest, parse_il(e["whenIl"].as_str().unwrap()).unwrap()));
            }
            assert_eq!(nodes.len(), count);
            let common = parse_il(control["steps"][0]["il"].as_str().unwrap()).unwrap();
            if station == Station::Handling {
                for (i, n) in nodes.iter().enumerate() {
                    assert_eq!(n.edges.len(), 1);
                    assert_eq!(n.edges[0].0, (i + 1) % 10);
                }
            }
            Self {
                station,
                nodes,
                common,
                step_count: count,
            }
        } else {
            // The legacy station ladder fixtures were verified from the saved POU source.
            static ENV_LOCK: Mutex<()> = Mutex::new(());
            let _guard = ENV_LOCK.lock().unwrap();
            let home = tmp.path().join("store");
            let old = env::var_os("GXWORKS2_MCP_HOME");
            env::set_var("GXWORKS2_MCP_HOME", &home);
            let ws = Workspace::new(&home);
            let prepared = ws
                .call(
                    "gx_program_create",
                    &json!({"cpu":"FX3U","name":"station","il":source}),
                )
                .unwrap()
                .unwrap();
            assert!(prepared["il"].is_string(), "{prepared}");
            let r = gx_native_host::call(
                "gx_write_project",
                &json!({"name":"station","path":path,"confirm":true}),
            )
            .unwrap()
            .unwrap();
            match old {
                Some(value) => env::set_var("GXWORKS2_MCP_HOME", value),
                None => env::remove_var("GXWORKS2_MCP_HOME"),
            }
            assert_eq!(r["ok"], true, "{r}");
            assert_eq!(r["sourceReadback"], true);
            let mut p = Project::open(path.to_str().unwrap()).unwrap();
            let main = p
                .entries
                .iter()
                .find(|e| e.name == "MAIN.Program.pou")
                .cloned()
                .unwrap();
            let data = p.payload(&main).unwrap();
            let decoded = tokens::pou(&data, &p.cpu, &p.encoding);
            let common = parse_il(decoded["il"].as_str().unwrap()).unwrap();
            assert_eq!(common, parse_il(source).unwrap());
            assert!(fs::metadata(path).unwrap().len() > 0);
            Self {
                station,
                nodes: vec![],
                common,
                step_count: count,
            }
        }
    }
}
fn machine(station: Station, sfc: bool) -> &'static Machine {
    static DL: OnceLock<Machine> = OnceLock::new();
    static DS: OnceLock<Machine> = OnceLock::new();
    static HL: OnceLock<Machine> = OnceLock::new();
    static HS: OnceLock<Machine> = OnceLock::new();
    match (station, sfc) {
        (Station::Drill, false) => &DL,
        (Station::Drill, true) => &DS,
        (Station::Handling, false) => &HL,
        (Station::Handling, true) => &HS,
    }
    .get_or_init(|| Machine::load(station, sfc))
}
struct Plc {
    machine: &'static Machine,
    bits: HashMap<String, bool>,
    timers: HashMap<String, u32>,
    ms: u32,
}
impl Plc {
    fn bit(&self, key: &str) -> bool {
        self.bits.get(key).copied().unwrap_or(false)
    }
    fn eval(&mut self, code: &[Instruction], action: bool) -> Option<bool> {
        let (mut acc, mut stack) = (None, Vec::new());
        for i in code {
            let op = i.op.as_str();
            if op == "END" {
                continue;
            }
            match op {
                "LD" | "LDI" => {
                    if let Some(v) = acc {
                        stack.push(v)
                    }
                    acc = Some(self.bit(&i.args[0]) ^ (op == "LDI"));
                }
                "AND" | "ANI" | "OR" | "ORI" => {
                    let b = self.bit(&i.args[0]) ^ matches!(op, "ANI" | "ORI");
                    acc = Some(if matches!(op, "AND" | "ANI") {
                        acc.unwrap() && b
                    } else {
                        acc.unwrap() || b
                    });
                }
                "ANB" | "ORB" => {
                    let a = stack.pop().unwrap();
                    let b = acc.unwrap();
                    acc = Some(if op == "ANB" { a && b } else { a || b });
                }
                "OUT" | "SET" | "RST" => {
                    let enabled = acc.take().unwrap_or(action);
                    let d = &i.args[0];
                    if i.args.len() == 2 {
                        assert!(
                            op == "OUT"
                                && matches!(d.as_str(), "T250" | "T251" | "T252" | "T253" | "T254")
                        );
                        let ms = self.timers.entry(d.clone()).or_default();
                        if enabled {
                            *ms += 10;
                        }
                        let limit =
                            i.args[1].strip_prefix('K').unwrap().parse::<u32>().unwrap() * 100;
                        self.bits.insert(d.clone(), *ms >= limit);
                    } else if op == "OUT" {
                        self.bits.insert(d.clone(), enabled);
                    } else if enabled {
                        self.bits.insert(d.clone(), op == "SET");
                        if op == "RST" && d.starts_with('T') {
                            self.timers.insert(d.clone(), 0);
                        }
                    }
                }
                other => panic!("Unsupported instruction in station readback: {other}"),
            }
        }
        assert!(stack.is_empty());
        acc
    }
    fn state(&self, i: usize) -> bool {
        if self.machine.nodes.is_empty() {
            self.bit(&format!("M{}", 200 + i))
        } else {
            self.bit(&self.machine.nodes[i].bit)
        }
    }
    fn tick(&mut self, inputs: &[(&str, bool)]) {
        for &(k, v) in inputs {
            self.bits.insert(k.into(), v);
        }
        self.bits.insert("M8002".into(), self.ms == 0);
        let m = self.machine;
        let active: Vec<usize> = m
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| self.bit(&n.bit))
            .map(|(i, _)| i)
            .collect();
        for &i in &active {
            self.eval(&m.nodes[i].actions, true);
        }
        for &i in &active {
            if let Some((dest, _)) = m.nodes[i]
                .edges
                .iter()
                .find(|(_, condition)| self.eval(condition, false) == Some(true))
            {
                self.bits.insert(m.nodes[i].bit.clone(), false);
                self.bits.insert(m.nodes[*dest].bit.clone(), true);
            }
        }
        self.eval(&m.common, false);
        self.ms += 10;
        assert_eq!((0..m.step_count).filter(|&n| self.state(n)).count(), 1);
        let pairs: &[(&str, &str)] = if m.station == Station::Drill {
            &[("Y0", "Y3"), ("Y1", "Y2")]
        } else {
            &[("Y0", "Y1"), ("Y2", "Y3"), ("Y4", "Y5")]
        };
        for &(a, b) in pairs {
            assert!(!(self.bit(a) && self.bit(b)));
        }
        if self.bit("M500") {
            let n = if m.station == Station::Drill { 4 } else { 6 };
            assert!(!(0..n).any(|i| self.bit(&format!("Y{i}"))));
        }
    }
    fn run(&mut self, ms: u32, inputs: &[(&str, bool)]) {
        for _ in 0..ms / 10 {
            self.tick(inputs);
        }
    }
    fn start(&mut self) {
        self.tick(&[("X0", true)]);
        self.tick(&[("X0", false)]);
        if self.machine.station == Station::Drill {
            self.tick(&[]);
        }
    }
    fn ready(station: Station, sfc: bool) -> Self {
        let mut p = Self {
            machine: machine(station, sfc),
            bits: HashMap::new(),
            timers: HashMap::new(),
            ms: 0,
        };
        if station == Station::Drill {
            p.tick(&[("X6", true), ("X3", true)]);
        } else {
            p.tick(&[("X5", true), ("X11", true)]);
        }
        p.start();
        assert!(p.state(1) && p.bit("Y0"));
        p
    }
    fn reach(&mut self, n: usize, inputs: &[(&str, bool)]) {
        for _ in 0..400 {
            self.tick(inputs);
            if self.state(n) {
                return;
            }
        }
        panic!("unreached state {n}")
    }
    fn drill_to(&mut self, n: usize) {
        for (i, inputs) in [
            (2, &[("X4", true)][..]),
            (3, &[("X6", false)]),
            (4, &[("X5", true)]),
            (5, &[]),
            (6, &[("X6", true)]),
        ] {
            if n >= i {
                self.reach(i, inputs);
            } else {
                break;
            }
        }
    }
    fn at_b(&mut self, occupied: bool) {
        self.tick(&[("X5", false), ("X4", true)]);
        assert!(self.state(2) && self.bit("Y4"));
        self.run(1000, &[]);
        assert!(self.state(3) && self.bit("Y1"));
        self.tick(&[("X4", false), ("X5", true)]);
        assert!(self.state(4) && self.bit("Y2"));
        self.tick(&[
            ("X5", false),
            ("X11", false),
            ("X6", true),
            ("X10", true),
            ("X12", occupied),
        ]);
        assert!(self.state(5));
    }
}

fn drilling(sfc: bool) {
    let fresh = || Plc::ready(Station::Drill, sfc);
    for i in 1..=6 {
        let mut p = fresh();
        p.drill_to(i);
        p.run(100, &[]);
        p.tick(&[("X1", true)]);
        let time = p.timers.clone();
        p.run(4000, &[("X1", false)]);
        assert!(p.state(i) && !p.bit("Y4") && p.timers == time);
        assert!((1..=3).any(|n| p.bit(&format!("Y{n}"))) == false);
        assert_eq!(p.bit("Y0"), i != 6);
        p.start();
        assert!(p.state(i) && p.bit("M0"));
    }
    for (i, delay, reason) in [(1, 2100, "M501"), (3, 3100, "M502")] {
        let mut p = fresh();
        p.drill_to(i);
        p.run(delay, &[]);
        assert!(p.bit("Y4") && p.bit(reason));
        p.start();
        assert!(p.bit("Y4"));
        p.tick(&[("X10", true)]);
        p.tick(&[("X10", false)]);
        p.tick(&[]);
        assert!(p.state(0) && !p.bit("Y4") && !p.bit("M0"));
    }
    let mut p = fresh();
    p.drill_to(3);
    p.tick(&[("X2", true)]);
    assert!(p.bit("Y4"));
    p.tick(&[("X10", true)]);
    p.tick(&[("X2", false)]);
    p.run(100, &[]);
    assert!(p.bit("Y4"));
    p.tick(&[("X10", false)]);
    p.tick(&[("X10", true)]);
    p.tick(&[("X10", false)]);
    p.tick(&[]);
    assert!(p.state(0) && !p.bit("Y4"));
    for continuous in [false, true] {
        let mut p = fresh();
        p.tick(&[("X7", continuous)]);
        p.drill_to(6);
        p.reach(7, &[]);
        p.run(1000, &[]);
        assert!(p.state(7));
        assert!((0..4).any(|n| p.bit(&format!("Y{n}"))) == false);
        p.reach(0, &[("X3", false), ("X4", false), ("X5", false)]);
        p.run(100, &[("X3", true)]);
        assert_eq!(p.state(1), continuous);
        if !continuous {
            p.start();
            assert!(p.state(1));
        }
    }
    let mut p = fresh();
    p.reach(2, &[("X4", true)]);
    p.run(290, &[("X6", false)]);
    assert!(p.state(2));
    p.tick(&[]);
    assert!(p.state(3));
    p.reach(4, &[("X5", true)]);
    p.run(790, &[]);
    assert!(p.state(4));
    p.tick(&[]);
    assert!(p.state(5));
}
fn handling(sfc: bool) {
    let fresh = || Plc::ready(Station::Handling, sfc);
    let mut p = fresh();
    p.at_b(false);
    p.tick(&[]);
    assert!(p.state(6) && p.bit("Y0"));
    p.tick(&[("X6", false), ("X7", true)]);
    assert!(p.state(7) && p.bit("Y5"));
    p.run(990, &[]);
    assert!(p.state(7));
    p.tick(&[]);
    assert!(p.state(8) && p.bit("Y1"));
    p.tick(&[("X7", false), ("X6", true)]);
    assert!(p.state(9) && p.bit("Y3"));
    p.tick(&[("X6", false), ("X10", false), ("X5", true), ("X11", true)]);
    assert!(p.state(0));
    p.tick(&[]);
    assert!(p.state(1) && p.bit("Y0"));
    let mut p = fresh();
    p.at_b(true);
    p.run(12000, &[]);
    assert!(p.state(5) && p.bit("Y4") && !p.bit("Y0") && !p.bit("Y6"));
    p.tick(&[("X12", false)]);
    assert!(p.state(6) && p.bit("Y0"));
    let mut p = fresh();
    p.at_b(false);
    p.tick(&[]);
    p.tick(&[("X12", true)]);
    assert!(p.bit("M500") && p.bit("Y6"));
    p.tick(&[("X12", false)]);
    p.start();
    assert!(p.bit("M500"));
    let mut p = fresh();
    p.tick(&[("X5", false), ("X4", true)]);
    p.run(400, &[]);
    p.tick(&[("X1", true)]);
    let time = p.timers.clone();
    p.run(2000, &[("X1", false)]);
    assert!(p.state(2) && p.bit("Y4") && p.timers == time);
    assert!([0, 1, 2, 3, 5].iter().any(|n| p.bit(&format!("Y{n}"))) == false);
    p.start();
    p.run(600, &[]);
    assert!(p.state(3));
    let mut p = fresh();
    p.tick(&[("X5", false)]);
    p.run(10100, &[]);
    assert!(p.bit("M500") && p.bit("Y6"));
    p.tick(&[("X3", true)]);
    p.tick(&[("X3", false)]);
    assert!(p.state(0) && !p.bit("M500"));
    p.start();
    assert!(p.state(0) && !p.bit("Y0"));
    p.tick(&[("X5", true)]);
    p.start();
    assert!(p.state(1));
    let mut p = fresh();
    p.tick(&[("X2", true)]);
    p.tick(&[("X3", true)]);
    p.tick(&[("X2", false)]);
    assert!(p.bit("M500"));
    p.tick(&[("X3", false)]);
    p.tick(&[("X3", true)]);
    p.tick(&[("X3", false)]);
    assert!(p.state(0) && !p.bit("M500") && !p.bit("M0"));
    let mut p = fresh();
    p.tick(&[("X10", true)]);
    assert!(p.bit("M500") && p.bit("Y6"));
    let mut p = fresh();
    p.at_b(false);
    p.tick(&[]);
    p.tick(&[("X6", false), ("X7", true), ("X12", true)]);
    assert!(p.bit("M500") && !p.bit("Y5"));
}
#[test]
fn drilling_ladder() {
    drilling(false)
}
#[test]
fn handling_ladder() {
    handling(false)
}
#[test]
#[ignore = "requires real local GX Works2 and compatible native SFC template"]
fn drilling_sfc() {
    drilling(true)
}
#[test]
#[ignore = "requires real local GX Works2 and compatible native SFC template"]
fn handling_sfc() {
    handling(true)
}
#[test]
fn short_commented_ladder_rungs() {
    for kind in [Station::Drill, Station::Handling] {
        let p = &machine(kind, false).common;
        let (mut depth, mut stack) = (None, vec![]);
        for i in p {
            match i.op.as_str() {
                "LD" | "LDI" => {
                    if let Some(d) = depth {
                        stack.push(d);
                    }
                    depth = Some(1u32);
                }
                "AND" | "ANI" => depth = Some(depth.unwrap() + 1),
                "OR" | "ORI" => depth = Some(depth.unwrap().max(1)),
                "ANB" | "ORB" => {
                    let a = stack.pop().unwrap();
                    let b = depth.unwrap();
                    depth = Some(if i.op == "ANB" { a + b } else { a.max(b) });
                }
                "OUT" | "SET" | "RST" => {
                    assert!(depth.take().unwrap() <= 4 && i.note.is_some(), "{i:?}");
                }
                _ => {}
            }
        }
        assert!(stack.is_empty());
    }
}
