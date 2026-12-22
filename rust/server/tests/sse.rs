use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    process::{Child, Stdio},
    time::{Duration, Instant},
};
mod support;

struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn connect(port: u16) -> TcpStream {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(s) = TcpStream::connect(("127.0.0.1", port)) {
            s.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
            return s;
        }
        assert!(Instant::now() < deadline, "SSE server did not start");
        std::thread::sleep(Duration::from_millis(20));
    }
}
fn event(reader: &mut BufReader<TcpStream>) -> String {
    loop {
        let mut line = String::new();
        assert!(reader.read_line(&mut line).unwrap() > 0);
        if let Some(text) = line.trim_end().strip_prefix("data:") {
            return text.trim_start().to_string();
        }
    }
}

#[test]
fn legacy_sse_negotiates_on_loopback_and_checks_origin() {
    let reserve = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = reserve.local_addr().unwrap().port();
    drop(reserve);
    let _server = Running(
        support::mcp_command()
            .env("GXWORKS2_MCP_TRANSPORT", "sse")
            .env("GXWORKS2_MCP_PORT", port.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let mut bad = connect(port);
    write!(
        bad,
        "GET /sse HTTP/1.0\r\nHost: localhost:{port}\r\nOrigin: https://untrusted.invalid\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    bad.read_to_string(&mut response).unwrap();
    assert!(response.lines().next().unwrap().contains("403"));
    let mut receiver = connect(port);
    write!(
        receiver,
        "GET /sse HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\n\r\n"
    )
    .unwrap();
    let mut events = BufReader::new(receiver);
    let path = event(&mut events);
    assert!(path.starts_with("/messages/?session_id="));
    let body=json!({"jsonrpc":"2.0","id":7,"method":"initialize","params":{
        "protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"sse-test","version":"1"}}}).to_string();
    let mut sender = connect(port);
    write!(sender,"POST {path} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
    let mut response = String::new();
    sender.read_to_string(&mut response).unwrap();
    assert!(
        response.lines().next().unwrap().contains("202"),
        "{response}"
    );
    let message: Value = serde_json::from_str(&event(&mut events)).unwrap();
    assert_eq!(message["id"], 7);
    assert_eq!(
        message["result"]["serverInfo"]["name"], "gxworks2",
        "{message}"
    );
    for request in [
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","method":"tools/list","id":8,"params":{}}),
    ] {
        let body = request.to_string();
        let mut sender = connect(port);
        write!(sender, "POST {path} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        let mut response = String::new();
        sender.read_to_string(&mut response).unwrap();
        assert!(
            response.lines().next().unwrap().contains("202"),
            "{response}"
        );
    }
    let listed: Value = serde_json::from_str(&event(&mut events)).unwrap();
    assert_eq!(listed["id"], 8);
    assert_eq!(listed["result"]["tools"].as_array().unwrap().len(), 21);
}

#[test]
fn streamable_http_initializes_and_lists_the_tools() {
    let reserve = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = reserve.local_addr().unwrap().port();
    drop(reserve);
    let _server = Running(
        support::mcp_command()
            .env("GXWORKS2_MCP_TRANSPORT", "streamable-http")
            .env("GXWORKS2_MCP_PORT", port.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );

    let mut refused = connect(port);
    write!(refused,"POST /mcp HTTP/1.0\r\nHost: localhost:{port}\r\nOrigin: https://untrusted.invalid\r\nContent-Length: 16777217\r\n\r\n").unwrap();
    let mut status = String::new();
    BufReader::new(refused).read_line(&mut status).unwrap();
    assert!(status.contains("403"), "{status}");
    let mut oversized = connect(port);
    write!(
        oversized,
        "POST /mcp HTTP/1.0\r\nHost: localhost:{port}\r\nContent-Length: 16777217\r\n\r\n"
    )
    .unwrap();
    let mut status = String::new();
    BufReader::new(oversized).read_line(&mut status).unwrap();
    assert!(status.contains("413"), "{status}");
    let post = |header: &str, body: Value| {
        let body = body.to_string();
        let mut socket = connect(port);
        write!(
            socket,
            "POST /mcp HTTP/1.0\r\nHost: localhost:{port}\r\nAccept: application/json, text/event-stream\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{header}\r\n{body}",
            body.len()
        ).unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).unwrap();
        response
    };
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"http-test","version":"1"}
    }});
    let blocked = post("Origin: https://untrusted.invalid\r\n", init.clone());
    assert!(blocked.starts_with("HTTP/1.0 403"), "{blocked}");
    let response = post("", init);
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    assert!(head.starts_with("HTTP/1.0 200"), "{response}");
    let session = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("mcp-session-id")
                .then_some(value.trim())
        })
        .expect("initialize returns an MCP session");
    assert!(body.contains("gxworks2"), "{body}");
    let header = format!("Mcp-Session-Id: {session}\r\nMCP-Protocol-Version: 2025-11-25\r\n");
    let ready = post(
        &header,
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    );
    assert!(ready.starts_with("HTTP/1.0 202"), "{ready}");
    let listed = post(
        &header,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
    );
    let (_, body) = listed.split_once("\r\n\r\n").unwrap();
    let listing: Value = serde_json::from_str(body)
        .or_else(|_| {
            let response = body
                .lines()
                .filter_map(|line| line.strip_prefix("data:"))
                .find(|line| line.contains("tools"))
                .expect("tool list in SSE response");
            serde_json::from_str(response)
        })
        .unwrap();
    let tools = listing["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 21);
    assert!(tools.iter().any(|tool| tool["name"] == "gx_project_read"));
    assert!(tools.iter().all(|tool| tool["name"] != "gx_import_csv"));
}
