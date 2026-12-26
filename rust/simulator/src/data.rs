use crate::Result;
#[path = "pulse.rs"]
mod pulse;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    thread,
    time::{Duration, Instant},
};

pub trait Backend {
    fn batch_inputs(&mut self, _: &[(String, i32)]) -> Result<bool> {
        Ok(false)
    }
    fn pid(&self) -> u32;
    fn q_series(&self) -> bool {
        false
    }
    fn batch(&mut self, _: &[&str]) -> Result<Option<Vec<i32>>> {
        Ok(None)
    }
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
    fn new(device: &str, kind: Option<&str>, q: bool) -> Result<Self> {
        if q {
            return Self::q_point(device, kind);
        }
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
    fn q_point(device: &str, kind: Option<&str>) -> Result<Self> {
        let (mut key, lo, hi, high) = gx_author::q_layout(device, kind)?;
        if key.starts_with(['T', 'C']) && key.as_bytes()[1].is_ascii_digit() {
            key.insert(1, 'S')
        }
        Ok(Self {
            source: device.into(),
            key,
            high,
            bits: if hi == 1 {
                1
            } else if hi > 65535 {
                32
            } else {
                16
            },
            signed: lo < 0,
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
        let raw = i64::from(match &self.high {
            Some(high) => b.read_pair(&self.key, high)?,
            None => b.read(&self.key)?,
        });
        self.convert(raw)
    }
    fn convert(&self, mut raw: i64) -> Result<i64> {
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
fn inputs(v: &Value, q: bool) -> Result<Inputs> {
    let obj = v
        .as_object()
        .filter(|o| !o.is_empty() && o.len() <= 256)
        .ok_or("输入数量须为1..256")?;
    if q && obj.len() > 128 {
        return Err("Q 复测每步至多 128 输入".into());
    }
    let mut out = vec![];
    let mut seen = BTreeSet::new();
    for (d, v) in obj {
        let p = Point::new(d, None, q)?;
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
fn points(devs: &[String], types: &Value, q: bool) -> Result<Vec<Point>> {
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
                q,
            )
        })
        .collect()
}
fn read(b: &mut dyn Backend, points: &[Point]) -> Result<Values> {
    b.ensure_instance()?;
    let mut result = Values::new();
    if b.q_series() {
        let keys: Vec<_> = points
            .iter()
            .flat_map(|p| std::iter::once(p.key.as_str()).chain(p.high.as_deref()))
            .collect();
        let words = b
            .batch(&keys)?
            .filter(|v| v.len() == keys.len())
            .ok_or("Q 批读点数不符")?;
        let mut it = words.into_iter();
        for p in points {
            let lo = it.next().ok_or("缺少 Q 低字")?;
            let raw = if p.high.is_some() {
                (lo & 65535) | ((it.next().ok_or("缺少 Q 高字")? & 65535) << 16)
            } else {
                lo
            };
            result.insert(p.source.clone(), p.convert(i64::from(raw))?);
        }
    } else {
        for p in points {
            result.insert(p.source.clone(), p.fetch(b)?);
        }
    }
    b.ensure_instance()?;
    Ok(result)
}
fn write(b: &mut dyn Backend, inputs: &Inputs) -> Result<Values> {
    b.ensure_instance()?;
    let mut result = Values::new();
    if b.q_series() && !inputs.is_empty() {
        let values = inputs
            .iter()
            .map(|(p, n)| (p.key.clone(), *n))
            .collect::<Vec<_>>();
        if b.batch_inputs(&values)? {
            return Ok(inputs
                .iter()
                .map(|(p, n)| (p.source.clone(), i64::from(*n)))
                .collect());
        }
    }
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
fn expectations(v: &Value, types: &Value, q: bool) -> Result<(Values, Vec<Point>)> {
    let map = v.as_object().ok_or("每步必须有期望值")?;
    let pp = points(&map.keys().cloned().collect::<Vec<_>>(), types, q)?;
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
    types: Value,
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
        Self::parse_for(tool, a, false)
    }
    pub fn parse_for(tool: &str, a: &Value, q: bool) -> Result<Self> {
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
                Kind::Read(points(&devs, &a["types"], q)?)
            }
            "gx_simulator_inputs" => Kind::Inputs(inputs(&a["values"], q)?),
            "gx_simulator_press" => {
                let p = Point::new(a["device"].as_str().ok_or("device is required")?, None, q)?;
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
                            inp = inputs(v, q)?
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
                    points(&addresses.keys().cloned().collect::<Vec<_>>(), types, q)?;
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
                        q,
                    )?;
                    let mut forbids = vec![];
                    for rule in &forbidden {
                        let (values, extra) =
                            expectations(&Value::Object((*rule).clone()), &subset(rule), q)?;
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
                        types: if types.as_object().is_some_and(|t| !t.is_empty()) {
                            types.clone()
                        } else {
                            Value::Null
                        },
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
/// Hold the same simulator guard and backend throughout capture, test and cleanup.
pub(crate) fn verify_restoring(b: &mut dyn Backend, req: Request) -> Result<Value> {
    let Kind::Verify(steps, _) = &req.0 else {
        return Err("expected steps".into());
    };
    let mut seen = BTreeSet::new();
    let mut saved = vec![];
    for (p, _) in steps.iter().flat_map(|s| &s.inputs) {
        if seen.insert(p.key.clone()) {
            b.ensure_instance()?;
            saved.push((p.clone(), p.fetch(b)? as i32));
        }
    }
    let result = execute_with(b, req);
    let mut errors = vec![];
    for item in saved {
        if let Err(e) = write(b, &vec![item.clone()]) {
            errors.push(format!("{}: {e}", item.0.source));
        }
    }
    if !errors.is_empty() {
        return Err(format!("虚拟输入未全部还原，请复核模拟器 {errors:?}"));
    }
    let mut report = result?;
    report["inputsRestored"] = json!(true);
    Ok(report)
}
fn elapsed(t: Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 100000.).round() / 100.
}
pub fn execute_with(b: &mut dyn Backend, req: Request) -> Result<Value> {
    let pid = b.pid();
    match req.0 {
        Kind::Read(pp) => Ok(
            json!({"ok":true,"source":if b.q_series(){"GX Simulator2 / QnXSimRun2"}else{"GX Simulator2 / FXSimRun2"},"pid":pid,"values":read(b,&pp)?,"physicalPlc":false}),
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
                    if timeline.back().is_none_or(|v: &Value| {
                        v["values"] != json!(values) || v["types"] != step.types
                    }) {
                        let mut frame = json!({"step":index,"atMs":elapsed(begin),"values":values});
                        if !step.types.is_null() {
                            frame["types"] = step.types.clone();
                        }
                        timeline.push_back(frame);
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

fn capture_points(a: &Value, q: bool) -> Result<Vec<Point>> {
    let names = a["devices"]
        .as_array()
        .filter(|n| !n.is_empty() && n.len() <= 64)
        .ok_or("录波需要 1–64 个地址")?
        .iter()
        .map(|d| d.as_str().map(String::from).ok_or("无效地址"))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let list = points(&names, &a["types"], q)?;
    let mut used = BTreeSet::new();
    for p in &list {
        if !used.insert(p.key.clone()) || p.high.as_ref().is_some_and(|h| !used.insert(h.clone())) {
            return Err("录波地址重复或重叠".into());
        }
    }
    let t = &a["trigger"];
    let p = list
        .iter()
        .find(|p| t["device"] == p.source)
        .ok_or("trigger.device 必须在 devices 中")?;
    let (l, h) = p.limits();
    match t["op"].as_str() {
        Some("rising" | "falling") if p.bits == 1 && t.get("value").is_none() => (),
        Some("change") if t.get("value").is_none() => (),
        Some("eq" | "ne" | "lt" | "gt" | "le" | "ge")
            if t["value"].as_i64().is_some_and(|n| (l..=h).contains(&n)) =>
        {
            ()
        }
        _ => return Err("边沿仅适用位，比较触发须提供范围内的 value".into()),
    }
    let pre = ms(a, "pre_samples", 25, 0, 512)?;
    let post = ms(a, "post_samples", 25, 0, 512)?;
    if (pre + post + 1) * list.len() as u64 > 32000 {
        return Err("采样点与窗口乘积过大".into());
    }
    ms(a, "sample_ms", 20, 5, 200)?;
    ms(a, "timeout_ms", 60000, 100, 3600000)?;
    Ok(list)
}
pub fn check_capture(a: &Value) -> Result<()> {
    check_capture_for(a, false)
}
pub fn check_capture_for(a: &Value, q: bool) -> Result<()> {
    capture_points(a, q).map(|_| ())
}
fn triggered(t: &Value, prev: Option<i64>, v: i64) -> bool {
    let n = t["value"].as_i64().unwrap_or(0);
    match t["op"].as_str() {
        Some("rising") => prev == Some(0) && v == 1,
        Some("falling") => prev == Some(1) && v == 0,
        Some("change") => prev.is_some_and(|x| x != v),
        Some("eq") => v == n,
        Some("ne") => v != n,
        Some("lt") => v < n,
        Some("gt") => v > n,
        Some("le") => v <= n,
        Some("ge") => v >= n,
        _ => false,
    }
}
// The high-resolution request is scoped to one recorder thread's lifetime.
// GX communication also waits internally. Always balance the WinMM request.
#[cfg(windows)]
#[link(name = "winmm")]
extern "system" {
    fn timeBeginPeriod(ms: u32) -> u32;
    fn timeEndPeriod(ms: u32) -> u32;
}
struct Resolution(bool);
impl Resolution {
    fn acquire() -> Self {
        #[cfg(windows)]
        {
            Self(unsafe { timeBeginPeriod(1) } == 0)
        }
        #[cfg(not(windows))]
        {
            Self(false)
        }
    }
}
impl Drop for Resolution {
    fn drop(&mut self) {
        #[cfg(windows)]
        if self.0 {
            unsafe {
                timeEndPeriod(1);
            }
        }
    }
}
// Align reads to a monotonic schedule. Missed slots never become synthetic samples.
fn next_slot(previous: Duration, now: Duration, step: Duration) -> (Duration, u64) {
    let next = previous + step;
    let skip = now
        .saturating_sub(next)
        .as_nanos()
        .div_ceil(step.as_nanos());
    (next + step.saturating_mul(skip as u32), skip as u64)
}
pub(crate) fn capture(b: &mut dyn Backend, a: &Value) -> Result<Value> {
    let mut list = capture_points(a, b.q_series())?;
    let mut probe = pulse::Probe::prepare(a, &mut list, b.q_series())?;
    let pid = b.pid();
    if a["pid"] != pid {
        return Err("录波目标虚拟 CPU 已改变".into());
    }
    let t = &a["trigger"];
    let key = t["device"].as_str().ok_or("触发点缺失")?;
    let stop = a["_stop"].as_str().map(std::path::Path::new);
    let pre = ms(a, "pre_samples", 25, 0, 512)? as usize;
    let post = ms(a, "post_samples", 25, 0, 512)? as usize;
    let period = ms(a, "sample_ms", 20, 5, 200)?;
    let timeout = ms(a, "timeout_ms", 60000, 100, 3600000)?;
    let mut frames = VecDeque::with_capacity(pre + post + 1);
    let resolution = Resolution::acquire();
    let step = Duration::from_millis(period);
    let mut due = Duration::ZERO;
    let mut skipped = 0u64;
    let mut max_read = 0f64;
    let mut total_read = 0f64;
    let mut wake_delay = 0f64;
    let setup = Instant::now();
    let mut initial = read(b, &list)?;
    if let Some(probe) = &probe {
        let first = probe.decode(&mut initial)?[0];
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            thread::sleep(Duration::from_millis(15));
            initial = read(b, &list)?;
            if probe.decode(&mut initial.clone())?[0] != first {
                break;
            }
            if Instant::now() >= deadline {
                return Err("仿真副本扫描计数未变化".into());
            }
        }
    }
    let mut baseline = Some(initial);
    let setup_ms = elapsed(setup);
    let mut trigger_reason = Value::Null;
    let start = Instant::now();
    let mut previous = None;
    let mut last = None;
    let mut trigger = None;
    let mut samples = 0u64;
    let mut worst = 0f64;
    let mut over = 0;
    let state = loop {
        if stop.is_some_and(|p| p.exists()) {
            break "cancelled";
        }
        if trigger.is_none() && start.elapsed() >= Duration::from_millis(timeout) {
            break "timeout";
        }
        let begin = Instant::now();
        wake_delay = wake_delay.max(start.elapsed().saturating_sub(due).as_secs_f64() * 1000.);
        let mut values = if let Some(first) = baseline.take() {
            first
        } else {
            read(b, &list)?
        };
        let read_ms = begin.elapsed().as_secs_f64() * 1000.;
        max_read = max_read.max(read_ms);
        total_read += read_ms;
        let at = elapsed(start);
        if let Some(prior) = last {
            let gap: f64 = at - prior;
            worst = worst.max(gap);
            if gap > period as f64 * 1.5 {
                over += 1
            }
        }
        last = Some(at);
        samples += 1;
        let now = values[key];
        let observed = triggered(t, previous, now);
        let (fire, counts) = if let Some(p) = &mut probe {
            let counters = p.decode(&mut values)?;
            p.record(counters, previous, now, at, t["op"].as_str().unwrap_or(""))?
        } else {
            (observed, Value::Null)
        };
        if trigger.is_none() && fire {
            trigger = Some(frames.len());
            trigger_reason = json!(if probe.is_none() {
                "sample"
            } else if observed {
                "scan_counter_and_sample"
            } else {
                "scan_counter_only"
            });
        }
        previous = Some(now);
        let mut frame = json!({"atMs":at,"values":values});
        if !counts.is_null() {
            frame["scanEdges"] = counts;
        }
        if samples == 1 {
            if let Some(path) = a["_ready"].as_str() {
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(path)
                    .map_err(|e| e.to_string())?;
            }
        }
        if !a["types"].is_null() {
            frame["types"] = a["types"].clone();
        }
        frames.push_back(frame);
        if let Some(i) = trigger {
            if frames.len() > i + post {
                break "triggered";
            }
        } else if frames.len() > pre {
            frames.pop_front();
        }
        let (next, missed) = next_slot(due, start.elapsed(), step);
        skipped += missed;
        due = next;
        if let Some(delay) = due.checked_sub(start.elapsed()) {
            thread::sleep(delay);
        }
    };
    let trigger_at = trigger
        .and_then(|i| frames.get(i))
        .map(|f| f["atMs"].clone());
    Ok(
        json!({"ok":true,"physicalPlc":false,"pid":pid,"source":if b.q_series(){"GX Simulator2 / QnXSimRun2"}else{"GX Simulator2"},"status":state,
        "trigger":t,"pulseCoverage":if probe.is_some(){"main_end_counts"}else{"sampled_levels_only"},"triggerEvidence":trigger_reason,"edgeCounts":probe.as_ref().map(|p|p.summary()),"triggerIndex":trigger,"triggerAtMs":trigger_at,"preSamples":trigger.unwrap_or(frames.len()),
        "postSamples":trigger.map(|i|frames.len()-1-i).unwrap_or(0),"windowComplete":trigger==Some(pre)&&state=="triggered",
        "samples":samples,"sampleIntervalMs":period,"maxSampleGapMs":(worst*100.).round()/100.,
        "timing":{"source":if b.q_series(){"GX monitor cache"}else{"direct"},"freshScanPerPollGuaranteed":false,"baselineSetupMs":setup_ms,"highResolutionRequested":resolution.0,"skippedSlots":skipped,"maxReadMs":(max_read*100.).round()/100.,"meanReadMs":(total_read*100./samples.saturating_sub(1).max(1) as f64).round()/100.,"maxStartDelayMs":(wake_delay*100.).round()/100.},"gapsAbove1_5Periods":over,"elapsedMs":elapsed(start),"changeOnly":false,"timelineTruncated":samples>frames.len() as u64,
        "timeline":frames,"programMatchVerified":false,"continuousCoverageVerified":false}),
    )
}
