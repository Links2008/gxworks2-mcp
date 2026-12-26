use gxw_reader::call;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{env, path::PathBuf};

#[test]
#[ignore = "requires the same Q03UDV, Q06UDV and FX3U SFC samples as the recorded legacy receipts"]
fn offline_read_receipts_match_original_tools() {
    // Golden SHA256 of sorted UTF-8 JSON, excluding the path and elapsed time.
    let hashes: Value = serde_json::from_str(include_str!("golden_read_sha256.json")).unwrap();
    let q = PathBuf::from(env::var_os("GXW_REAL_Q_DIR").unwrap());
    for (sample, table) in hashes.as_object().unwrap() {
        let path = match sample.as_str() {
            "fx" => PathBuf::from(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../src/gxworks2_mcp/data/fx3u-ladder.gxw"
            )),
            "sfc" => PathBuf::from(env::var_os("GXW_SFC_SAMPLE").unwrap()),
            n => q.join(format!("{n}.gxw")),
        };
        for (name, expected) in table.as_object().unwrap() {
            let args = if name == "gx_gxw_st_compare" {
                json!({"before_path":path,"after_path":path})
            } else {
                json!({"path":path})
            };
            let mut result = call(name, &args).unwrap().unwrap();
            result.as_object_mut().unwrap().remove("path");
            result.as_object_mut().unwrap().remove("readMs");
            // The legacy reader stopped inside LD SM402. Check the exact gain,
            // then compare every other field against the original receipts.
            if matches!(
                sample.as_str(),
                "ChangeMapping_Q_a" | "MotionControl_JEC_FBs_Q_a"
            ) && matches!(name.as_str(), "gx_gxw_inventory" | "gx_gxw_open")
            {
                let inventory = name == "gx_gxw_inventory";
                let row = result[if inventory {
                    "programStructure"
                } else {
                    "decodedPrograms"
                }]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|r| r["name"] == "Sample.res")
                .unwrap();
                let body = if inventory { &mut row["decode"] } else { row };
                assert_eq!(body["decoded"], false);
                let (coverage, last) = if sample == "ChangeMapping_Q_a" {
                    (0.001, "05")
                } else {
                    (0.0, "04")
                };
                assert_eq!(body["coverage"], coverage);
                assert_eq!(
                    body["stopReason"],
                    format!("unknown record at 0x8 (bytes 05 4c 02 00 05 {last})")
                );
                if !inventory {
                    assert_eq!(body["partialIl"], "LD SM402");
                    assert_eq!(body["consumedBytes"], 8);
                    body["partialIl"] = json!("");
                    body["consumedBytes"] = json!(3);
                }
                body["coverage"] = json!(0.0);
                body["stopReason"] = json!("LD operand unreadable at 0x3");
            }
            // The Python reader treated the year/month of the sample (2017-02)
            // as part of the ST magic. The Rust reader accepts other dates and
            // correctly rejects the 2016-12 axis POUs at their non-ST (D0) tag.
            // Assert the exact difference before checking the legacy receipt.
            if sample == "MotionControl_JEC_FBs_Q_a" && name == "gx_gxw_st_read" {
                let rows = result["programs"].as_array_mut().unwrap();
                assert_eq!(rows.len(), 3);
                for (row, axis) in rows[1..].iter_mut().zip(["PrgAxis1", "PrgAxis2"]) {
                    assert_eq!(row["name"], format!("{axis}.Program.pou"));
                    assert_eq!(row["status"], "unsupported");
                    assert_eq!(row["reason"], "未识别为已验证的 Q 系列 ST 正文记录");
                    row["reason"] = json!("未识别为已验证的 Q 系列 ST 源码头");
                }
            }
            result.sort_all_objects();
            let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&result).unwrap()));
            assert_eq!(
                digest,
                expected.as_str().unwrap(),
                "sample {sample}, tool {name}"
            );
        }
    }
}
