//! A synthetic public OAuth client, provider and callback on IPv4 loopback.
//! No user profile, browser, external URL or registered account is needed.
use native_chat::{Error, Login};
use oauth2::url::{Url, form_urlencoded};
use oauth2::{PkceCodeChallenge, PkceCodeVerifier};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(5);
type Fields = BTreeMap<String, String>;

fn begin() -> (Login, TcpListener, Fields) {
    let provider = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    provider.set_nonblocking(true).unwrap();
    let base = format!("http://{}", provider.local_addr().unwrap());
    let login = Login::begin(
        &base,
        &format!("{base}/authorize"),
        &format!("{base}/token"),
        "local-demo",
        &["conversations"],
    )
    .unwrap();
    let url = Url::parse(login.url()).unwrap();
    assert!(url.origin().ascii_serialization() == base && url.path() == "/authorize");
    let query: Fields = url.query_pairs().into_owned().collect();
    assert!(query["response_type"] == "code");
    assert!(query["client_id"] == "local-demo");
    assert!(
        query["scope"]
            .split_whitespace()
            .any(|s| s == "conversations")
    );
    assert!(!query["state"].is_empty());
    assert!(query["code_challenge_method"] == "S256");
    assert!(!query.contains_key("code_verifier"));
    (login, provider, query)
}

fn address(query: &Fields) -> SocketAddr {
    let redirect = Url::parse(&query["redirect_uri"]).unwrap();
    assert!(redirect.scheme() == "http" && redirect.host_str() == Some("127.0.0.1"));
    SocketAddr::from((Ipv4Addr::LOCALHOST, redirect.port().unwrap()))
}

fn connect(query: &Fields) -> TcpStream {
    let socket = TcpStream::connect_timeout(&address(query), TIMEOUT).unwrap();
    socket.set_write_timeout(Some(TIMEOUT)).unwrap();
    socket.set_read_timeout(Some(TIMEOUT)).unwrap();
    socket
}

fn callback(query: &Fields, state: &str) -> TcpStream {
    let mut redirect = Url::parse(&query["redirect_uri"]).unwrap();
    let addr = address(query);
    redirect
        .query_pairs_mut()
        .append_pair("state", state)
        .append_pair("code", "fixture-code");
    let mut socket = connect(query);
    write!(
        socket,
        "GET {}?{} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n",
        redirect.path(),
        redirect.query().unwrap()
    )
    .unwrap();
    socket
}

fn request(provider: &TcpListener, method: &str, path: &str) -> (TcpStream, Fields, Vec<u8>) {
    let deadline = Instant::now() + TIMEOUT;
    let socket = loop {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for fixture request"
        );
        match provider.accept() {
            Ok((socket, _)) => break socket,
            Err(e) if e.kind() == ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(5)),
            Err(e) => panic!("fixture accept failed: {e}"),
        }
    };
    socket.set_read_timeout(Some(TIMEOUT)).unwrap();
    socket.set_write_timeout(Some(TIMEOUT)).unwrap();
    let mut reader = BufReader::new(socket);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let mut parts = line.split_whitespace();
    assert!(parts.next() == Some(method));
    assert!(parts.next().unwrap().split('?').next() == Some(path));
    let mut headers = Fields::new();
    loop {
        line.clear();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line.trim().is_empty() {
            break;
        }
        let (key, value) = line.split_once(':').unwrap();
        headers.insert(key.to_ascii_lowercase(), value.trim().to_owned());
    }
    let size = headers
        .get("content-length")
        .map_or(0, |v| v.parse::<usize>().unwrap());
    assert!(size <= 16 * 1024);
    let mut body = vec![0; size];
    reader.read_exact(&mut body).unwrap();
    (reader.into_inner(), headers, body)
}

fn reply(mut socket: TcpStream, body: &str) {
    write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
}

#[test]
fn synthetic_login_uses_pkce_then_lists_with_bearer() {
    let (login, provider, query) = begin();
    let server = thread::spawn(move || {
        // Keep the callback connection open while the provider exchanges the code.
        let _callback = callback(&query, &query["state"]);
        let (socket, headers, body) = request(&provider, "POST", "/token");
        assert!(headers["content-type"].starts_with("application/x-www-form-urlencoded"));
        let form: Fields = form_urlencoded::parse(&body).into_owned().collect();
        assert!(form["grant_type"] == "authorization_code");
        assert!(form["client_id"] == "local-demo" && !form.contains_key("client_secret"));
        assert!(form["code"] == "fixture-code");
        assert!(form["redirect_uri"] == query["redirect_uri"]);
        let verifier = PkceCodeVerifier::new(form["code_verifier"].clone());
        let proof = PkceCodeChallenge::from_code_verifier_sha256(&verifier);
        assert!(proof.as_str() == query["code_challenge"]);
        reply(
            socket,
            r#"{"access_token":"synthetic-only","token_type":"Bearer","expires_in":3600}"#,
        );

        let (socket, headers, _) = request(&provider, "GET", "/conversations");
        assert!(headers["authorization"] == "Bearer synthetic-only");
        reply(
            socket,
            r#"{"items":[{"id":"alpha","title":"Garden"}],"total":1}"#,
        );
    });
    let client = login.finish(TIMEOUT).unwrap();
    let page = client.list(0, 20).unwrap();
    server.join().unwrap();
    assert_eq!(page.rows.len(), 1);
    assert_eq!(page.rows[0].id, "alpha");
    assert_eq!(page.rows[0].title, "Garden");
}

fn assert_closed(provider: &TcpListener, query: &Fields) {
    assert!(matches!(provider.accept(), Err(e) if e.kind() == ErrorKind::WouldBlock));
    assert!(TcpStream::connect_timeout(&address(query), Duration::from_millis(100)).is_err());
}

#[test]
fn disconnected_or_expired_login_ignores_a_queued_callback() {
    for expired in [false, true] {
        let (login, provider, query) = begin();
        let _callback = callback(&query, &query["state"]);
        let result = if expired {
            thread::sleep(Duration::from_millis(10));
            login.finish(Duration::from_millis(1))
        } else {
            login.finish_while(TIMEOUT, || false)
        };
        assert!(matches!(result, Err(Error::Cancelled)));
        assert_closed(&provider, &query);
    }
}

#[test]
fn disconnect_interrupts_a_stalled_header_read() {
    let (login, provider, query) = begin();
    let mut socket = connect(&query);
    socket
        .write_all(b"GET /callback?code=partial HTTP/1.1\r\nHost: ")
        .unwrap();
    let start = Instant::now();
    let result = login.finish_while(TIMEOUT, || start.elapsed() < Duration::from_millis(60));
    assert!(matches!(result, Err(Error::Cancelled)));
    assert!(start.elapsed() < Duration::from_secs(1));
    assert_closed(&provider, &query);
}

#[test]
fn idle_preconnect_and_spurious_requests_do_not_consume_login() {
    let (login, provider, query) = begin();
    let _idle = connect(&query);
    let mut stale = callback(&query, "invalid-state");
    let state = &query["state"];
    let host = address(&query);
    let mut oversized = connect(&query);
    write!(
        oversized,
        "GET /callback?state={state}&code=ignored HTTP/1.1\r\nHost: {host}\r\nPadding: {}\r\n\r\n",
        "a".repeat(8192)
    )
    .unwrap();
    let mut duplicate = connect(&query);
    write!(
        duplicate,
        "GET /callback?state={state}&state={state}&code=ignored HTTP/1.1\r\nHost: {host}\r\n\r\n"
    )
    .unwrap();
    let mut valid = callback(&query, state);
    let server = thread::spawn(move || {
        let (socket, _, body) = request(&provider, "POST", "/token");
        let fields: Fields = form_urlencoded::parse(&body).into_owned().collect();
        assert_eq!(fields["code"], "fixture-code");
        reply(
            socket,
            r#"{"access_token":"synthetic-only","token_type":"Bearer"}"#,
        );
    });
    let start = Instant::now();
    login.finish(TIMEOUT).unwrap();
    assert!(start.elapsed() < Duration::from_secs(2));
    server.join().unwrap();
    for (stream, status) in [
        (&mut stale, "400"),
        (&mut duplicate, "400"),
        (&mut valid, "200"),
    ] {
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        assert!(line.starts_with(&format!("HTTP/1.1 {status} ")));
    }
}

#[test]
fn only_a_matching_state_denial_ends_login() {
    let (login, provider, query) = begin();
    let mut stale = connect(&query);
    let mut denial = connect(&query);
    for (stream, state) in [
        (&mut stale, "expired"),
        (&mut denial, query["state"].as_str()),
    ] {
        write!(
            stream,
            "GET /callback?state={state}&error=access_denied HTTP/1.1\r\nHost: {}\r\n\r\n",
            address(&query)
        )
        .unwrap();
    }
    assert!(matches!(login.finish(TIMEOUT), Err(Error::Login)));
    let mut status = String::new();
    BufReader::new(denial).read_line(&mut status).unwrap();
    assert!(status.starts_with("HTTP/1.1 400 "));
    assert_closed(&provider, &query);
}

#[test]
fn disconnect_during_provider_response_never_installs_a_session() {
    let (login, provider, query) = begin();
    let _callback = callback(&query, &query["state"]);
    let active = Arc::new(AtomicBool::new(true));
    let remote = active.clone();
    let server = thread::spawn(move || {
        let (socket, _, _) = request(&provider, "POST", "/token");
        assert_closed(&provider, &query);
        remote.store(false, Ordering::Release);
        reply(
            socket,
            r#"{"access_token":"synthetic-only","token_type":"Bearer"}"#,
        );
    });
    let result = login.finish_while(TIMEOUT, || active.load(Ordering::Acquire));
    server.join().unwrap();
    assert!(matches!(result, Err(Error::Cancelled)));
}

#[test]
fn refresh_before_send_and_continue_on_the_returned_branch() {
    let (login, provider, query) = begin();
    let server = thread::spawn(move || {
        let _callback = callback(&query, &query["state"]);
        let (socket, _, _) = request(&provider, "POST", "/token");
        reply(
            socket,
            r#"{"access_token":"initial","refresh_token":"fake-refresh","token_type":"Bearer","expires_in":0}"#,
        );
        let (socket, _, form) = request(&provider, "POST", "/token");
        let fields: Fields = form_urlencoded::parse(&form).into_owned().collect();
        assert!(
            fields["grant_type"] == "refresh_token" && fields["refresh_token"] == "fake-refresh"
        );
        reply(
            socket,
            r#"{"access_token":"replacement","token_type":"Bearer","expires_in":3600}"#,
        );
        let (mut socket, headers, body) = request(&provider, "POST", "/f/conversation");
        assert!(headers["authorization"] == "Bearer replacement");
        let message: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(message.get("conversation_id").is_none());
        let data = concat!(
            r#"data: {"conversation_id":"alpha","message":{"author":{"role":"assistant"},"content":{"content_type":"text","parts":["Hello"]},"id":"a1"}}"#,
            "\n\ndata: [DONE]\n\n"
        );
        write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}", data.len()).unwrap();
        drop(socket);
        let (socket, headers, _) = request(&provider, "GET", "/conversation/alpha");
        assert!(headers["authorization"] == "Bearer replacement");
        reply(
            socket,
            r#"{"id":"alpha","current_node":"a1","mapping":{"a1":{"parent":null,"message":{"id":"a1","author":{"role":"assistant"},"content":{"content_type":"text","parts":["Hello"]}}}}}"#,
        );
    });
    let client = login.finish(TIMEOUT).unwrap();
    let mut events = Vec::new();
    let chat = client
        .send(
            native_chat::Turn {
                conversation: None,
                parent: "p1",
                id: "u2",
                model: "auto",
                text: "hi",
            },
            |msg| {
                events.push(msg.clone());
                true
            },
        )
        .unwrap();
    let thread = client.open(&chat).unwrap();
    assert_eq!(thread.current, "a1");
    assert_eq!(thread.messages, events);
    server.join().unwrap();
}
