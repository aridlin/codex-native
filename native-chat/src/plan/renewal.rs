//! Only the explicit, verified plan login can opt into renewable storage.
//! Access tokens, identity tokens and API addresses never come from the host.
use super::{Client, Credentials, DYNAMIC, Error, Plan, PlanLogin, field, id, json_body};
use serde_json::{Value, json};
use std::sync::Mutex;

/// Private storage for one registration on this installation. The host holds
/// its exclusive lease until the last worker releases the transport.
pub trait Storage: Send + Sync {
    fn load(&self) -> Result<String, Error>;
    fn save(&self, record: &str) -> Result<(), Error>;
    fn clear(&self) -> Result<(), Error>;
}

fn unusable(error: &Value) -> bool {
    let code = error["error"]["code"]
        .as_str()
        .or_else(|| error["error"].as_str())
        .or_else(|| error["code"].as_str());
    matches!(
        code,
        Some(
            "invalid_grant"
                | "invalid_refresh_token"
                | "token_expired"
                | "refresh_token_expired"
                | "refresh_token_invalidated"
                | "refresh_token_reused"
        )
    )
}

impl Plan {
    fn persist(&self, credentials: &Credentials) -> Result<(), Error> {
        let Some(store) = &self.storage else {
            return Ok(());
        };
        let refresh = credentials.refresh.as_ref().ok_or(Error::Keyring)?;
        let record = json!({"issuer":self.issuer,"client":self.client_id,"subject":self.subject,"refresh":refresh});
        store.save(&record.to_string())
    }

    /// Called only after a new successful sign-in with explicit opt-in.
    pub fn remember(&mut self, store: Box<dyn Storage>) -> Result<(), Error> {
        self.storage = Some(store);
        let guard = self.session.lock().map_err(|_| Error::Login)?;
        self.persist(guard.as_ref().ok_or(Error::Login)?)
    }

    fn from_saved(
        client: &str,
        store: Box<dyn Storage>,
        check: impl FnOnce(&str) -> Result<(), Error>,
    ) -> Result<(Self, String), Error> {
        if !id(client) || client == DYNAMIC {
            return Err(Error::Login);
        }
        let (issuer, api) = PlanLogin::endpoints()?;
        let data: Value = serde_json::from_str(&store.load()?).map_err(|_| Error::Keyring)?;
        if data["issuer"] != issuer || data["client"] != client {
            return Err(Error::Keyring);
        }
        let subject = field(&data, "subject")?.to_owned();
        check(&subject)?;
        let refresh = field(&data, "refresh")?.to_owned();
        Ok((
            Self {
                http: Client::new(&api)?,
                issuer,
                client_id: client.into(),
                subject,
                storage: Some(store),
                session: Mutex::new(None),
                models: vec![],
            },
            refresh,
        ))
    }

    pub fn resume(
        client: &str,
        store: Box<dyn Storage>,
        check: impl FnOnce(&str) -> Result<(), Error>,
        pending: impl Fn() -> bool,
    ) -> Result<Self, Error> {
        let (mut plan, refresh) = Self::from_saved(client, store, check)?;
        if !pending() {
            return Err(Error::Cancelled);
        }
        let credentials = plan.renew(&refresh)?;
        plan.session = Mutex::new(Some(credentials));
        plan.catalog(pending)
    }

    /// Remove an inactive registration's renewable session without requesting
    /// model access or loading its history.
    pub fn forget(
        client: &str,
        store: Box<dyn Storage>,
        check: impl FnOnce(&str) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let (plan, refresh) = Self::from_saved(client, store, check)?;
        let remote = plan.revoke(&refresh);
        plan.storage.as_ref().ok_or(Error::Keyring)?.clear()?;
        remote
    }

    pub(super) fn renew(&self, refresh: &str) -> Result<Credentials, Error> {
        let mut response = self
            .http
            .agent
            .post(format!("{}/api/accounts/oauth/token", self.issuer))
            .send_form([
                ("grant_type", "refresh_token"),
                ("client_id", self.client_id.as_str()),
                ("refresh_token", refresh),
                ("resource", self.http.root.as_str()),
            ])
            .map_err(|_| Error::Network)?;
        if matches!(response.status().as_u16(), 400 | 401 | 403) {
            let status = response.status().as_u16();
            let error = response
                .body_mut()
                .with_config()
                .limit(64 * 1024)
                .read_to_vec()
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
            if error.as_ref().is_some_and(unusable) {
                if let Some(store) = &self.storage {
                    store.clear()?;
                }
                return Err(Error::Expired);
            }
            return Err(Error::Status(status));
        }
        let data = json_body(Ok(response))?;
        let next = Credentials::parse(&data, Some(refresh))?;
        if next.refresh.as_deref() != Some(refresh)
            && let Err(error) = self.persist(&next)
        {
            // A replacement may already have invalidated the old grant.
            let _ = self.revoke(next.refresh.as_deref().ok_or(Error::Keyring)?);
            if let Some(store) = &self.storage {
                let _ = store.clear();
            }
            return Err(error);
        }
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_confirmed_refresh_failures_end_saved_sessions() {
        assert!(unusable(&json!({"error":"invalid_grant"})));
        assert!(unusable(&json!({"error":{"code":"refresh_token_reused"}})));
        for code in [
            "temporarily_unavailable",
            "invalid_client",
            "server_error",
            "too_many_requests",
        ] {
            assert!(!unusable(&json!({"error":code})));
        }
    }
}
