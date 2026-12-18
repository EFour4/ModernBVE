//! One bounded request per connection. Only the simulation thread touches the engine.
use super::*;
use std::{
    io::{BufReader, Read},
    net::{TcpListener, TcpStream},
    time::Instant,
};

pub struct Request {
    pub name: String,
    pub args: Value,
    deadline: Instant,
    reply: Option<mpsc::SyncSender<Value>>,
}
impl Request {
    pub fn command(text: String) -> Self {
        Self {
            name: "exec_command".into(),
            args: json!({"command":text}),
            deadline: Instant::now() + Duration::from_secs(60),
            reply: None,
        }
    }
    pub fn complete(self, result: Result<Value>) {
        let response = match result {
            Ok(value) => json!({"result":value}),
            Err(e) => json!({"error":format!("{e:#}")}),
        };
        if let Some(send) = self.reply {
            let _ = send.try_send(response);
        } else if let Some(e) = response["error"].as_str() {
            log(Level::Error, "sim", e);
        } else {
            terminal_reply(
                response["result"]
                    .as_str()
                    .map_or_else(|| response["result"].to_string(), str::to_owned),
            );
        }
    }
}
static QUEUE: OnceLock<Mutex<mpsc::Receiver<Request>>> = OnceLock::new();
pub fn receive(wait: bool) -> Option<Request> {
    let rx = QUEUE.get()?.lock().ok()?;
    let req = if wait {
        rx.recv_timeout(Duration::from_millis(100)).ok()?
    } else {
        rx.try_recv().ok()?
    };
    (req.deadline > Instant::now()).then_some(req)
}
pub struct Runtime(Option<(PathBuf, String)>);
impl Drop for Runtime {
    fn drop(&mut self) {
        if let Some((p, key)) = &self.0
            && fs::read_to_string(p).is_ok_and(|s| s.contains(key))
        {
            let _ = fs::remove_file(p);
        }
    }
}
fn serve(socket: &mut TcpStream, token: &str, tx: &mpsc::SyncSender<Request>) -> Result<Value> {
    let timeout = Some(Duration::from_secs(3));
    socket.set_read_timeout(timeout)?;
    socket.set_write_timeout(timeout)?;
    let mut line = String::new();
    BufReader::new(socket).take(16384).read_line(&mut line)?;
    ensure!(line.ends_with('\n'), "incomplete request");
    let msg: Value = serde_json::from_str(&line)?;
    ensure!(msg["token"].as_str() == Some(token), "access denied");
    let (reply, rx) = mpsc::sync_channel(1);
    let timeout = Duration::from_secs(60);
    let request = Request {
        name: msg["name"].as_str().context("tool name")?.to_owned(),
        args: msg["arguments"].clone(),
        deadline: Instant::now() + timeout,
        reply: Some(reply),
    };
    tx.try_send(request)
        .map_err(|_| anyhow::anyhow!("debug queue busy"))?;
    rx.recv_timeout(timeout)
        .context("no driving session response")
}
pub fn start(console: bool, enabled: bool, dir: PathBuf) -> Result<Runtime> {
    if !console && !enabled {
        return Ok(Runtime(None));
    }
    let (tx, rx) = mpsc::sync_channel(32);
    QUEUE
        .set(Mutex::new(rx))
        .map_err(|_| anyhow::anyhow!("duplicate command queue"))?;
    if console {
        let input = tx.clone();
        std::thread::Builder::new()
            .name("console".into())
            .spawn(move || {
                for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                    if input.send(Request::command(line)).is_err() {
                        break;
                    }
                }
            })?;
    }
    if !enabled {
        return Ok(Runtime(None));
    }
    crate::safety::check_capture(&dir.join("mcp-endpoint.json"), None, None)?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("endpoint entropy: {e}"))?;
    let token = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let path = dir.join("mcp-endpoint.json");
    let mut opts = File::options();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let temp = dir.join(format!("endpoint-{}.tmp", std::process::id()));
    let mut file = opts.write(true).create_new(true).open(&temp)?;
    writeln!(
        file,
        "{}",
        json!({"port":port,"token":token,"pid":std::process::id()})
    )?;
    drop(file);
    fs::rename(temp, &path)?;
    let runtime = Runtime(Some((path, token.clone())));
    std::thread::Builder::new()
        .name("debug-loopback".into())
        .spawn(move || {
            for mut socket in listener.incoming().flatten() {
                let response = serve(&mut socket, &token, &tx)
                    .unwrap_or_else(|e| json!({"error":e.to_string()}));
                let _ = writeln!(socket, "{response}");
            }
        })?;
    info("sim", format!("MCP loopback ready on port {port}"));
    Ok(runtime)
}

#[test]
fn rejected_request_never_reaches_engine() -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let mut client = TcpStream::connect(listener.local_addr()?)?;
    let (mut socket, _) = listener.accept()?;
    let (tx, rx) = mpsc::sync_channel(1);
    writeln!(
        client,
        "{}",
        json!({"token":"wrong","name":"exec_command","arguments":{"command":"step 1"}})
    )?;
    assert!(serve(&mut socket, "correct", &tx).is_err());
    assert!(rx.try_recv().is_err());
    Ok(())
}
