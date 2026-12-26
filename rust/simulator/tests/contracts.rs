use gx_simulator::{execute_with, Backend, Request, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Default)]
struct TestCpu {
    x: BTreeMap<String, i32>,
    calls: usize,
}
impl Backend for TestCpu {
    fn pid(&self) -> u32 {
        123
    }
    fn ensure_instance(&self) -> Result<()> {
        Ok(())
    }
    fn read(&mut self, d: &str) -> Result<i32> {
        self.calls += 1;
        Ok(*self.x.get(d).unwrap_or(&0))
    }
    fn input(&mut self, d: &str, value: i32) -> Result<()> {
        self.calls += 1;
        assert!(d.starts_with("X"));
        self.x.insert(d.into(), value);
        Ok(())
    }
}

#[test]
fn verification_reports_forbidden_timing_and_terminates_before_next_write() {
    let mut cpu = TestCpu::default();
    let forbidden = run(
        &mut cpu,
        "gx_simulator_verify",
        json!({
        "confirm":true,"forbid":[{"X1":1}],"steps":[
            {"inputs":{"X1":1},"expect":{"X1":1}},{"inputs":{"X2":1},"expect":{"X2":1}}]}),
    );
    assert_eq!(forbidden["trace"][0]["reason"], "forbidden_combination");
    assert!(!cpu.x.contains_key("X2"));
    let early = run(
        &mut cpu,
        "gx_simulator_verify",
        json!({
        "confirm":true,"steps":[{"min_delay_ms":50,"expect":{"X1":1}}]}),
    );
    assert_eq!(early["trace"][0]["reason"], "too_early");
    let passed = run(
        &mut cpu,
        "gx_simulator_verify",
        json!({
        "confirm":true,"sample_ms":5,"steps":[{"inputs":{"X1":0},"hold_ms":10,"expect":{"X1":0}}]}),
    );
    assert_eq!(passed["ok"], true);
    assert!(passed["samples"].as_u64().unwrap() >= 2);
}

#[test]
fn unsupported_devices_or_duplicate_virtual_inputs_never_open_provider() {
    let mut cpu = TestCpu::default();
    for args in [
        json!({"values":{"X0":1}}),
        json!({"confirm":true,"values":{"M0":1}}),
        json!({"confirm":true,"values":{"X01":1,"X1":0}}),
        json!({"confirm":true,"values":{"X18":1}}),
        json!({"confirm":true,"values":{"X0":true}}),
    ] {
        assert_eq!(run(&mut cpu, "gx_simulator_inputs", args)["ok"], false);
    }
    for args in [
        json!({"devices":["D7999"],"types":{"D7999":"int32"}}),
        json!({"devices":["D8511"],"types":{"D8511":"int32"}}),
        json!({"devices":["D8512"]}),
        json!({"devices":["CN200"],"types":{"CN200":"int16"}}),
        json!({"devices":["D1"],"types":{"D0":"uint16"}}),
        json!({"devices":["X0"],"types":{"X0":"int16"}}),
    ] {
        assert_eq!(run(&mut cpu, "gx_simulator_read", args)["ok"], false);
    }
    assert_eq!(cpu.calls, 0);
}
fn run(cpu: &mut TestCpu, tool: &str, args: Value) -> Value {
    match Request::parse(tool, &args).and_then(|r| execute_with(cpu, r)) {
        Ok(v) => v,
        Err(e) => json!({"ok":false,"error":e}),
    }
}
#[test]
fn validates_all_steps_before_mutation() {
    let mut cpu = TestCpu::default();
    let r = run(
        &mut cpu,
        "gx_simulator_verify",
        json!({"confirm":true,"steps":[{"inputs":{"X0":1},"expect":{"X0":1}},{"inputs":{"Y0":1},"expect":{"M0":1}}]}),
    );
    assert_eq!(r["ok"], false);
    assert_eq!(cpu.calls, 0);
}

#[test]
fn forbidden_words_use_the_step_type_even_when_also_expected() {
    let mut cpu = TestCpu::default();
    cpu.x.insert("D9".into(), 65535);
    let result = run(
        &mut cpu,
        "gx_simulator_verify",
        json!({"confirm":true,
        "steps":[{"expect":{"D9":-1},"types":{"D9":"int16"}}],"forbid":[{"D9":-1}]}),
    );
    assert_eq!(
        result["trace"][0]["reason"], "forbidden_combination",
        "{result}"
    );
}
#[test]
fn read_input_and_pulse_use_virtual_device_names() {
    let mut cpu = TestCpu::default();
    assert_eq!(
        run(
            &mut cpu,
            "gx_simulator_inputs",
            json!({"confirm":true,"values":{"X010":1}})
        )["values"]["X010"],
        1
    );
    assert_eq!(cpu.x["X10"], 1);
    assert_eq!(
        run(
            &mut cpu,
            "gx_simulator_press",
            json!({"confirm":true,"device":"X2","duration_ms":20})
        )["released"],
        true
    );
    assert_eq!(cpu.x["X2"], 0);
    cpu.x.insert("D9".into(), 0xffff);
    cpu.x.insert("D10".into(), 0xfffe);
    cpu.x.insert("TS0".into(), 1);
    let result = run(
        &mut cpu,
        "gx_simulator_read",
        json!({"devices":["D9","T0"],"types":{"D9":"int32"}}),
    );
    assert_eq!(result["values"]["D9"], -65537);
    assert_eq!(result["values"]["T0"], 1);
    cpu.x.insert("D8340".into(), 0x2345);
    cpu.x.insert("D8341".into(), 1);
    cpu.x.insert("CN200".into(), 0x12345);
    let data = run(
        &mut cpu,
        "gx_simulator_read",
        json!({"devices":["D8340","D8511","CN200"],"types":{"D8340":"int32"}}),
    );
    assert_eq!(data["values"]["D8340"], 0x12345);
    assert_eq!(data["values"]["CN200"], 0x12345);
    assert_eq!(data["values"]["D8511"], 0);
}

#[test]
fn q_devices_are_hex_and_fx_addresses_remain_octal() {
    let read = "gx_simulator_read";
    let devs = json!({"devices":["X1A","YFF","B1B","M8000","SM400","SD0","W1F","D12286"],"types":{"D12286":"int32","W1F":"uint32"}});
    assert!(Request::parse_for(read, &devs, true).is_ok());
    assert!(Request::parse(read, &devs).is_err());
    for bad in [
        "Y1000", "M8192", "SM2048", "D12288", "W2000", "X-1", "X+1", "X", "X1G", "D1A", "X1.1",
    ] {
        assert!(
            Request::parse_for(read, &json!({"devices":[bad]}), true).is_err(),
            "{bad}"
        );
    }
    let capture = json!({"devices":["X1A","W1F","W20"],"types":{"W1F":"uint32"},"trigger":{"device":"X1A","op":"rising"}});
    assert!(gx_simulator::check_capture_for(&capture, true).is_err());
    let mut capture = capture;
    capture["devices"] = json!(["X1A", "W1F", "W21"]);
    assert!(gx_simulator::check_capture_for(&capture, true).is_ok());
    assert!(gx_simulator::check_capture(&capture).is_err());
    let mut cpu = TestCpu::default();
    cpu.x.extend([
        ("X1A".into(), 1),
        ("D120".into(), 0xffff),
        ("D121".into(), 0x8000),
    ]);
    let r = execute_with(
        &mut cpu,
        Request::parse_for(
            read,
            &json!({"devices":["X01A","D120"],"types":{"D120":"int32"}}),
            true,
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(r["values"], json!({"X01A":1,"D120":-2147418113}));
}

#[test]
fn q_retest_rejects_non_x_writes_and_overlaps_before_execution() {
    let parse = |inputs: Value| {
        Request::parse_for(
            "gx_simulator_verify",
            &json!({"confirm":true,"steps":[{"inputs":inputs,"expect":{"SM400":1,"Y1B":1}}]}),
            true,
        )
    };
    assert!(parse(json!({"X1A":1})).is_ok());
    for bad in [
        json!({"X01A":1,"X1A":0}),
        json!({"Y0":1}),
        json!({"M2":1}),
        json!({"D0":1}),
        json!({"X1A":2}),
    ] {
        assert!(parse(bad).is_err());
    }
}
