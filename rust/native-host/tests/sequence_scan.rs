//! Independent 10 ms model of the plain-ladder and STL motor-sequence examples.
use gx_author::Instruction;
use std::collections::HashMap;

type Outputs = [bool; 3];
struct Scan {
    program: Vec<Instruction>,
    bits: HashMap<String, bool>,
    timers: HashMap<String, u32>,
    rising: HashMap<usize, bool>,
    step_outputs: HashMap<String, Vec<String>>,
    elapsed: u32,
}
impl Scan {
    fn new(stl: bool) -> Self {
        let program = if stl {
            let spec = serde_json::from_str(include_str!("fixtures/duplicate-coils.json")).unwrap();
            gx_author::compile_stl(&spec, "FX3U").unwrap()
        } else {
            gx_author::parse_il(include_str!("fixtures/linear-sequence.il")).unwrap()
        };
        let il = program
            .iter()
            .map(Instruction::body)
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            gx_author::checked_ladder(&il, None, "FX3U").unwrap().len(),
            program.len()
        );
        let mut step_outputs: HashMap<String, Vec<String>> = HashMap::new();
        let mut state = None;
        for ins in &program {
            match ins.op.as_str() {
                "STL" => {
                    state = Some(ins.args[0].clone());
                    step_outputs.insert(ins.args[0].clone(), vec![]);
                }
                "RET" => state = None,
                "OUT" => {
                    if let Some(s) = &state {
                        step_outputs.get_mut(s).unwrap().push(ins.args[0].clone());
                    }
                }
                _ => {}
            }
        }
        Self {
            program,
            bits: HashMap::new(),
            timers: HashMap::new(),
            rising: HashMap::new(),
            step_outputs,
            elapsed: 0,
        }
    }
    fn tick(&mut self, start: bool, stop: bool) -> Outputs {
        self.bits.extend([
            ("X0".into(), start),
            ("X1".into(), stop),
            ("M8002".into(), self.elapsed == 0),
        ]);
        let (mut acc, mut stack, mut state, mut active) = (None, vec![], None, true);
        for (index, i) in self.program.iter().enumerate() {
            let op = i.op.as_str();
            match op {
                "STL" => {
                    state = Some(&i.args[0]);
                    active = *self.bits.get(&i.args[0]).unwrap_or(&false);
                    acc = None;
                }
                "RET" => {
                    state = None;
                    active = true;
                    acc = None;
                }
                "LD" | "LDI" | "LDP" => {
                    if let Some(bit) = acc {
                        stack.push(bit);
                    }
                    let mut bit = *self.bits.get(&i.args[0]).unwrap_or(&false);
                    if op == "LDP" {
                        let previous = self.rising.insert(index, bit).unwrap_or(false);
                        bit = bit && !previous;
                    }
                    acc = Some(bit ^ (op == "LDI"));
                }
                "AND" | "ANI" | "OR" | "ORI" => {
                    let b =
                        *self.bits.get(&i.args[0]).unwrap_or(&false) ^ matches!(op, "ANI" | "ORI");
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
                    let enabled = acc.take().unwrap_or(state.is_some()) && active;
                    if !active {
                        continue;
                    }
                    let target = &i.args[0];
                    if i.args.len() == 2 {
                        assert!(
                            matches!(target.as_str(), "T0" | "T1" | "T2" | "T3")
                                && i.args[1] == "K10"
                        );
                        let t = self.timers.entry(target.clone()).or_default();
                        *t = if enabled { *t + 10 } else { 0 };
                        self.bits.insert(target.clone(), *t >= 1000);
                    } else if op == "OUT" {
                        self.bits.insert(target.clone(), enabled);
                    } else if enabled {
                        self.bits.insert(target.clone(), op == "SET");
                        if let Some(s) =
                            state.filter(|s| op == "SET" && target.starts_with('S') && target != *s)
                        {
                            self.bits.insert(s.clone(), false);
                            for dev in &self.step_outputs[s] {
                                self.bits.insert(dev.clone(), false);
                                self.timers.remove(dev);
                            }
                        }
                    }
                }
                "END" => break,
                other => panic!("unhandled example instruction {other}"),
            }
        }
        assert!(stack.is_empty());
        let active = if self.step_outputs.is_empty() {
            (100..106)
                .filter(|n| self.bits.get(&format!("M{n}")) == Some(&true))
                .count()
        } else {
            self.step_outputs
                .keys()
                .filter(|k| self.bits.get(*k) == Some(&true))
                .count()
        };
        assert_eq!(active, 1);
        self.elapsed += 10;
        ["Y0", "Y1", "Y2"].map(|y| *self.bits.get(y).unwrap_or(&false))
    }
    fn ready() -> Self {
        let mut s = Self::new(false);
        assert_eq!(s.tick(false, false), [false; 3]);
        assert_eq!(s.tick(true, false), [true, false, false]);
        s
    }
    fn run(&mut self, ms: u32, held: bool) -> Vec<Outputs> {
        (0..ms / 10).map(|_| self.tick(held, false)).collect()
    }
}

#[test]
fn forward_reverse_and_interrupt_while_starting() {
    let mut p = Scan::ready();
    let seq = p.run(2100, false);
    assert_eq!(seq[98], [true, false, false]);
    assert_eq!(seq[99], [true, true, false]);
    assert_eq!(seq[199], [true; 3]);
    assert_eq!(p.tick(false, true), [true, true, false]);
    let rev = p.run(2100, false);
    assert_eq!(rev[98], [true, true, false]);
    assert_eq!(rev[99], [true, false, false]);
    assert_eq!(rev[199], [false; 3]);
    for (ms, immediate) in [(200, [false; 3]), (1200, [true, false, false])] {
        let mut p = Scan::ready();
        p.run(ms, false);
        assert_eq!(p.tick(false, true), immediate);
        assert!(p.run(2100, false).iter().all(|v| !v[2]));
        assert_eq!(p.tick(false, false), [false; 3]);
    }
}
#[test]
fn held_start_simultaneous_stop_and_early_restart() {
    let mut p = Scan::ready();
    p.run(2200, true);
    p.tick(true, true);
    assert_eq!(p.run(2200, true).last(), Some(&[false; 3]));
    p.tick(false, false);
    assert_eq!(p.tick(true, false), [true, false, false]);
    let mut p = Scan::new(false);
    assert_eq!(p.tick(true, true), [false; 3]);
    p.tick(false, false);
    p.tick(true, false);
    p.run(2200, false);
    p.tick(false, true);
    p.tick(true, false);
    assert_eq!(p.run(2200, false).last(), Some(&[false; 3]));
}
#[test]
fn stl_and_plain_ladder_output_events_match_within_two_scans() {
    let mut records = vec![];
    for stl in [false, true] {
        let mut p = Scan::new(stl);
        let mut prev = [false; 3];
        let mut changes = vec![];
        for t in 0..700 {
            let v = p.tick(t == 1, t == 350);
            if v != prev {
                changes.push((p.elapsed, v));
                prev = v;
            }
        }
        let outputs: Vec<_> = changes.iter().map(|(_, v)| *v).collect();
        assert_eq!(
            outputs,
            [
                [true, false, false],
                [true, true, false],
                [true; 3],
                [true, true, false],
                [true, false, false],
                [false; 3]
            ]
        );
        records.push(changes);
    }
    for (a, b) in records[0].iter().zip(&records[1]) {
        assert!(a.0.abs_diff(b.0) <= 20);
    }
}
