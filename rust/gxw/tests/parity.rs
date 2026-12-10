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
