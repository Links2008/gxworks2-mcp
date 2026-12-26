use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

static ADDRESS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"^(STN|STS|STC|SM|SD|SB|SW|DX|DY|ZR|TN|TS|TC|CN|CS|CC|[XYMLFVBDWZRSTC])([0-9A-F]+)(?:\.([0-9A-F]))?$"
).unwrap()
});

fn code(family: &str) -> u8 {
    match family {
        "SM" => 0x91,
        "X" => 0x9c,
        "Y" => 0x9d,
        "M" => 0x90,
        "L" => 0x92,
        "F" => 0x93,
        "V" => 0x94,
        "B" => 0xa0,
        "SB" => 0xa1,
        "DX" => 0xa2,
        "DY" => 0xa3,
        "S" => 0x98,
        "SD" => 0xa9,
        "D" => 0xa8,
        "W" => 0xb4,
        "SW" => 0xb5,
        "TN" => 0xc2,
        "CN" => 0xc5,
        "Z" => 0xcc,
        "R" => 0xaf,
        "ZR" => 0xb0,
        "TS" => 0xc1,
        "TC" => 0xc0,
        "CS" => 0xc4,
        "CC" => 0xc3,
        "STN" => 0xc8,
        "STS" => 0xc7,
        "STC" => 0xc6,
        _ => unreachable!("regex limits address families"),
    }
}

pub fn describe(args: &Value) -> Result<Value, String> {
    let fx = match args.get("cpu").map(|s| s.as_str().unwrap_or("")) {
        None => true,
        Some(cpu) if gx_author::native_fx_group(cpu).is_some() => true,
        Some("Q" | "Q03UDV" | "Q04UDV" | "Q06UDV" | "Q13UDV" | "Q26UDV" | "L" | "FX5U") => false,
        _ => return Err("unsupported CPU".into()),
    };
    describe_profile(args, fx)
}
pub(super) fn describe_profile(args: &Value, fx3u: bool) -> Result<Value, String> {
    let raw = args["device"].as_str().ok_or("device must be a string")?;
    let count = match args.get("count") {
        Some(v) => v.as_i64().ok_or("count must be an integer")?,
        None => 1,
    };
    if count <= 0 {
        return Err("count must be positive".into());
    }
    let clean = raw.trim().to_ascii_uppercase().replace(' ', "");
    let Some(m) = ADDRESS.captures(&clean) else {
        return Ok(
            json!({"error":format!("cannot parse device '{raw}'; expected a family name plus a device number, optionally with a bit index such as D100.3")}),
        );
    };
    let family = match &m[1] {
        "T" => "TN",
        "C" => "CN",
        other => other,
    };
    let hex = matches!(
        family,
        "X" | "Y" | "B" | "W" | "SB" | "SW" | "DX" | "DY" | "ZR"
    );
    let octal = fx3u && matches!(family, "X" | "Y");
    let base = if octal {
        8
    } else if hex {
        16
    } else {
        10
    };
    let Ok(index) = u64::from_str_radix(&m[2], base) else {
        return Ok(
            json!({"error":format!("device number '{}' in '{}' is not valid base-{base}",&m[2],raw)}),
        );
    };
    let bit = m
        .get(3)
        .map(|b| u8::from_str_radix(b.as_str(), 16).unwrap());
    let word = matches!(
        family,
        "D" | "W" | "SW" | "TN" | "STN" | "CN" | "Z" | "R" | "ZR" | "SD"
    );
    let render = |i: u64| {
        let mut out = if octal {
            format!("{family}{i:o}")
        } else if hex {
            format!("{family}{i:X}")
        } else {
            format!("{family}{i}")
        };
        if let Some(bit) = bit {
            out.push_str(&format!(".{bit:X}"));
        }
        out
    };
    let mut result = json!({"input":raw,"canonical":render(index),"family":family,"index":index,
        "index_base":base,"bit":bit,"kind":if word && bit.is_none() {"word"} else {"bit"},
        "mc_device_code":format!("0x{:02X}",code(family)),"word_only":word,
        "bit_only":!word,"read_only":family=="S","s_is_step_relay":family=="S"});
    if count > 1 {
        if count > 1_000_000 {
            return Ok(json!({"error":format!("range too large: {count} points")}));
        }
        let Some(end) = index.checked_add(count as u64 - 1) else {
            return Ok(json!({"error":"device index overflow"}));
        };
        result["range"] = json!(format!(
            "{}..{} ({count} points)",
            render(index),
            render(end)
        ));
        result["points"] = json!(
            (0..count.min(64) as u64)
                .map(|n| render(index + n))
                .collect::<Vec<_>>()
        );
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timer_alias_and_hex_range() {
        let stn = describe(&json!({"device":"STN4"})).unwrap();
        assert_eq!(stn["kind"], "word");
        assert_eq!(stn["mc_device_code"], "0xC8");
        assert_eq!(
            describe(&json!({"device":"T4"})).unwrap()["canonical"],
            "TN4"
        );
        assert_eq!(
            describe(&json!({"device":"Xf","count":2,"cpu":"Q"})).unwrap()["points"],
            json!(["XF", "X10"])
        );
    }
}

#[test]
fn default_fx_and_counter_contacts() {
    assert_eq!(
        describe(&json!({"device":"X07","count":2})).unwrap()["points"],
        json!(["X7", "X10"])
    );
    assert!(describe(&json!({"device":"X08"})).unwrap()["error"].is_string());
    for count in [-1, 0] {
        assert!(describe(&json!({"device":"M0","count":count})).is_err());
    }
    for dev in ["STS0", "STC0"] {
        assert_eq!(describe(&json!({"device":dev})).unwrap()["bit_only"], true);
    }
}
