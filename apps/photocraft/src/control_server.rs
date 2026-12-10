//! The `--control` server: the loopback JSON-lines transport of `craft::automation::server`, with
//! a reply deadline per method. Loading or saving a plate takes minutes, and a "timeout" for it
//! would tell the caller it failed while it still completes.

use std::io::{BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use craft::automation::control::ControlRequest;
use craft::automation::protocol::{MAX_RESPONSE_BYTES, write_reply};
use craft::automation::security::{
    AUTH_DEADLINE, AuthDeadlineStream, AuthStep, ConnectionLimiter, LineRead, MAX_CONNECTIONS, MAX_REQUEST_BYTES, ServerHandshake, configure_stream,
    read_bounded_line, real_clock, repeat_auth_reply,
};
use craft::ui::runtime::windows::WindowHost;
use photocraft_ui_egui::control::reply_deadline;
use serde_json::{Value, json};

/// Serves `listener` for the rest of the run: authenticates each connection with `token`, forwards
/// its requests to the receiver and wakes the window through `host`.
pub(crate) fn serve(listener: TcpListener, token: String, host: WindowHost) -> std::io::Result<(Receiver<ControlRequest>, SocketAddr)> {
    let (tx, rx) = channel::<ControlRequest>();
    let address = listener.local_addr()?;
    // `ui.inspect`, `ui.click {label}` and `ui.focus` read the kept tree of the last presented frame.
    host.keep_access_tree();
    std::thread::Builder::new().name("control server".into()).spawn(move || {
        let limiter = ConnectionLimiter::new(MAX_CONNECTIONS);
        let token = Arc::new(token);
        for mut stream in listener.incoming().flatten() {
            let Some(permit) = limiter.try_acquire() else {
                let _ = configure_stream(&stream);
                let _ = writeln!(stream, "{}", json!({"id": null, "ok": false, "error": "connection limit reached"}));
                close_after_reply(&stream);
                continue;
            };
            let (tx, host, token) = (tx.clone(), host.clone(), Arc::clone(&token));
            let served = std::thread::Builder::new().name("control connection".into()).spawn(move || {
                serve_connection(stream, &token, &tx, &host);
                drop(tx);
                // What the last client held down would otherwise stay held with no one left to
                // release it; while another connection is live, its input is left alone.
                if permit.release() {
                    host.end_injection();
                }
            });
            if let Err(e) = served {
                log::warn!("control connection refused: {e}");
            }
        }
    })?;
    Ok((rx, address))
}

/// Serve one connection: it must authenticate within [`AUTH_DEADLINE`] of connecting, however much
/// it sends meanwhile; after that only the idle timeout applies.
fn serve_connection(stream: TcpStream, token: &str, tx: &Sender<ControlRequest>, host: &WindowHost) {
    if configure_stream(&stream).is_err() {
        return;
    }
    let Ok(read) = stream.try_clone() else { return };
    let mut reader = BufReader::new(AuthDeadlineStream::with_clock(read, AUTH_DEADLINE, real_clock()));
    let mut out = stream;
    let mut line = String::new();
    let mut handshake = ServerHandshake::new();
    let mut authenticated = false;
    loop {
        match read_bounded_line(&mut reader, &mut line, MAX_REQUEST_BYTES) {
            Ok(LineRead::Eof) | Err(_) => break,
            Ok(LineRead::TooLong) => {
                let reply = json!({"id": null, "ok": false, "error": format!("request exceeds {MAX_REQUEST_BYTES} bytes")});
                let _ = write_reply(&mut out, &reply, MAX_RESPONSE_BYTES);
                let _ = out.flush();
                break;
            }
            Ok(LineRead::Line) if line.trim().is_empty() => continue,
            Ok(LineRead::Line) => {}
        }
        if !authenticated {
            let (reply, step) = handshake.reply(&line, token);
            authenticated = step == AuthStep::Authenticated;
            if authenticated && reader.get_mut().authenticated().is_err() {
                break;
            }
            if write_reply(&mut out, &reply, MAX_RESPONSE_BYTES).is_err() || out.flush().is_err() || step == AuthStep::Rejected {
                break;
            }
            continue;
        }
        let reply = match repeat_auth_reply(&line) {
            Some(reply) => reply,
            None => match serde_json::from_str::<Value>(&line) {
                Ok(msg) => match answer(&msg, tx, host) {
                    Some(reply) => reply,
                    None => break,
                },
                Err(e) => json!({"id": null, "ok": false, "error": format!("bad JSON: {e}")}),
            },
        };
        if write_reply(&mut out, &reply, MAX_RESPONSE_BYTES).is_err() || out.flush().is_err() {
            break;
        }
    }
    close_after_reply(&out);
}

/// The reply to one request, waiting as long as its method may take; `None` once the app is gone.
fn answer(msg: &Value, tx: &Sender<ControlRequest>, host: &WindowHost) -> Option<Value> {
    let id = msg.get("id").cloned().unwrap_or(Value::Null);
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("").to_string();
    let params = msg.get("params").cloned().unwrap_or(json!({}));
    let deadline = craft::ui::runtime::motion::now() + reply_deadline(&method);
    let (mut request, answered) = ControlRequest::new(method, params);
    request.deadline = Some(deadline);
    let dispatch = request.dispatch.clone();
    tx.send(request).ok()?;
    host.repaint_in(egui::ViewportId::ROOT, -1.0);
    let mut reply = answered
        .recv_timeout(deadline.saturating_duration_since(craft::ui::runtime::motion::now()))
        .unwrap_or_else(|_| json!({"ok": false, "error": dispatch.give_up()}));
    if let Some(o) = reply.as_object_mut() {
        o.insert("id".into(), id);
    }
    Some(reply)
}

/// How long a closing connection's leftover input is read and dropped ([`close_after_reply`]).
const CLOSE_LINGER: Duration = Duration::from_millis(250);

/// Closes `stream` after its last reply without resetting it: the write side ends first, and what
/// the client still sends is read and dropped for at most [`CLOSE_LINGER`], so the client reads the
/// reply and then the end of the stream.
fn close_after_reply(mut stream: &TcpStream) {
    let _ = stream.shutdown(Shutdown::Write);
    let deadline = Instant::now() + CLOSE_LINGER;
    let mut sink = [0; 1024];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || stream.set_read_timeout(Some(left)).is_err() || matches!(stream.read(&mut sink), Ok(0) | Err(_)) {
            return;
        }
    }
}
