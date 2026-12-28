//! One local HTTP exchange per test. No browser, profile or account is used.
use native_chat::{Client, Message, Turn};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

const IO_TIMEOUT: Duration = Duration::from_secs(3);

struct Request {
    method: String,
    target: String,
    body: Vec<u8>,
}

fn request(socket: &TcpStream) -> Request {
    let mut reader = BufReader::new(socket);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap().to_owned();
    let target = parts.next().unwrap().to_owned();
    let mut length = 0;
    let mut chunked = false;
    loop {
        line.clear();
        assert_ne!(
            reader.read_line(&mut line).unwrap(),
            0,
            "missing header terminator"
        );
        if line.trim().is_empty() {
            break;
        }
        let (key, value) = line.trim_end().split_once(':').unwrap();
        match key.to_ascii_lowercase().as_str() {
            "content-length" => length = value.trim().parse::<usize>().unwrap(),
            "transfer-encoding" => chunked = value.trim().eq_ignore_ascii_case("chunked"),
            "cookie" | "authorization" => panic!("unexpected account-specific header"),
            _ => {}
        }
    }

    let mut body = Vec::new();
    loop {
        if chunked {
            line.clear();
            reader.read_line(&mut line).unwrap();
            let size = line.trim().split(';').next().unwrap();
            length = usize::from_str_radix(size, 16).unwrap();
        }
        assert!(length <= 64 * 1024 - body.len());
        let start = body.len();
        body.resize(start + length, 0);
        reader.read_exact(&mut body[start..]).unwrap();
        if !chunked {
            break;
        }
        let mut end = [0; 2];
        reader.read_exact(&mut end).unwrap();
        assert_eq!(&end, b"\r\n");
        if length == 0 {
            break;
        }
    }
    Request {
        method,
        target,
        body,
    }
}

/// Keep listening until the client returns so redirects and retries are
/// observable even when the first response deliberately closes the socket.
fn exchange(
    call: impl FnOnce(&Client) + Send + 'static,
    reply: impl FnOnce(&mut TcpStream, Request),
) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}/test", listener.local_addr().unwrap());
    let worker = thread::spawn(move || {
        let client = Client::new(&base).unwrap();
        call(&client);
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut response = Some(reply);
    loop {
        assert!(Instant::now() < deadline, "loopback client timed out");
        let finished = worker.is_finished();
        match listener.accept() {
            Ok((mut socket, peer)) => {
                assert!(peer.ip().is_loopback());
                let serve = response.take().expect("unexpected retry or redirect");
                socket.set_read_timeout(Some(IO_TIMEOUT)).unwrap();
                socket.set_write_timeout(Some(IO_TIMEOUT)).unwrap();
                let req = request(&socket);
                serve(&mut socket, req);
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                if finished {
                    break;
                }
                thread::sleep(Duration::from_millis(3));
            }
            Err(e) => panic!("accept failed: {e}"),
        }
    }
    worker.join().unwrap();
    assert!(response.is_none(), "client never contacted the fixture");
}

fn json_response(socket: &mut TcpStream, data: Value) {
    let body = data.to_string();
    write!(
        socket,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}

#[test]
fn list_uses_returned_count_for_next_offset() {
    exchange(
        |client| {
            let page = client.list(0, 20).unwrap();
            assert_eq!(page.rows.len(), 1);
            assert_eq!(page.rows[0].id, "alpha");
            assert_eq!(page.rows[0].title, "Pond notes");
            assert_eq!(page.next, Some(1));
        },
        |socket, req| {
            assert_eq!(req.method, "GET");
            let (path, query) = req.target.split_once('?').unwrap();
            assert_eq!(path, "/test/conversations");
            let mut fields: Vec<_> = query.split('&').collect();
            fields.sort_unstable();
            assert_eq!(fields, ["limit=20", "offset=0", "order=updated"]);
            json_response(
                socket,
                json!({
                    "items": [{"id":"alpha", "title":"Pond notes", "update_time":123}],
                    "total":2
                }),
            );
        },
    );
}

fn message(id: &str, role: &str, text: &str) -> Value {
    json!({"id":id, "author":{"role":role}, "content":{"content_type":"text","parts":[text]}})
}

#[test]
fn open_follows_only_the_active_branch() {
    exchange(
        |client| {
            let chat = client.open("alpha").unwrap();
            assert_eq!(chat.id, "alpha");
            assert_eq!(chat.current, "p1");
            let transcript: Vec<_> = chat
                .messages
                .iter()
                .map(|m| (m.id.as_str(), m.role.as_str(), m.text.as_str()))
                .collect();
            assert_eq!(
                transcript,
                [
                    ("u1", "user", "What did you see?"),
                    ("p1", "assistant", "A heron."),
                ]
            );
        },
        |socket, req| {
            assert_eq!(req.method, "GET");
            assert_eq!(req.target, "/test/conversation/alpha");
            json_response(
                socket,
                json!({
                    "conversation_id":"alpha", "id":"alpha", "title":"Pond notes", "current_node":"p1",
                    "mapping":{
                        "root":{"id":"root", "parent":null, "children":["u1"], "message":null},
                        "u1":{"id":"u1", "parent":"root", "children":["p1","other"],
                            "message":message("u1","user","What did you see?")},
                        "other":{"id":"other", "parent":"u1", "children":[],
                            "message":message("other","assistant","Wrong branch.")},
                        "p1":{"id":"p1", "parent":"u1", "children":[],
                            "message":message("p1","assistant","A heron.")}
                    }
                }),
            );
        },
    );
}

fn turn() -> Turn<'static> {
    Turn {
        conversation: Some("alpha"),
        parent: "p1",
        id: "u2",
        model: "auto",
        text: "hello",
    }
}

fn check_send(req: Request) {
    assert_eq!(req.method, "POST");
    assert_eq!(req.target, "/test/f/conversation");
    let body: Value = serde_json::from_slice(&req.body).unwrap();
    assert_eq!(body["action"], "next");
    assert_eq!(body["parent_message_id"], "p1");
    assert_eq!(body["conversation_id"], "alpha");
    assert_eq!(body["model"], "auto");
    assert_eq!(body["messages"].as_array().unwrap().len(), 1);
    let user = &body["messages"][0];
    assert_eq!(user["id"], "u2");
    assert_eq!(user["author"]["role"], "user");
    assert_eq!(user["content"]["content_type"], "text");
    assert_eq!(user["content"]["parts"], json!(["hello"]));
}

#[test]
fn fragmented_chunked_stream_delivers_snapshots() {
    exchange(
        |client| {
            let mut observed = Vec::new();
            client
                .send(turn(), |m: &Message| {
                    assert_eq!(m.id, "a1");
                    assert_eq!(m.role, "assistant");
                    observed.push(m.text.clone());
                    true
                })
                .unwrap();
            assert_eq!(observed, ["Hi", "Hi 🌿"]);
        },
        |socket, req| {
            check_send(req);
            let mut stream = String::from(": keep-alive\r\n\r\n");
            for text in ["Hi", "Hi 🌿"] {
                let frame =
                    json!({"conversation_id":"alpha","message":message("a1","assistant",text)});
                stream.push_str(&format!("data: {frame}\r\n\r\n"));
            }
            stream.push_str("data: [DONE]\n\n");
            let mut response = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
            // Three-byte HTTP chunks must split the four-byte Unicode scalar.
            for part in stream.as_bytes().chunks(3) {
                write!(response, "{:x}\r\n", part.len()).unwrap();
                response.extend_from_slice(part);
                response.extend_from_slice(b"\r\n");
            }
            response.extend_from_slice(b"0\r\n\r\n");
            socket.write_all(&response).unwrap();
        },
    );
}

#[test]
fn disconnect_after_receiving_a_turn_never_replays_it() {
    exchange(
        |client| {
            assert!(
                client
                    .send(turn(), |_| panic!("unexpected snapshot"))
                    .is_err()
            );
        },
        |_socket, req| check_send(req),
    );
}

#[test]
fn refuses_redirects_even_on_the_same_origin() {
    exchange(
        |client| assert!(client.list(0, 20).is_err()),
        |socket, req| {
            assert_eq!(req.method, "GET");
            socket.write_all(b"HTTP/1.1 307 Temporary Redirect\r\nLocation: /test/unexpected\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        },
    );
}
