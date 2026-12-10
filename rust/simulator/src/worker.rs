use serde_json::{json, Value};
use std::io::{Read, Write};
fn main() {
    let result = (|| {
        if std::env::args().nth(1).as_deref() == Some("--check-mx") {
            return gx_simulator::check_mx();
        }
        let mut bytes = Vec::new();
        std::io::stdin()
            .take(1048577)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() > 1048576 {
            return Err("request too large".into());
        }
        let request: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        gx_simulator::worker_run(
            request["tool"].as_str().ok_or("missing simulator tool")?,
            &request["args"],
        )
    })();
    let response =
        result.unwrap_or_else(|e: String| json!({"ok":false,"error":e,"physicalPlc":false}));
    let _ = std::io::stdout().write_all(&serde_json::to_vec(&response).unwrap());
}
