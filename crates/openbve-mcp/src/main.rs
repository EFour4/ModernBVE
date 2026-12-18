//! Stdio MCP adapter. Never relay endpoint credentials to the model or stdout.
#![forbid(unsafe_code)]
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    time::Duration,
};

fn tools() -> Value {
    let number = json!({"type":"number"});
    let index = json!({"type":"integer","minimum":0});
    let text = json!({"type":"string"});
    let tool = |name: &str, description: &str, properties: Value, required: &[&str]| {
        json!({
            "name":name,"description":description,
            "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}
        })
    };
    json!([
        tool(
            "get_engine_state",
            "Read camera, train, GPU, timings and live CVars.",
            json!({}),
            &[]
        ),
        tool(
            "tail_logs",
            "Latest structured log records plus F9 diagnostics.",
            json!({"filter":{"enum":["all","render","rhi","texture","light","sim","ats","audio"],"type":"string"},"count":{"type":"integer","minimum":1,"maximum":2048}}),
            &[]
        ),
        tool(
            "capture_aov",
            "Save a diagnostic PNG. Omit path for a unique name under logs.",
            json!({"aov":{"type":"string","enum":["final","albedo","normal","roughness","mip","clusters","gi"]},"path":text}),
            &[]
        ),
        tool(
            "inspect_pixel",
            "Inspect a render pixel at top-left physical screen coordinates, before HUD.",
            json!({"x":index,"y":index}),
            &["x", "y"]
        ),
        tool(
            "inspect_lights_near",
            "Inspect active fixtures in a sphere around track position m. Default radius 30 m.",
            json!({"m":number,"radius":{"type":"number","minimum":0,"maximum":10000}}),
            &["m"]
        ),
        tool(
            "exec_command",
            "Execute one ModernBVE console command. Use help to list commands.",
            json!({"command":text}),
            &["command"]
        )
    ])
}
fn call(path: &Path, params: &Value) -> Result<Value> {
    let name = params["name"].as_str().context("missing tool name")?;
    ensure!(
        tools()
            .as_array()
            .is_some_and(|ts| ts.iter().any(|t| t["name"] == name)),
        "unknown tool"
    );
    let endpoint: Value = serde_json::from_slice(&std::fs::read(path).with_context(|| {
        format!(
            "No endpoint at {}. Launch ModernBVE with --mcp-bridge.",
            path.display()
        )
    })?)?;
    let port = u16::try_from(endpoint["port"].as_u64().context("invalid port")?)?;
    let token = endpoint["token"]
        .as_str()
        .context("missing endpoint token")?;
    let mut socket =
        TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(3))?;
    socket.set_read_timeout(Some(Duration::from_secs(65)))?;
    socket.set_write_timeout(Some(Duration::from_secs(3)))?;
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    ensure!(args.is_object(), "expected tool arguments");
    writeln!(
        socket,
        "{}",
        json!({"token":token,"name":name,"arguments":args})
    )?;
    let mut line = String::new();
    BufReader::new(socket).take(16 << 20).read_line(&mut line)?;
    let result: Value = serde_json::from_str(&line)?;
    if let Some(e) = result["error"].as_str() {
        anyhow::bail!("{e}");
    }
    Ok(result["result"].clone())
}
fn dispatch(line: &str, path: &Path, initialized: &mut bool) -> Option<Value> {
    let error = |id: &Value, code: i32, message: &str| {
        Some(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}))
    };
    let Ok(msg) = serde_json::from_str::<Value>(line) else {
        return error(&Value::Null, -32700, "Parse error");
    };
    if msg["jsonrpc"] != "2.0" || !msg["method"].is_string() {
        return error(&Value::Null, -32600, "Invalid Request");
    }
    let id = msg.get("id")?;
    let params = &msg["params"];
    let result = match msg["method"].as_str()? {
        "initialize" => {
            *initialized = true;
            let version = params["protocolVersion"]
                .as_str()
                .filter(|v| matches!(*v, "2024-11-05" | "2025-03-26" | "2025-06-18"))
                .unwrap_or("2025-11-25");
            json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"modernbve-mcp","version":env!("CARGO_PKG_VERSION")}})
        }
        "ping" => json!({}),
        _ if !*initialized => return error(id, -32002, "Initialize first"),
        "tools/list" => json!({"tools":tools()}),
        "tools/call" => {
            if !params["name"].is_string() {
                return error(id, -32602, "Missing tool name");
            }
            let (text, failed) = match call(path, params) {
                Ok(v) => (
                    v.as_str().map_or_else(|| v.to_string(), str::to_string),
                    false,
                ),
                Err(e) => (format!("{e:#}"), true),
            };
            json!({"content":[{"type":"text","text":text}],"isError":failed})
        }
        _ => return error(id, -32601, "Method not found"),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}
fn main() -> Result<()> {
    let path = std::env::args_os().nth(1).map(PathBuf::from).unwrap_or(
        std::env::current_exe()?
            .with_file_name("logs")
            .join("mcp-endpoint.json"),
    );
    let mut initialized = false;
    let mut output = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        if let Some(response) = dispatch(&line?, &path, &mut initialized) {
            writeln!(output, "{response}")?;
            output.flush()?;
        }
    }
    Ok(())
}
#[test]
fn handshake_and_errors_do_not_need_a_simulator() -> Result<()> {
    let mut ready = false;
    let mut request = |s: &str| dispatch(s, Path::new("missing"), &mut ready);
    let list = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;
    assert_eq!(request(list).context("error")?["error"]["code"], -32002);
    assert!(request(r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#).is_some());
    assert!(request(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
    assert_eq!(
        request(list).context("list")?["result"]["tools"]
            .as_array()
            .context("tools")?
            .len(),
        6
    );
    assert_eq!(request("{").context("error")?["error"]["code"], -32700);
    Ok(())
}
