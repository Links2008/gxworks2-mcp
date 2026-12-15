use crate::Result;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    thread,
    time::{Duration, Instant},
};

pub trait Backend {
    fn pid(&self) -> u32;
    fn ensure_instance(&self) -> Result<()>;
    fn read(&mut self, device: &str) -> Result<i32>;
    fn read_pair(&mut self, low: &str, high: &str) -> Result<i32> {
        Ok((self.read(low)? & 0xffff) | ((self.read(high)? & 0xffff) << 16))
    }
    fn input(&mut self, device: &str, value: i32) -> Result<()>;
}
#[derive(Clone)]
struct Point {
    source: String,
    key: String,
    high: Option<String>,
    bits: u8,
    signed: bool,
}
impl Point {
    fn new(device: &str, kind: Option<&str>) -> Result<Self> {
        let s = device.to_ascii_uppercase();
        let split = s
            .find(|c: char| c.is_ascii_digit())
            .ok_or("invalid FX simulator device")?;
        let (f, n) = s.split_at(split);
        if !n.bytes().all(|v| v.is_ascii_digit()) {
            return Err("invalid FX simulator device".into());
        }
        let oct = matches!(f, "X" | "Y");
        let n = u32::from_str_radix(n, if oct { 8 } else { 10 })
            .map_err(|_| "invalid FX device number")?;
        let max = match f {
            "C" | "CN" | "X" | "Y" => 256,
            "T" | "TN" => 512,
            "M" => 7680,
            "S" => 4096,
            "D" => 8512,
            _ => return Err("仅支持 X/Y/M/S/T/TN/C/CN/D".into()),
        };
        if n >= max && !(f == "M" && (8000..8512).contains(&n)) {
            return Err("超出已验证的模拟器软元件范围".into());
        }
        let bit = !matches!(f, "D" | "TN" | "CN");
        let wide = f == "CN" && n >= 200;
        let fmt = kind.unwrap_or(if bit {
            "bit"
        } else if wide {
            "int32"
        } else {
            "uint16"
        });
        let (bits, signed) = match fmt {
            "bit" if bit => (1, false),
            "uint16" if !bit && !wide => (16, false),
            "int16" if !bit && !wide => (16, true),
            "uint32" if wide || f == "D" && (n < 7999 || (8000..8511).contains(&n)) => (32, false),
            "int32" if wide || f == "D" && (n < 7999 || (8000..8511).contains(&n)) => (32, true),
            _ => return Err("无效的模拟器数据类型或连续地址".into()),
        };
        let family = match f {
            "T" => "TS",
            "C" => "CS",
            s => s,
        };
        let key = if oct {
            format!("{family}{n:o}")
        } else {
            format!("{family}{n}")
        };
        Ok(Self {
            source: device.into(),
            key,
            high: (bits == 32 && !wide).then(|| format!("D{}", n + 1)),
            bits,
            signed,
        })
    }
    fn limits(&self) -> (i64, i64) {
        if self.signed {
            (-(1i64 << (self.bits - 1)), (1i64 << (self.bits - 1)) - 1)
        } else {
            (0, (1i64 << self.bits) - 1)
        }
    }
    fn fetch(&self, b: &mut dyn Backend) -> Result<i64> {
        let mut raw = i64::from(match &self.high {
            Some(high) => b.read_pair(&self.key, high)?,
            None => b.read(&self.key)?,
        });
        if self.bits == 1 && raw != 0 && raw != 1 {
            return Err("模拟器位读数无效".into());
        }
        raw &= (1i64 << self.bits) - 1;
        if self.signed && raw & (1i64 << (self.bits - 1)) != 0 {
            raw -= 1i64 << self.bits
        }
        Ok(raw)
    }
}
type Values = BTreeMap<String, i64>;
type Inputs = Vec<(Point, i32)>;
fn inputs(v: &Value) -> Result<Inputs> {
    let obj = v
        .as_object()
        .filter(|o| !o.is_empty() && o.len() <= 256)
        .ok_or("输入数量须为1..256")?;
    let mut out = vec![];
    let mut seen = BTreeSet::new();
    for (d, v) in obj {
        let p = Point::new(d, None)?;
        let n = v
            .as_i64()
            .filter(|v| *v == 0 || *v == 1)
            .ok_or("输入须为整数0或1")?;
        if !p.key.starts_with('X') || !seen.insert(p.key.clone()) {
            return Err("只允许写入不重复的虚拟 X 输入".into());
        }
        out.push((p, n as i32))
    }
    Ok(out)
}
fn points(devs: &[String], types: &Value) -> Result<Vec<Point>> {
    if devs.is_empty() || devs.len() > 256 {
        return Err("读取数量须为1..256".into());
    }
    if !types.is_null()
        && types
            .as_object()
            .is_none_or(|obj| obj.keys().any(|k| !devs.contains(k)))
    {
        return Err("types 只可指定本批读取的地址".into());
    }
    devs.iter()
        .map(|d| {
            Point::new(
                d,
                types
                    .get(d)
                    .map(|s| s.as_str().ok_or("数据类型必须是字符串"))
                    .transpose()?,
            )
        })
        .collect()
}
fn read(b: &mut dyn Backend, points: &[Point]) -> Result<Values> {
    b.ensure_instance()?;
    let mut result = Values::new();
    for p in points {
        result.insert(p.source.clone(), p.fetch(b)?);
    }
    b.ensure_instance()?;
    Ok(result)
}
fn write(b: &mut dyn Backend, inputs: &Inputs) -> Result<Values> {
    b.ensure_instance()?;
    let mut result = Values::new();
    for (p, n) in inputs {
        b.ensure_instance()?;
        b.input(&p.key, *n)?;
        if p.fetch(b)? != i64::from(*n) {
            return Err(format!("虚拟输入 {} 读回不一致", p.source));
        }
        result.insert(p.source.clone(), i64::from(*n));
    }
    b.ensure_instance()?;
    Ok(result)
}
fn ms(v: &Value, k: &str, default: u64, min: u64, max: u64) -> Result<u64> {
    let n = v
        .get(k)
        .map(|x| x.as_u64().ok_or("invalid timing"))
        .transpose()?
        .unwrap_or(default);
    if n < min || n > max {
        return Err(format!("{k} must be {min}..{max}"));
    }
    Ok(n)
}
fn expectations(v: &Value, types: &Value) -> Result<(Values, Vec<Point>)> {
    let map = v.as_object().ok_or("每步必须有期望值")?;
    let pp = points(&map.keys().cloned().collect::<Vec<_>>(), types)?;
    let mut expected = Values::new();
    for p in &pp {
        let (lo, hi) = p.limits();
        let n = map[&p.source]
            .as_i64()
            .filter(|v| (lo..=hi).contains(v))
            .ok_or("期望值超界")?;
        expected.insert(p.source.clone(), n);
    }
    Ok((expected, pp))
}
struct Step {
    forbidden: Vec<Values>,
    inputs: Inputs,
    expect: Values,
    points: Vec<Point>,
    timeout: u64,
    min: u64,
    hold: u64,
    label: String,
}
pub struct Request(Kind);
enum Kind {
    Read(Vec<Point>),
    Inputs(Inputs),
    Press(Point, u64),
    Verify(Vec<Step>, u64),
}
impl Request {
    pub(crate) fn writes_inputs(&self) -> bool {
        match &self.0 {
            Kind::Read(_) => false,
            Kind::Inputs(_) | Kind::Press(_, _) => true,
            Kind::Verify(steps, _) => steps.iter().any(|step| !step.inputs.is_empty()),
        }
    }
    pub fn parse(tool: &str, a: &Value) -> Result<Self> {
        if tool != "gx_simulator_read" && a["confirm"] != true {
            return Err("操作虚拟 CPU 需要 confirm=true".into());
        }
        let op = match tool {
            "gx_simulator_read" => {
                let devs = a["devices"]
                    .as_array()
                    .ok_or("devices 必须是数组")?
                    .iter()
                    .map(|x| x.as_str().map(str::to_owned).ok_or("invalid device"))
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                Kind::Read(points(&devs, &a["types"])?)
            }
            "gx_simulator_inputs" => Kind::Inputs(inputs(&a["values"])?),
            "gx_simulator_press" => {
                let p = Point::new(a["device"].as_str().ok_or("device is required")?, None)?;
                if !p.key.starts_with('X') {
                    return Err("只允许虚拟 X 按钮".into());
                }
                Kind::Press(p, ms(a, "duration_ms", 100, 20, 2000)?)
            }
            "gx_simulator_verify" => {
                let sample = ms(a, "sample_ms", 20, 5, 200)?;
                let forbid = a
                    .get("forbid")
                    .filter(|v| !v.is_null())
                    .map(|v| v.as_array().ok_or("invalid forbid"))
                    .transpose()?
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                if forbid.len() > 32 {
                    return Err("禁止组合须为至多32个对象".into());
                }
                let forbidden = forbid
                    .iter()
                    .map(|v| {
                        v.as_object()
                            .filter(|o| !o.is_empty() && o.len() <= 256)
                            .ok_or_else(|| "禁止组合需要非空地址表".to_owned())
                    })
                    .collect::<Result<Vec<_>>>()?;
                let mut all = vec![];
                let mut budget = 0;
                for step in a["steps"]
                    .as_array()
                    .filter(|v| !v.is_empty() && v.len() <= 64)
                    .ok_or("验证步骤须为1..64条")?
                {
                    let obj = step.as_object().ok_or("invalid step")?;
                    if obj.keys().any(|k| {
                        ![
                            "inputs",
                            "expect",
                            "timeout_ms",
                            "min_delay_ms",
                            "hold_ms",
                            "types",
                            "label",
                        ]
                        .contains(&k.as_str())
                    }) {
                        return Err("验证步骤字段无效".into());
                    }
                    let mut inp = vec![];
                    if let Some(v) = step.get("inputs") {
                        if v.as_object().is_none_or(|o| !o.is_empty()) {
                            inp = inputs(v)?
                        }
                    }
                    let types = &step["types"];
                    let mut addresses = step["expect"]
                        .as_object()
                        .ok_or("每步必须有期望值")?
                        .clone();
                    for rule in &forbidden {
                        for (addr, v) in *rule {
                            addresses.entry(addr.clone()).or_insert_with(|| v.clone());
                        }
                    }
                    points(&addresses.keys().cloned().collect::<Vec<_>>(), types)?;
                    let subset = |map: &serde_json::Map<String, Value>| -> Value {
                        Value::Object(
                            map.keys()
                                .filter_map(|k| types.get(k).map(|t| (k.clone(), t.clone())))
                                .collect(),
                        )
                    };
                    let (expect, mut pp) = expectations(
                        &step["expect"],
                        &subset(step["expect"].as_object().unwrap()),
                    )?;
                    let mut forbids = vec![];
                    for rule in &forbidden {
                        let (values, extra) =
                            expectations(&Value::Object((*rule).clone()), &subset(rule))?;
                        forbids.push(values);
                        for point in extra {
                            if !pp.iter().any(|q| q.source == point.source) {
                                pp.push(point);
                            }
                        }
                    }
                    if pp.len() > 256 {
                        return Err("单次采样地址不能超过256".into());
                    }
                    let timeout = ms(step, "timeout_ms", 2000, 50, 5000)?;
                    let min = ms(step, "min_delay_ms", 0, 0, timeout)?;
                    let hold = ms(step, "hold_ms", 0, 0, 10000)?;
                    let label = step
                        .get("label")
                        .map(|v| {
                            v.as_str()
                                .filter(|s| s.chars().count() <= 120)
                                .ok_or("invalid label")
                        })
                        .transpose()?
                        .unwrap_or("");
                    budget += timeout + hold;
                    all.push(Step {
                        forbidden: forbids,
                        inputs: inp,
                        expect,
                        points: pp,
                        timeout,
                        min,
                        hold,
                        label: label.into(),
                    });
                }
                if budget > 60000 {
                    return Err("验证等待预算不能超过60秒".into());
                }
                Kind::Verify(all, sample)
            }
            _ => return Err("unknown simulator data operation".into()),
        };
        Ok(Self(op))
    }
}
fn elapsed(t: Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 100000.).round() / 100.
}
pub fn execute_with(b: &mut dyn Backend, req: Request) -> Result<Value> {
    let pid = b.pid();
    match req.0 {
        Kind::Read(pp) => Ok(
            json!({"ok":true,"source":"GX Simulator2 / FXSimRun2","pid":pid,"values":read(b,&pp)?,"physicalPlc":false}),
        ),
        Kind::Inputs(v) => {
            Ok(json!({"ok":true,"pid":pid,"values":write(b,&v)?,"physicalPlc":false}))
        }
        Kind::Press(p, t) => {
            b.ensure_instance()?;
            if p.fetch(b)? != 0 {
                return Err("输入已按下，请先释放".into());
            }
            let result =
                write(b, &vec![(p.clone(), 1)]).map(|_| thread::sleep(Duration::from_millis(t)));
            write(b, &vec![(p.clone(), 0)])
                .map_err(|e| format!("无法确认原仿真实例已释放 {}: {e}", p.source))?;
            result?;
            Ok(json!({"ok":true,"pid":pid,"device":p.source,"released":true,"physicalPlc":false}))
        }
        Kind::Verify(steps, sample) => {
            let begin = Instant::now();
            let mut trace = vec![];
            let mut timeline = VecDeque::new();
            let mut last = None;
            let mut gap = 0f64;
            let mut sample_count = 0;
            let mut truncated = false;
            let mut ok = true;
            for (index, step) in steps.iter().enumerate() {
                b.ensure_instance()?;
                if !step.inputs.is_empty() {
                    write(b, &step.inputs)?;
                }
                let now = Instant::now();
                let mut matched = None;
                let mut n = 0;
                let (reason, values, blocked) = loop {
                    let values = read(b, &step.points)?;
                    let time = Instant::now();
                    let dt = elapsed(now);
                    n += 1;
                    sample_count += 1;
                    if let Some(prev) = last {
                        gap = gap.max(time.duration_since(prev).as_secs_f64() * 1000.)
                    }
                    last = Some(time);
                    if timeline
                        .back()
                        .is_none_or(|v: &Value| v["values"] != json!(values))
                    {
                        timeline
                            .push_back(json!({"step":index,"atMs":elapsed(begin),"values":values}));
                        if timeline.len() > 256 {
                            timeline.pop_front();
                            truncated = true
                        }
                    }
                    let blocked = step
                        .forbidden
                        .iter()
                        .find(|p| p.iter().all(|(k, v)| values.get(k) == Some(v)));
                    if blocked.is_some() {
                        break ("forbidden_combination", values, blocked);
                    }
                    let equal = step.expect.iter().all(|(k, v)| values.get(k) == Some(v));
                    if matched.is_none() {
                        if equal {
                            if dt + 0.001 < (step.min as f64) {
                                break ("too_early", values, None);
                            }
                            matched = Some(time)
                        } else if dt >= step.timeout as f64 {
                            break ("timeout", values, None);
                        }
                    } else if !equal {
                        break ("hold_broken", values, None);
                    }
                    if matched.is_some_and(|m| {
                        time.duration_since(m).as_secs_f64() * 1000. + 0.001 >= step.hold as f64
                    }) {
                        break ("passed", values, None);
                    }
                    let remaining = match matched {
                        Some(start) => {
                            Duration::from_millis(step.hold).saturating_sub(start.elapsed())
                        }
                        None => Duration::from_millis(step.timeout).saturating_sub(now.elapsed()),
                    };
                    thread::sleep(Duration::from_millis(sample).min(remaining));
                };
                ok = reason == "passed";
                trace.push(json!({"step":index,"label":step.label,"passed":ok,"reason":reason,"expected":step.expect,"actual":values,"samples":n,"matchedAtMs":matched.map(|t|(t.duration_since(now).as_secs_f64()*100000.).round()/100.),"elapsedMs":elapsed(now),"forbidden":blocked}));
                if !ok {
                    break;
                }
            }
            Ok(
                json!({"ok":ok,"pid":pid,"trace":trace,"elapsedMs":elapsed(begin),"source":"real GX Simulator2","physicalPlc":false,"timeline":timeline,"timelineTruncated":truncated,"samples":sample_count,"sampleIntervalMs":sample,"maxSampleGapMs":(gap*100.).round()/100.,"coverage":"sampled; sub-sample changes are not proven absent"}),
            )
        }
    }
}
use std::collections::VecDeque;
