//! Plan one TOML edit for install.ps1. Do not emit the input, old command,
//! parser diagnostics (which can contain secrets), or any other settings.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, io::ErrorKind, ops::Range};
use toml_edit::{Document, Item};

fn server(root: &Item) -> Result<Option<&Item>, &'static str> {
    let Some(servers) = root.get("mcp_servers") else {
        return Ok(None);
    };
    Ok(servers.as_table_like().ok_or("config")?.get("gxworks2"))
}

fn insert(raw: &str, root: &Item, path: &str) -> Result<(Range<usize>, String), &'static str> {
    if let Some(servers) = root.get("mcp_servers").and_then(Item::as_inline_table) {
        let end = servers.span().ok_or("config")?.end - 1;
        let sep = if servers.is_empty() || raw[..end].trim_end().ends_with(',') {
            ""
        } else {
            ", "
        };
        return Ok((
            end..end,
            format!(
                "{sep}gxworks2 = {{ command = {path}, args = [], env = {{ GXWORKS2_MCP_TRANSPORT = \"stdio\" }} }}"
            ),
        ));
    }
    let nl = if raw.contains("\r\n") { "\r\n" } else { "\n" };
    let mut text = if raw.is_empty() || raw.ends_with('\n') {
        String::new()
    } else {
        nl.to_string()
    };
    text.push_str(&format!(
        "[mcp_servers.gxworks2]{nl}command = {path}{nl}args = []{nl}{nl}[mcp_servers.gxworks2.env]{nl}GXWORKS2_MCP_TRANSPORT = \"stdio\"{nl}"
    ));
    Ok((raw.len()..raw.len(), text))
}

fn plan(raw: &str, exe: &str) -> Result<Value, &'static str> {
    let doc = Document::parse(raw).map_err(|_| "config")?;
    let path = serde_json::to_string(exe).map_err(|_| "command")?;
    let (span, replacement) = if let Some(existing) = server(doc.as_item())? {
        let cmd = existing.get("command").ok_or("command")?;
        let name = cmd
            .as_str()
            .ok_or("command")?
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("");
        if !name.eq_ignore_ascii_case("gxworks2-mcp")
            && !name.eq_ignore_ascii_case("gxworks2-mcp.exe")
        {
            return Err("launcher");
        }
        (cmd.span().ok_or("command")?, path)
    } else {
        insert(raw, doc.as_item(), &path)?
    };
    let mut updated = raw.to_owned();
    updated.replace_range(span.clone(), &replacement);
    let verified = Document::parse(&updated).map_err(|_| "config")?;
    if server(verified.as_item())?
        .and_then(|s| s.get("command"))
        .and_then(Item::as_str)
        != Some(exe)
    {
        return Err("readback");
    }
    // .NET string positions are UTF-16 code units, not UTF-8 bytes.
    Ok(
        json!({"ok":true, "start":raw[..span.start].encode_utf16().count(),
        "length":raw[span].encode_utf16().count(),"replacement":replacement,
        "sha256":format!("{:x}",Sha256::digest(updated.as_bytes()))}),
    )
}

pub fn run(args: &[String]) -> Value {
    let [file, exe] = args else {
        return json!({"ok":false,"code":"command"});
    };
    let raw = match fs::read_to_string(file) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
        Err(_) => return json!({"ok":false,"code":"config"}),
    };
    plan(raw.trim_start_matches('\u{feff}'), exe)
        .unwrap_or_else(|code| json!({"ok":false,"code":code}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edited(raw: &str) -> String {
        let p = plan(raw, "D:/新 目录/gxworks2-mcp.exe").unwrap();
        let mut units: Vec<u16> = raw.encode_utf16().collect();
        let start = p["start"].as_u64().unwrap() as usize;
        let size = p["length"].as_u64().unwrap() as usize;
        units.splice(
            start..start + size,
            p["replacement"].as_str().unwrap().encode_utf16(),
        );
        let result = String::from_utf16(&units).unwrap();
        assert_eq!(
            p["sha256"],
            format!("{:x}", Sha256::digest(result.as_bytes()))
        );
        result
    }

    #[test]
    fn edits_only_the_command_token_even_for_inline_and_dotted_tables() {
        for doc in [
            "# 测试 ⭐ 🚀\r\n[mcp_servers.gxworks2]\r\ncommand = \"OLD\" # retain\r\nargs = []",
            "[mcp_servers]\ngxworks2 = {command=\"OLD\", args=[\"a\"], env={KEEP='yes'}}",
            "mcp_servers.gxworks2.command = \"OLD\"\n",
            "mcp_servers = { 'gxworks2' = { 'command' = \"OLD\" } }",
            "[ 'mcp_servers' . 'gxworks2' ]\ncommand = \"OLD\"",
            "banner = '''\n[mcp_servers.gxworks2]\ncommand = 'leave'\n'''\n[mcp_servers.gxworks2]\ncommand = \"OLD\"",
        ] {
            let input = doc.replace("OLD", "C:/OLD/GXWORKS2-MCP.EXE");
            assert_eq!(
                edited(&input),
                doc.replace("OLD", "D:/新 目录/gxworks2-mcp.exe")
            );
        }
    }

    #[test]
    fn creates_new_entries_and_refuses_ambiguous_or_custom_commands() {
        for raw in [
            "",
            "foo = 1",
            "[mcp_servers.x]\ncommand='abc'\n",
            "mcp_servers = { x={command='abc'} }",
        ] {
            assert!(edited(raw).contains("GXWORKS2_MCP_TRANSPORT"));
        }
        for raw in [
            "[mcp_servers.gxworks2]\ncommand='team-gxworks2-mcp.exe'",
            "[mcp_servers.gxworks2]\ncommand='C:/tool/not-gxworks2-mcp.exe'",
            "[mcp_servers.gxworks2]\ncommand='C:/tool/gxworks2-mcp.exe --custom'",
            "[mcp_servers.gxworks2]\nurl='http://localhost'",
            "mcp_servers = 'custom'",
            "[mcp_servers.gxworks2]\n[mcp_servers.gxworks2]",
        ] {
            assert!(plan(raw, "new").is_err(), "{raw}");
        }
    }
}
