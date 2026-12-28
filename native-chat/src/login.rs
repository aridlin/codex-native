//! Authorization Code + PKCE for an independently registered native app.
//! No shared browser profile, desktop credentials or embedded client secret.
use super::{Client, Error};
use oauth2::{
    AuthUrl, AuthorizationCode, ClientId, CsrfToken, EndpointNotSet, EndpointSet, HttpRequest,
    HttpResponse, PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, Scope, TokenResponse, TokenUrl,
    basic::{BasicClient, BasicTokenResponse, BasicTokenType},
    url::Url,
};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use ureq::{Agent, http::HeaderValue};

type OAuth = BasicClient<EndpointSet, EndpointNotSet, EndpointNotSet, EndpointNotSet, EndpointSet>;
pub struct Login {
    listener: TcpListener,
    redirect: Url,
    client: Client,
    oauth: OAuth,
    state: CsrfToken,
    verifier: PkceCodeVerifier,
    start: Url,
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
        let redirect = parse(&format!("http://{socket}/callback"))?;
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

    fn callback(&self, stream: &TcpStream) -> Result<AuthorizationCode, Error> {
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .map_err(|_| Error::Network)?;
        let mut reader = BufReader::new(stream.take(8192));
        let mut request = String::new();
        reader.read_line(&mut request).map_err(|_| Error::Login)?;
        let mut words = request.split_whitespace();
        if words.next() != Some("GET") {
            return Err(Error::Login);
        }
        let target = words.next().ok_or(Error::Login)?;
        if !target.starts_with("/callback?")
            || target.contains(['#', '\\'])
            || !matches!(words.next(), Some("HTTP/1.1" | "HTTP/1.0"))
            || words.next().is_some()
        {
            return Err(Error::Login);
        }
        let mut host = false;
        for _ in 0..64 {
            let mut line = String::new();
            reader.read_line(&mut line).map_err(|_| Error::Login)?;
            if line == "\r\n" && host {
                let uri = self.redirect.join(target).map_err(|_| Error::Login)?;
                let mut code = None;
                let mut matched = false;
                for (field, value) in uri.query_pairs() {
                    match field.as_ref() {
                        "state" if !matched && value == self.state.secret().as_str() => {
                            matched = true
                        }
                        "code" if code.is_none() && !value.is_empty() => {
                            code = Some(AuthorizationCode::new(value.into_owned()))
                        }
                        "error" | "code" | "state" => return Err(Error::Login),
                        _ => {}
                    }
                }
                return code.filter(|_| matched).ok_or(Error::Login);
            }
            let (key, value) = line.split_once(':').ok_or(Error::Login)?;
            if key.eq_ignore_ascii_case("host") {
                if host || value.trim() != self.redirect.authority() {
                    return Err(Error::Login);
                }
                host = true;
            }
        }
        Err(Error::Login)
    }
    /// Run on a worker. Dropping this value closes the loopback listener.
    pub fn finish(mut self, timeout: Duration) -> Result<Client, Error> {
        let start = Instant::now();
        let mut stream = loop {
            if start.elapsed() >= timeout {
                return Err(Error::Cancelled);
            }
            match self.listener.accept() {
                Ok((s, _)) => break s,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(15))
                }
                Err(_) => return Err(Error::Network),
            }
        };
        let code = self.callback(&stream);
        let status = if code.is_ok() {
            "200 OK"
        } else {
            "400 Bad Request"
        };
        let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\nReturn to the native app to check sign-in."
        );
        drop(stream);
        drop(self.listener);
        let tokens = self
            .oauth
            .exchange_code(code?)
            .set_pkce_verifier(self.verifier)
            .request(&|req| exchange(&self.client.agent, req))
            .map_err(|_| Error::Login)?;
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
