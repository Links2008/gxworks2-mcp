//! Scan counters in a separately compiled simulator-only MAIN. Counter deltas
//! measure events between observations. No source timestamp or pulse width
//! can be reconstructed from a poll of the monitor.
use super::{Point, Values};
use crate::Result;
use serde_json::{json, Value};

pub(crate) struct Probe {
    config: Value,
    prior: Option<[u16; 3]>,
    totals: [u64; 2],
    unseen: [u64; 2],
    duplicate: u64,
    last_advance: f64,
    longest: f64,
    heartbeat_changes: u64,
}
impl Probe {
    pub(crate) fn prepare(a: &Value, list: &mut Vec<Point>, q: bool) -> Result<Option<Self>> {
        let Some(cfg) = a.get("_probe") else {
            return Ok(None);
        };
        let area = &cfg["area"];
        let sig = cfg["signature"]
            .as_object()
            .filter(|s| s.len() == 8)
            .ok_or("构建标记不完整")?;
        if area["device"] != a["trigger"]["device"] {
            return Err("边沿触发点不符".into());
        }
        for k in sig.keys().map(String::as_str).chain(
            ["heartbeat", "rising", "falling"]
                .iter()
                .map(|s| area[*s].as_str().unwrap_or("")),
        ) {
            let point = Point::new(k, Some("uint16"), q)?;
            if !k.starts_with('D')
                || point.key != k
                || list
                    .iter()
                    .any(|p| p.key == k || p.high.as_deref() == Some(k))
            {
                return Err(format!("运行标记与采样设备重叠或不规范 {k}"));
            }
            list.push(point);
        }
        Ok(Some(Self {
            config: cfg.clone(),
            prior: None,
            totals: [0; 2],
            unseen: [0; 2],
            duplicate: 0,
            last_advance: 0.,
            longest: 0.,
            heartbeat_changes: 0,
        }))
    }
    pub(crate) fn decode(&self, values: &mut Values) -> Result<[u16; 3]> {
        for (k, v) in self.config["signature"].as_object().ok_or("缺少标记")? {
            if !values.remove(k).is_some_and(|n| Some(n) == v.as_i64()) {
                return Err(format!("虚拟 CPU 运行标记与边沿计数副本不匹配 {k}"));
            }
        }
        let mut out = [0; 3];
        for (i, k) in ["heartbeat", "rising", "falling"].iter().enumerate() {
            let name = self.config["area"][*k].as_str().ok_or("未指定计数器")?;
            out[i] = values
                .remove(name)
                .and_then(|v| u16::try_from(v).ok())
                .ok_or("计数器读回无效")?;
        }
        Ok(out)
    }
    pub(crate) fn record(
        &mut self,
        c: [u16; 3],
        prior: Option<i64>,
        now: i64,
        at: f64,
        op: &str,
    ) -> Result<(bool, Value)> {
        let prev = self.prior.replace(c);
        let d = delta(prev.unwrap_or(c), c)?;
        let age = at - self.last_advance;
        if age > 2000. {
            return Err("仿真扫描计数超过两秒未确认，录波中止".into());
        }
        self.longest = self.longest.max(age);
        if d[0] > 0 {
            self.heartbeat_changes += 1;
            self.last_advance = at
        } else if prev.is_some() {
            self.duplicate += 1
        }
        let visible = [prior == Some(0) && now == 1, prior == Some(1) && now == 0];
        for i in 0..2 {
            self.totals[i] += d[i + 1] as u64;
            self.unseen[i] += d[i + 1].saturating_sub(visible[i] as u16) as u64;
        }
        let fire = match op {
            "rising" => d[1] > 0,
            "falling" => d[2] > 0,
            "change" => d[1] > 0 || d[2] > 0,
            _ => return Err("计数只支持位边沿".into()),
        };
        Ok((fire, json!({"scan":c[0],"rising":d[1],"falling":d[2]})))
    }
    pub(crate) fn summary(&self) -> Value {
        json!({"device":self.config["area"]["device"],"buildId":self.config["id"],"artifactSha256":self.config["artifactSha256"],
            "rising":self.totals[0],"falling":self.totals[1],"notVisibleAsSampleTransitions":{"rising":self.unseen[0],"falling":self.unseen[1]},
            "scanUpdates":self.heartbeat_changes,"sameScanPolls":self.duplicate,"maxScanObservationGapMs":(self.longest*100.).round()/100.,
            "scope":"MAIN end, from baseline through final poll, including discarded pre-trigger frames. 16-bit modulo counters. No sub-scan guarantee.",
            "exactEdgeTimeKnown":false,"pulseWidthKnown":false})
    }
}
fn delta(old: [u16; 3], new: [u16; 3]) -> Result<[u16; 3]> {
    let d = std::array::from_fn(|i| new[i].wrapping_sub(old[i]));
    if d[0] > 32767
        || u32::from(d[1]) + u32::from(d[2]) > u32::from(d[0]) + 1
        || d[1].abs_diff(d[2]) > 1
    {
        return Err("扫描或边沿计数不连续，无法排除复位或外部改写".into());
    }
    Ok(d)
}
#[test]
fn scan_wrap_and_discontinuity() {
    assert_eq!(delta([65534, 65535, 4], [1, 1, 5]).unwrap(), [3, 2, 1]);
    assert!(delta([31, 4, 4], [32, 0, 0]).is_err());
    assert!(delta([5, 0, 0], [15, 4, 1]).is_err());
    assert!(delta([13, 2, 2], [14, 6, 6]).is_err());
}

#[test]
fn two_edges_between_identical_samples() {
    let mut p = Probe {
        config: json!({}),
        prior: None,
        totals: [0; 2],
        unseen: [0; 2],
        duplicate: 0,
        last_advance: 0.,
        longest: 0.,
        heartbeat_changes: 0,
    };
    assert!(!p.record([4, 10, 10], None, 0, 0., "rising").unwrap().0);
    let (fire, result) = p.record([10, 13, 13], Some(0), 0, 200., "rising").unwrap();
    assert!(fire);
    assert_eq!(result["rising"], 3);
    assert_eq!(p.totals, [3, 3]);
    assert_eq!(p.unseen, [3, 3]);
    assert!(
        !p.record([10, 13, 13], Some(0), 0, 210., "rising")
            .unwrap()
            .0
    );
    assert!(
        !p.record([11, 14, 13], Some(0), 1, 220., "falling")
            .unwrap()
            .0
    );
    assert!(
        p.record([12, 14, 14], Some(1), 0, 230., "falling")
            .unwrap()
            .0
    );
    assert_eq!(p.unseen, [3, 3]);
    assert!(p.record([12, 14, 14], Some(0), 0, 2300., "change").is_err());
}
#[test]
fn probe_verifies_all_marker_words_and_refuses_overlap() {
    let mut a = json!({"trigger":{"device":"X1A"},"_probe":{"signature":{},"area":{"device":"X1A","heartbeat":"D108","rising":"D109","falling":"D110"}}});
    for i in 100..108 {
        a["_probe"]["signature"][format!("D{i}")] = json!(i);
    }
    let mut list = vec![Point::new("D99", Some("uint32"), true).unwrap()];
    assert!(Probe::prepare(&a, &mut list, true).is_err());
    let p = Probe::prepare(&a, &mut vec![], true).unwrap().unwrap();
    let values: Values = (100..111).map(|i| (format!("D{i}"), i)).collect();
    assert_eq!(p.decode(&mut values.clone()).unwrap(), [108, 109, 110]);
    let mut wrong = values;
    wrong.insert("D106".into(), 123);
    assert!(p.decode(&mut wrong).is_err());
}
#[test]
fn scheduling_skips_missed_deadlines_without_drift() {
    use std::time::Duration;
    let ms = Duration::from_millis;
    assert_eq!(super::next_slot(ms(0), ms(39), ms(40)), (ms(40), 0));
    assert_eq!(super::next_slot(ms(40), ms(80), ms(40)), (ms(80), 0));
    assert_eq!(super::next_slot(ms(40), ms(121), ms(40)), (ms(160), 2));
}
