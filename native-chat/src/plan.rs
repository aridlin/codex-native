//! Direct, open-source Sign in with ChatGPT. This grant is exclusively for
//! inference. It cannot authorize the other client’s conversation endpoints.
mod files;
mod renewal;
use super::{Client, Error, Login, MAX_STREAM, Message, Turn, id, sse};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
pub use files::Attachment;
use oauth2::CsrfToken;
pub use renewal::Storage;
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use serde_json::{Value, json};
use std::{
    io::{BufReader, Read},
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use ureq::{
    Body,
    http::{HeaderValue, Response},
};

const ISSUER: &str = "https://auth.openai.com";
const API: &str = "https://api.openai.com/v1";
const DYNAMIC: &str = "dynamic_agent_client";
const DIRECT: &str = "chatgpt.tokens.use.direct";
const SCOPES: &[&str] = &[
    "openid",
    "profile",
    "email",
    "offline_access",
    "resource.invoke",
    DIRECT,
];

pub struct PlanLogin {
    login: Login,
    nonce: CsrfToken,
    previous: Option<String>,
    issuer: String,
}
pub struct Plan {
    http: Client,
    issuer: String,
    client_id: String,
    session: Mutex<Option<Credentials>>,
    subject: String,
    storage: Option<Box<dyn Storage>>,
    models: Vec<(String, String)>,
}
struct Credentials {
    token: HeaderValue,
    refresh: Option<String>,
    issued: Instant,
    lifetime: Duration,
}
fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str, Error> {
    v[k].as_str()
        .filter(|s| !s.trim().is_empty() && !s.chars().any(char::is_control))
        .ok_or(Error::Login)
}
fn json_body(result: Result<Response<Body>, ureq::Error>) -> Result<Value, Error> {
    let mut body = Client::checked(result, "application/json")?;
    let data = body
        .with_config()
        .limit(1024 * 1024)
        .read_to_vec()
        .map_err(|_| Error::InvalidData)?;
    serde_json::from_slice(&data).map_err(|_| Error::InvalidData)
}
fn decode(s: &str) -> Result<Vec<u8>, Error> {
    B64.decode(s).map_err(|_| Error::Login)
}
fn verify(
    jwt: &str,
    keys: &Value,
    issuer: &str,
    client: &str,
    nonce: &str,
) -> Result<String, Error> {
    let (signed, sig) = jwt.rsplit_once('.').ok_or(Error::Login)?;
    let (h, p) = signed.split_once('.').ok_or(Error::Login)?;
    let header: Value = serde_json::from_slice(&decode(h)?).map_err(|_| Error::Login)?;
    if header["alg"] != "RS256" || header.get("crit").is_some() {
        return Err(Error::Login);
    }
    let kid = field(&header, "kid")?;
    let key = keys["keys"]
        .as_array()
        .and_then(|ks| {
            ks.iter().find(|k| {
                k["kid"] == kid
                    && k["kty"] == "RSA"
                    && k.get("use").is_none_or(|v| v == "sig")
                    && k.get("alg").is_none_or(|v| v == "RS256")
            })
        })
        .ok_or(Error::Login)?;
    let key = RsaPublicKeyComponents {
        n: decode(field(key, "n")?)?,
        e: decode(field(key, "e")?)?,
    };
    key.verify(
        &RSA_PKCS1_2048_8192_SHA256,
        signed.as_bytes(),
        &decode(sig)?,
    )
    .map_err(|_| Error::Login)?;
    let claims: Value = serde_json::from_slice(&decode(p)?).map_err(|_| Error::Login)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Login)?
        .as_secs();
    let aud = &claims["aud"];
    let valid_aud = aud == client
        || aud.as_array().is_some_and(|a| {
            a.iter().any(|v| v == client) && (a.len() == 1 || claims["azp"] == client)
        });
    if claims["iss"] != issuer
        || !valid_aud
        || claims.get("azp").is_some_and(|v| v != client)
        || claims["nonce"] != nonce
        || claims["exp"].as_u64().is_none_or(|t| t <= now)
        || claims
            .get("nbf")
            .is_some_and(|v| v.as_u64().is_none_or(|t| t > now))
    {
        return Err(Error::Login);
    }
    Ok(field(&claims, "sub")?.to_owned())
}
impl PlanLogin {
    fn endpoints() -> Result<(String, String), Error> {
        #[cfg(debug_assertions)]
        if let Some(port) = option_env!("CODEX_NATIVE_PLAN_TEST_PORT") {
            let origin = format!(
                "http://127.0.0.1:{}",
                port.parse::<u16>().map_err(|_| Error::InvalidInput)?
            );
            return Ok((origin.clone(), format!("{origin}/v1")));
        }
        Ok((ISSUER.to_owned(), API.to_owned()))
    }
    pub fn begin(host: &str, client: Option<&str>) -> Result<Self, Error> {
        let (issuer, api) = Self::endpoints()?;
        Self::start(host, client, &issuer, &api)
    }
    fn start(
        host: &str,
        client: Option<&str>,
        issuer: &str,
        resource: &str,
    ) -> Result<Self, Error> {
        if !id(host.strip_prefix("urn:uuid:").unwrap_or(host))
            || client.is_some_and(|s| !id(s) || s == DYNAMIC)
        {
            return Err(Error::InvalidInput);
        }
        let mut login = Login::with_path(
            resource,
            &format!("{issuer}/api/accounts/authorize"),
            &format!("{issuer}/api/accounts/oauth/token"),
            client.unwrap_or(DYNAMIC),
            SCOPES,
            "/auth/callback",
        )?;
        let nonce = CsrfToken::new_random();
        {
            let mut query = login.start.query_pairs_mut();
            query
                .append_pair("resource", resource)
                .append_pair("ext_agent_host_id", host)
                .append_pair("nonce", nonce.secret());
            if client.is_none() {
                query.append_pair("agent_name_hint", "Codex Native");
            }
        }
        Ok(Self {
            login,
            nonce,
            previous: client.map(String::from),
            issuer: issuer.into(),
        })
    }
    pub fn url(&self) -> &str {
        self.login.url()
    }
    /// Persist only the issued registration and the verified identity binding.
    /// The caller checks any existing binding before accepting this session.
    pub fn finish(
        self,
        active: impl Fn() -> bool,
        mut register: impl FnMut(&str, Option<&str>) -> Result<(), Error>,
    ) -> Result<Plan, Error> {
        let start = Instant::now();
        let pending = || active() && start.elapsed() < Duration::from_secs(240);
        let (code, issued) = self.login.wait(&pending)?;
        let client_id = match (self.previous, issued) {
            (Some(old), new) if new.as_ref().is_none_or(|v| *v == old) => old,
            (None, Some(new)) if new != DYNAMIC => new,
            _ => return Err(Error::Login),
        };
        register(&client_id, None)?;
        if !pending() {
            return Err(Error::Cancelled);
        }
        let http = self.login.client;
        let tokens = json_body(
            http.agent
                .post(format!("{}/api/accounts/oauth/token", self.issuer))
                .send_form([
                    ("grant_type", "authorization_code"),
                    ("code", code.secret().as_str()),
                    ("client_id", &client_id),
                    ("code_verifier", self.login.verifier.secret()),
                    ("resource", &http.root),
                    ("redirect_uri", self.login.redirect.as_str()),
                ]),
        )?;
        if !pending() {
            return Err(Error::Cancelled);
        }
        let keys = json_body(
            http.agent
                .get(format!("{}/.well-known/jwks.json", self.issuer))
                .call(),
        )?;
        let subject = verify(
            field(&tokens, "id_token")?,
            &keys,
            &self.issuer,
            &client_id,
            self.nonce.secret(),
        )?;
        if !pending() {
            return Err(Error::Cancelled);
        }
        register(&client_id, Some(&subject))?;
        let credentials = Credentials::parse(&tokens, None)?;
        let plan = Plan {
            subject,
            storage: None,
            http,
            client_id,
            issuer: self.issuer,
            session: Mutex::new(Some(credentials)),
            models: vec![],
        };
        plan.catalog(pending)
    }
}
impl Plan {
    fn catalog(mut self, pending: impl Fn() -> bool) -> Result<Self, Error> {
        if !pending() {
            return Err(Error::Cancelled);
        }
        let plan = &mut self;
        let catalog = json_body(
            plan.http
                .agent
                .get(format!("{}/models", plan.http.root))
                .header("Authorization", plan.authorization()?)
                .call(),
        )?;
        plan.models = catalog["models"]
            .as_array()
            .ok_or(Error::UnexpectedResponse)?
            .iter()
            .filter(|m| m["visibility"] == "list")
            .filter_map(|m| {
                let slug = field(m, "slug").ok()?;
                let name = field(m, "display_name").ok()?;
                (slug.len() <= 160 && name.len() <= 160).then(|| (slug.into(), name.into()))
            })
            .collect();
        if plan.models.is_empty() {
            return Err(Error::UnexpectedResponse);
        }
        if !pending() {
            return Err(Error::Cancelled);
        }
        Ok(self)
    }
}
impl Credentials {
    fn parse(t: &Value, old: Option<&str>) -> Result<Self, Error> {
        if !field(t, "token_type")?.eq_ignore_ascii_case("bearer") {
            return Err(Error::Login);
        }
        if (old.is_none() || t.get("scope").is_some())
            && !t["scope"]
                .as_str()
                .is_some_and(|s| s.split_ascii_whitespace().any(|v| v == DIRECT))
        {
            return Err(Error::PlanPermission);
        }
        let mut token = HeaderValue::from_str(&format!("Bearer {}", field(t, "access_token")?))
            .map_err(|_| Error::Login)?;
        token.set_sensitive(true);
        let refresh = if t.get("refresh_token").is_some() {
            Some(field(t, "refresh_token")?.into())
        } else {
            old.map(str::to_owned)
        };
        Ok(Self {
            token,
            refresh,
            issued: Instant::now(),
            lifetime: Duration::from_secs(
                t["expires_in"]
                    .as_u64()
                    .filter(|n| *n > 0)
                    .ok_or(Error::Login)?,
            ),
        })
    }
}
impl Plan {
    pub fn models(&self) -> &[(String, String)] {
        &self.models
    }
    fn authorization(&self) -> Result<HeaderValue, Error> {
        let mut guard = self.session.lock().map_err(|_| Error::Login)?;
        let current = guard.as_mut().ok_or(Error::Login)?;
        if current.issued.elapsed() >= current.lifetime.saturating_sub(Duration::from_secs(30)) {
            let refresh = current.refresh.as_deref().ok_or(Error::Login)?;
            match self.renew(refresh) {
                Ok(next) => *current = next,
                Err(e @ (Error::Expired | Error::Keyring)) => {
                    *guard = None;
                    return Err(e);
                }
                Err(e) => return Err(e),
            }
        }
        Ok(current.token.clone())
    }
    /// Stop granting requests immediately, then attempt remote revocation.
    pub fn sign_out(&self) -> Result<(), Error> {
        let session = self.session.lock().map_err(|_| Error::Login)?.take();
        let remote = session
            .and_then(|s| s.refresh)
            .map_or(Ok(()), |t| self.revoke(&t));
        if let Some(store) = &self.storage {
            store.clear()?;
        }
        remote
    }
    fn revoke(&self, token: &str) -> Result<(), Error> {
        for attempt in 0..3 {
            let response = self
                .http
                .agent
                .post(format!("{}/api/accounts/oauth/revoke", self.issuer))
                .send_form([
                    ("token", token),
                    ("token_type_hint", "refresh_token"),
                    ("client_id", &self.client_id),
                ]);
            if let Ok(r) = response {
                if r.status() == 200 {
                    return Ok(());
                }
                if !r.status().is_server_error() {
                    break;
                }
            }
            if attempt < 2 {
                std::thread::sleep(Duration::from_millis(250 << attempt))
            }
        }
        Err(Error::Network)
    }
    /// Only explicit local user/assistant turns are included. No account
    /// history identifiers, workspace instructions, tools or earlier attachments.
    pub fn send(
        &self,
        turn: Turn<'_>,
        history: &[Message],
        files: Vec<Attachment>,
        active: impl Fn() -> bool,
        mut receive: impl FnMut(&str) -> bool,
    ) -> Result<String, Error> {
        if !self.models.iter().any(|(slug, _)| slug == turn.model)
            || !id(turn.id)
            || turn.text.trim().is_empty()
            || turn.text.len() > 1024 * 1024
            || history.len() > 2000
            || !history.len().is_multiple_of(2)
            || history.is_empty() != turn.conversation.is_none()
            || history.last().is_some_and(|m| m.id != turn.parent)
        {
            return Err(Error::InvalidInput);
        }
        let mut input = Vec::new();
        let mut size = turn.text.len();
        for (i, m) in history.iter().enumerate() {
            if m.role != if i % 2 == 0 { "user" } else { "assistant" } {
                return Err(Error::InvalidInput);
            }
            size = size.saturating_add(m.text.len());
            if size > 8 * 1024 * 1024 {
                return Err(Error::Oversize);
            }
            input.push(json!({"role":m.role,"content":m.text}));
        }
        if !active() {
            return Err(Error::Cancelled);
        }
        let mut user = json!({"role":"user"});
        user["content"] = files::content(turn.text, files)?;
        input.push(user);
        let mut request = json!({"model":turn.model,"store":false,"stream":true});
        request["input"] = Value::Array(input);
        let body = request.to_string();
        drop(request);
        if !active() {
            return Err(Error::Cancelled);
        }
        let auth = self.authorization()?;
        if !active() {
            return Err(Error::Cancelled);
        }
        let mut response = Client::checked(
            self.http
                .agent
                .post(format!("{}/responses", self.http.root))
                // The shared body budget applies to the whole response. Use an
                // idle read limit for streaming, keeping the global deadline.
                .config()
                .timeout_recv_body(None)
                .timeout_per_read(Some(Duration::from_secs(120)))
                .build()
                .header("Authorization", auth)
                .header("Accept", "text/event-stream")
                .header("Content-Type", "application/json")
                .send(&body),
            "text/event-stream",
        )?;
        drop(body);
        read_reply(response.as_reader(), |delta| active() && receive(delta))?;
        Ok(turn
            .conversation
            .map(str::to_owned)
            .unwrap_or_else(|| format!("plan-{}", turn.id)))
    }
}
fn read_reply(reader: impl Read, mut receive: impl FnMut(&str) -> bool) -> Result<(), Error> {
    let mut result = Err(Error::Incomplete);
    let mut size = 0usize;
    sse::read(BufReader::new(reader.take(MAX_STREAM)), |_, data| {
        let outcome = (|| {
            let v: Value = serde_json::from_str(data).map_err(|_| Error::InvalidData)?;
            match v["type"].as_str().ok_or(Error::InvalidData)? {
                "response.output_text.delta" | "response.refusal.delta" => {
                    let text = v["delta"].as_str().ok_or(Error::InvalidData)?;
                    size = size.saturating_add(text.len());
                    if size > 4 * 1024 * 1024 {
                        return Err(Error::Oversize);
                    }
                    if !receive(text) {
                        return Err(Error::Cancelled);
                    }
                }
                "response.completed" => {
                    if size == 0 || v["response"]["status"] != "completed" {
                        return Err(Error::Incomplete);
                    }
                    return Ok(false);
                }
                "response.failed" | "error" => {
                    let code = v["response"]["error"]["code"]
                        .as_str()
                        .or_else(|| v["error"]["code"].as_str())
                        .or_else(|| v["code"].as_str());
                    return Err(match code {
                        Some("subscription_sharing_usage_limit_exceeded") => Error::Status(429),
                        Some("subscription_sharing_usage_unavailable") => Error::PlanUnavailable,
                        _ => Error::Remote,
                    });
                }
                "response.incomplete" => return Err(Error::Incomplete),
                _ => {}
            }
            Ok(true)
        })();
        if matches!(outcome, Ok(true)) {
            return Ok(true);
        }
        result = outcome.map(|_| ());
        Ok(false)
    })
    .map_err(|_| Error::Network)?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn production_sign_in_has_independent_parameters() {
        let start = PlanLogin::start(
            "urn:uuid:ad31100b-a572-4e34-a1ad-361cd84dc562",
            None,
            ISSUER,
            API,
        )
        .unwrap();
        let second = PlanLogin::start(
            "urn:uuid:ad31100b-a572-4e34-a1ad-361cd84dc562",
            Some("issued"),
            ISSUER,
            API,
        )
        .unwrap();
        let params = |l: &PlanLogin| {
            l.login
                .start
                .query_pairs()
                .into_owned()
                .collect::<std::collections::HashMap<_, _>>()
        };
        let a = params(&start);
        let b = params(&second);
        assert_eq!(a["client_id"], DYNAMIC);
        assert_eq!(a["agent_name_hint"], "Codex Native");
        assert_eq!(a["resource"], API);
        assert_eq!(a["code_challenge_method"], "S256");
        assert_eq!(b["client_id"], "issued");
        assert!(!b.contains_key("agent_name_hint"));
        for k in ["nonce", "state", "code_challenge"] {
            assert_ne!(a[k], b[k])
        }
        assert!(a["redirect_uri"].starts_with("http://127.0.0.1:"));
        assert!(a["redirect_uri"].ends_with("/auth/callback"));
        assert_eq!(a["ext_agent_host_id"], b["ext_agent_host_id"]);
        assert!(
            PlanLogin::start(
                "urn:uuid:ad31100b-a572-4e34-a1ad-361cd84dc562",
                Some(DYNAMIC),
                ISSUER,
                API
            )
            .is_err()
        );
    }
    #[test]
    fn requires_explicit_plan_permission_and_preserves_rotation() {
        let mut grant = json!({"access_token":"sample","token_type":"Bearer","expires_in":3600,"refresh_token":"one","scope":"openid resource.invoke"});
        assert!(matches!(
            Credentials::parse(&grant, None),
            Err(Error::PlanPermission)
        ));
        grant["scope"] = json!(DIRECT);
        let old = Credentials::parse(&grant, None).unwrap();
        assert!(old.token.is_sensitive());
        grant.as_object_mut().unwrap().remove("scope");
        grant["refresh_token"] = json!("two");
        let next = Credentials::parse(&grant, old.refresh.as_deref()).unwrap();
        assert_eq!(next.refresh.as_deref(), Some("two"));
        grant["scope"] = json!("openid");
        assert!(matches!(
            Credentials::parse(&grant, next.refresh.as_deref()),
            Err(Error::PlanPermission)
        ));
    }
    #[test]
    fn stream_requires_completion_and_keeps_private_events_out() {
        let partial = "data: {\"type\":\"response.reasoning_text.delta\",\"delta\":\"ignore\"}\n\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"Cześć\"}\n\n";
        let complete = format!(
            "{partial}data: {{\"type\":\"response.completed\",\"response\":{{\"status\":\"completed\"}}}}\n\n"
        );
        assert_eq!(
            read_reply(partial.as_bytes(), |_| true),
            Err(Error::Incomplete)
        );
        assert_eq!(
            read_reply(complete.as_bytes(), |_| false),
            Err(Error::Cancelled)
        );
        let mut result = String::new();
        read_reply(complete.as_bytes(), |s| {
            result.push_str(s);
            true
        })
        .unwrap();
        assert_eq!(result, "Cześć");
        let failed = format!("{partial}data: {{\"type\":\"response.failed\"}}\n\n");
        assert_eq!(read_reply(failed.as_bytes(), |_| true), Err(Error::Remote));
        for (event, expected) in [
            (
                json!({"type":"response.failed","response":{"error":{"code":"subscription_sharing_usage_limit_exceeded"}}}),
                Error::Status(429),
            ),
            (
                json!({"type":"error","code":"subscription_sharing_usage_unavailable"}),
                Error::PlanUnavailable,
            ),
        ] {
            let stream = format!("{partial}data: {event}\n\n");
            assert_eq!(read_reply(stream.as_bytes(), |_| true), Err(expected));
        }
    }
}
