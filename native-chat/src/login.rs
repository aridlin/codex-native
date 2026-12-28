//! Authorization Code + PKCE for an independently registered native app.
//! No shared browser profile, desktop credentials or embedded client secret.
use super::{Client, Error};
use oauth2::{
    AuthUrl, AuthorizationCode, ClientId, CsrfToken, EndpointNotSet, EndpointSet, HttpRequest,
    HttpResponse, PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, Scope, TokenResponse, TokenUrl,
    basic::{BasicClient, BasicTokenResponse, BasicTokenType},
    url::Url,
};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use ureq::{Agent, http::HeaderValue};

type OAuth = BasicClient<EndpointSet, EndpointNotSet, EndpointNotSet, EndpointNotSet, EndpointSet>;
const POLL: Duration = Duration::from_millis(20);

enum Callback {
    Code(AuthorizationCode, Option<String>),
    Denied,
}

pub struct Login {
    created: Instant,
    listener: TcpListener,
    pub(super) redirect: Url,
    pub(super) client: Client,
    oauth: OAuth,
    state: CsrfToken,
    pub(super) verifier: PkceCodeVerifier,
    pub(super) start: Url,
}
pub(super) struct Session {
    oauth: OAuth,
    tokens: BasicTokenResponse,
    issued: Instant,
}

fn exchange(agent: &Agent, request: HttpRequest) -> Result<HttpResponse, Error> {
    let reply = agent.run(request).map_err(|_| Error::Network)?;
    let (meta, mut body) = reply.into_parts();
    if !meta.status.is_success() {
        return Err(Error::Login);
    }
    let mut data = Vec::new();
    body.as_reader()
        .take(65537)
        .read_to_end(&mut data)
        .map_err(|_| Error::Network)?;
    if data.len() > 65536 {
        return Err(Error::Oversize);
    }
    Ok(HttpResponse::from_parts(meta, data))
}

impl Login {
    /// Start a fresh login for a registered public client. The calling
    /// application supplies trusted provider settings, never chat content.
    pub fn begin(
        base: &str,
        authorize: &str,
        token: &str,
        client_id: &str,
        scopes: &[&str],
    ) -> Result<Self, Error> {
        Self::with_path(base, authorize, token, client_id, scopes, "/callback")
    }
    pub(super) fn with_path(
        base: &str,
        authorize: &str,
        token: &str,
        client_id: &str,
        scopes: &[&str],
        path: &str,
    ) -> Result<Self, Error> {
        let client = Client::new(base)?;
        let parse = |s: &str| Url::parse(s).map_err(|_| Error::InvalidInput);
        let auth = parse(authorize)?;
        let service = parse(base)?;
        let exchange = parse(token)?;
        if client_id.trim().is_empty()
            || auth.origin() != exchange.origin()
            || [authorize, token]
                .iter()
                .any(|url| url.contains(['@', '#', '?', '\\']))
            || (auth.scheme() != "https"
                && !(auth.scheme() == "http"
                    && service.origin() == auth.origin()
                    && service.host_str() == Some("127.0.0.1")))
            || auth.scheme() != service.scheme()
        {
            return Err(Error::InvalidInput);
        }
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|_| Error::Network)?;
        listener.set_nonblocking(true).map_err(|_| Error::Network)?;
        let socket = listener.local_addr().map_err(|_| Error::Network)?;
        let redirect = parse(&format!("http://{socket}{path}"))?;
        let oauth = BasicClient::new(ClientId::new(client_id.to_owned()))
            .set_auth_uri(AuthUrl::from_url(auth))
            .set_token_uri(TokenUrl::from_url(exchange))
            .set_redirect_uri(RedirectUrl::from_url(redirect.clone()));
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let (start, state) = oauth
            .authorize_url(CsrfToken::new_random)
            .add_scopes(scopes.iter().map(|s| Scope::new((*s).to_string())))
            .set_pkce_challenge(challenge)
            .url();
        Ok(Self {
            created: Instant::now(),
            listener,
            redirect,
            client,
            oauth,
            state,
            verifier,
            start,
        })
    }
    /// Pass directly to the system browser once. Do not log the URL.
    pub fn url(&self) -> &str {
        self.start.as_str()
    }

    // Ignore unrelated requests and stale states. A provider denial only
    // terminates this login when it carries our unique, current state.
    fn parse_callback(&self, request: &str) -> Option<Callback> {
        let mut lines = request.split("\r\n");
        let first = lines.next()?;
        if first.contains(['\n', '\r']) {
            return None;
        }
        let mut words = first.split_ascii_whitespace();
        if words.next() != Some("GET") {
            return None;
        }
        let target = words.next()?;
        if target.split_once('?')?.0 != self.redirect.path()
            || target.contains(['#', '\\'])
            || !matches!(words.next(), Some("HTTP/1.1" | "HTTP/1.0"))
            || words.next().is_some()
        {
            return None;
        }
        let mut host = false;
        for (index, line) in lines.enumerate() {
            if index >= 63 || line.contains(['\r', '\n']) {
                return None;
            }
            let (key, value) = line.split_once(':')?;
            if key.eq_ignore_ascii_case("host") {
                if host || value.trim() != self.redirect.authority() {
                    return None;
                }
                host = true;
            }
        }
        if !host {
            return None;
        }
        let uri = self.redirect.join(target).ok()?;
        let mut result = None;
        let mut matched = false;
        let mut issued = None;
        for (field, value) in uri.query_pairs() {
            match field.as_ref() {
                "state" if !matched && value == self.state.secret().as_str() => matched = true,
                "code" if result.is_none() && !value.is_empty() => {
                    result = Some(Callback::Code(
                        AuthorizationCode::new(value.into_owned()),
                        None,
                    ))
                }
                "error" if result.is_none() && !value.is_empty() => result = Some(Callback::Denied),
                "client_id" if issued.is_none() && super::id(&value) => {
                    issued = Some(value.into_owned())
                }
                "client_id" | "error" | "code" | "state" => return None,
                _ => {}
            }
        }
        if !matched {
            return None;
        }
        if let Some(Callback::Code(_, id)) = &mut result {
            *id = issued;
        }
        result
    }

    fn callback(
        &self,
        mut stream: &TcpStream,
        active: &impl Fn() -> bool,
    ) -> Result<Option<Callback>, Error> {
        stream
            .set_read_timeout(Some(POLL))
            .map_err(|_| Error::Network)?;
        let mut input = [0; 8192];
        let mut used = 0;
        let opened = Instant::now();
        // Browsers sometimes preconnect on a second socket without sending
        // a request. Don't let it hold up the actual redirect behind it.
        while used < input.len() {
            if !active() {
                return Err(Error::Cancelled);
            }
            let limit = if used == 0 {
                Duration::from_millis(120)
            } else {
                Duration::from_secs(2)
            };
            if opened.elapsed() >= limit {
                return Ok(None);
            }
            let n = match stream.read(&mut input[used..]) {
                Ok(0) => return Ok(None),
                Ok(n) => n,
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Err(_) => return Ok(None),
            };
            let scan = used.saturating_sub(3);
            used += n;
            if let Some(end) = input[scan..used].windows(4).position(|w| w == b"\r\n\r\n") {
                let callback = std::str::from_utf8(&input[..scan + end])
                    .ok()
                    .and_then(|text| self.parse_callback(text));
                if !active() {
                    return Err(Error::Cancelled);
                }
                let status = if matches!(callback, Some(Callback::Code(..))) {
                    "200 OK"
                } else {
                    "400 Bad Request"
                };
                if stream.set_write_timeout(Some(POLL)).is_ok() {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\nReturn to the native app to check sign-in."
                    );
                }
                return Ok(callback);
            }
        }
        Ok(None)
    }

    /// Run on a worker. Dropping this value closes the loopback listener.
    pub fn finish(self, timeout: Duration) -> Result<Client, Error> {
        self.finish_while(timeout, || true)
    }

    /// Accept a redirect while the initiating client remains connected.
    /// The timeout runs from creation of the login, including browser launch.
    pub fn finish_while(
        mut self,
        timeout: Duration,
        active: impl Fn() -> bool,
    ) -> Result<Client, Error> {
        let created = self.created;
        let pending = || active() && created.elapsed() < timeout;
        let (code, _) = self.wait(&pending)?;
        drop(self.listener);
        let tokens = self
            .oauth
            .exchange_code(code)
            .set_pkce_verifier(self.verifier)
            .request(&|req| {
                if !pending() {
                    return Err(Error::Cancelled);
                }
                exchange(&self.client.agent, req)
            });
        if !pending() {
            return Err(Error::Cancelled);
        }
        let tokens = tokens.map_err(|_| Error::Login)?;
        if tokens.token_type() != &BasicTokenType::Bearer
            || tokens.access_token().secret().is_empty()
        {
            return Err(Error::Login);
        }
        self.client.session = Some(Mutex::new(Session {
            oauth: self.oauth,
            tokens,
            issued: Instant::now(),
        }));
        Ok(self.client)
    }
    pub(super) fn wait(
        &self,
        pending: &impl Fn() -> bool,
    ) -> Result<(AuthorizationCode, Option<String>), Error> {
        loop {
            if !pending() {
                return Err(Error::Cancelled);
            }
            let stream = match self.listener.accept() {
                Ok((s, _)) => s,
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    std::thread::sleep(POLL);
                    continue;
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => return Err(Error::Network),
            };
            let callback = self.callback(&stream, pending)?;
            if !pending() {
                return Err(Error::Cancelled);
            }
            match callback {
                Some(Callback::Code(code, client)) => return Ok((code, client)),
                Some(Callback::Denied) => return Err(Error::Login),
                None => continue,
            }
        }
    }
}
impl Session {
    pub(super) fn header(&mut self, agent: &Agent) -> Result<HeaderValue, Error> {
        if self
            .tokens
            .expires_in()
            .is_some_and(|ttl| self.issued.elapsed() >= ttl.saturating_sub(Duration::from_secs(10)))
        {
            let refresh = self.tokens.refresh_token().ok_or(Error::Login)?;
            let mut next = self
                .oauth
                .exchange_refresh_token(refresh)
                .request(&|req| exchange(agent, req))
                .map_err(|_| Error::Login)?;
            if next.token_type() != &BasicTokenType::Bearer
                || next.access_token().secret().is_empty()
            {
                return Err(Error::Login);
            }
            if next.refresh_token().is_none() {
                next.set_refresh_token(Some(refresh.clone()))
            }
            self.tokens = next;
            self.issued = Instant::now();
        }
        let mut h =
            HeaderValue::from_str(&format!("Bearer {}", self.tokens.access_token().secret()))
                .map_err(|_| Error::Login)?;
        h.set_sensitive(true);
        Ok(h)
    }
}
