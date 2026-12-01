//! The gated akeyless client: typed verbs over the generated SDK, each carrying
//! its borrowed-ground [`Effect`] in its *signature*.
//!
//! The rule is the same one curupira-sites enforces on a web console, applied to
//! an API: an **Observe** verb (`authenticate`, `list_*`) is free to call; a
//! **Mutate** verb (`create_api_key_auth_method`) takes an [`Authorization`] by
//! value, so a state-changing call cannot be written without an operator grant at
//! the call site. akeyless is our own tenant, but "our own" is exactly where an
//! un-gated create is easiest to do by accident, so the type carries the rule.

use akeyless_api::apis::configuration::Configuration;
use akeyless_api::apis::v2_api;
use akeyless_api::models;
use curupira_sites::{Authorization, Effect};

use crate::error::{AkeylessError, Result};

/// A client bound to one akeyless API endpoint.
///
/// Holds no credential — a credential lives only inside a [`Session`], which is
/// obtained by [`AkeylessClient::authenticate`] and never logged.
pub struct AkeylessClient {
    config: Configuration,
}

pub const OBSERVE_EXACT: &[&str] = &["auth", "vault-address", "hmac", "reverse-rbac", "alias-details"];

pub const OBSERVE_PREFIXES: &[&str] = &[
    "list-", "get-", "describe-", "validate-", "verify-", "calc-password", "encrypt", "decrypt",
    "sign-", "tokenize", "detokenize", "user-event-last-status", "gateway-get-", "gateway-list-",
    "kmip-get-", "kmip-list-", "uid-list-",
];

pub const OBSERVE_SUFFIXES: &[&str] = &["-get", "-list", "-get-value", "-get-details", "-status"];

#[must_use]
pub fn op_effect(op: &str) -> Effect {
    let observe = OBSERVE_EXACT.contains(&op)
        || OBSERVE_PREFIXES.iter().any(|p| op.starts_with(p))
        || OBSERVE_SUFFIXES.iter().any(|s| op.ends_with(s));
    if observe { Effect::Observe } else { Effect::Mutate }
}

#[derive(Debug, Clone)]
pub struct CallOutcome {
    pub status: u16,
    pub body: serde_json::Value,
    pub latency_ms: u64,
}

impl CallOutcome {
    #[must_use]
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// An authenticated session: a short-lived token plus its expiry, if akeyless
/// returned one. The token is a bearer secret — `Debug` is deliberately NOT
/// derived so it cannot be printed into a log by reflex.
pub struct Session {
    token: String,
    /// akeyless's stated expiry, passed through verbatim for the caller to honor.
    pub expiration: Option<String>,
}

impl Session {
    /// The bearer token, exposed only to code that must place it in a request
    /// body. Callers must not log it.
    #[must_use]
    pub fn token(&self) -> &str {
        &self.token
    }
}

/// The identity created by [`AkeylessClient::create_api_key_auth_method`] — the
/// autonomous "account". `access_key` is a secret; print it once to hand it to
/// the operator, then materialize it through cofre, never a log.
pub struct NewIdentity {
    /// The auth-method name in akeyless.
    pub name: String,
    /// The access id (an identifier, not a secret).
    pub access_id: Option<String>,
    /// The access key (a SECRET — treat like a password).
    pub access_key: Option<String>,
}

/// Turn an SDK error into an [`AkeylessError::Api`] that KEEPS the response body.
///
/// The generated SDK's `Display` renders a `ResponseError` as only
/// `status code 400` and throws the body away — but akeyless puts the actual
/// reason ("authentication failure...", "access-id not found") in the body. An
/// error that says only "400" is a kotae violation: it names the status, not
/// what happened. This keeps the body so a caller can act on the real message.
fn describe<T>(op: &'static str, e: akeyless_api::apis::Error<T>) -> AkeylessError {
    use akeyless_api::apis::Error;
    let detail = match e {
        Error::ResponseError(r) => format!("status {} — {}", r.status, r.content),
        other => other.to_string(),
    };
    AkeylessError::Api { op, detail }
}

/// How to authenticate — one variant per akeyless `access_type` we support.
///
/// This is an enum rather than a struct of options so the illegal combinations
/// have no representation: you cannot hand akeyless an access-key AND an
/// admin-password, nor omit both, because neither state can be constructed.
/// Adding a further `access_type` (certificate, universal id) is a new variant
/// plus one `match` arm — the compiler names every site that must handle it.
///
/// `Debug` is deliberately NOT derived: both variants carry a secret, and a
/// derived `Debug` is how a credential reaches a log by reflex.
pub enum Credential {
    /// `access_type: "access_key"` — a `p-*` access id plus its access key.
    /// The programmatic identity an API key produces.
    AccessKey {
        /// The access id. An identifier, not a secret.
        access_id: String,
        /// The access key. A secret.
        access_key: String,
    },
    /// `access_type: "password"` — an account email plus password.
    ///
    /// The credential shape a deployment issues to a human admin. Some
    /// deployments issue ONLY this, so without the variant such an endpoint is
    /// unreachable: `access_key` alone cannot authenticate there. Added for
    /// exactly that case.
    Password {
        /// The account email. An identifier, not a secret.
        admin_email: String,
        /// The account password. A secret.
        admin_password: String,
    },
}

impl Credential {
    /// The non-secret half, safe to print — an access id or an email. Use this
    /// for any operator-facing message; there is deliberately no accessor that
    /// returns the secret half.
    #[must_use]
    pub fn principal(&self) -> &str {
        match self {
            Self::AccessKey { access_id, .. } => access_id,
            Self::Password { admin_email, .. } => admin_email,
        }
    }

    /// The akeyless `access_type` wire value this credential authenticates as.
    #[must_use]
    pub fn access_type(&self) -> &'static str {
        match self {
            Self::AccessKey { .. } => "access_key",
            Self::Password { .. } => "password",
        }
    }
}

impl AkeylessClient {
    /// Bind to an akeyless API endpoint, e.g.
    /// `https://api.akeyless.example`.
    #[must_use]
    pub fn new(base_url: &str) -> Self {
        let mut config = Configuration::new();
        config.base_path = base_url.trim_end_matches('/').to_string();
        if let Ok(client) = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(45))
            .build()
        {
            config.client = client;
        }
        Self { config }
    }

    pub async fn call(
        &self,
        session: Option<&Session>,
        op: &str,
        mut body: serde_json::Value,
        auth: Option<&Authorization>,
    ) -> Result<CallOutcome> {
        if op_effect(op) == Effect::Mutate && auth.is_none() {
            return Err(AkeylessError::Ungated { op: op.to_string() });
        }
        if let (Some(s), serde_json::Value::Object(map)) = (session, &mut body) {
            map.entry("token").or_insert_with(|| serde_json::Value::String(s.token.clone()));
        }
        let url = format!("{}/{}", self.config.base_path, op.trim_start_matches('/'));
        let started = std::time::Instant::now();
        let resp = self
            .config
            .client
            .post(&url)
            .json(&body)
            .send()
            .await
            .map_err(|e| AkeylessError::Transport { op: op.to_string(), detail: e.without_url().to_string() })?;
        let status = resp.status().as_u16();
        let text = resp
            .text()
            .await
            .map_err(|e| AkeylessError::Transport { op: op.to_string(), detail: e.without_url().to_string() })?;
        let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let body = serde_json::from_str(&text).unwrap_or(serde_json::Value::String(text));
        Ok(CallOutcome { status, body, latency_ms })
    }

    /// The effect of each verb, for display/audit — mirrors the fn set below so a
    /// reader can see the gate without reading each body.
    #[must_use]
    pub fn effect_of(verb: &str) -> Option<Effect> {
        match verb {
            "authenticate" | "list-auth-methods" | "list-items" => Some(Effect::Observe),
            "create-api-key" => Some(Effect::Mutate),
            _ => None,
        }
    }

    /// **Observe.** Authenticate with an access-id + access-key and return a
    /// [`Session`]. This reads your own identity; it changes nothing.
    ///
    /// # Errors
    /// [`AkeylessError::Api`] on transport/auth failure, [`AkeylessError::NoToken`]
    /// if akeyless answers without a token.
    pub async fn authenticate(&self, access_id: &str, access_key: &str) -> Result<Session> {
        self.authenticate_with(&Credential::AccessKey {
            access_id: access_id.to_string(),
            access_key: access_key.to_string(),
        })
        .await
    }

    /// **Observe.** Authenticate with any supported [`Credential`] and return a
    /// [`Session`]. This reads your own identity; it changes nothing.
    ///
    /// This is the ONE place an akeyless `Auth` body is constructed — a new
    /// `access_type` is a new [`Credential`] variant plus one arm here, never a
    /// second copy of this function. [`AkeylessClient::authenticate`] is a thin
    /// delegate over it.
    ///
    /// # Errors
    /// [`AkeylessError::Api`] on transport/auth failure, [`AkeylessError::NoToken`]
    /// if akeyless answers 200 without a token.
    pub async fn authenticate_with(&self, credential: &Credential) -> Result<Session> {
        let mut body = models::Auth::new();
        body.access_type = Some(credential.access_type().to_string());
        match credential {
            Credential::AccessKey { access_id, access_key } => {
                body.access_id = Some(access_id.clone());
                body.access_key = Some(access_key.clone());
            }
            Credential::Password { admin_email, admin_password } => {
                body.admin_email = Some(admin_email.clone());
                body.admin_password = Some(admin_password.clone());
            }
        }
        let out = v2_api::auth(&self.config, body)
            .await
            .map_err(|e| describe("auth", e))?;
        match out.token {
            Some(token) if !token.is_empty() => Ok(Session { token, expiration: out.expiration }),
            _ => Err(AkeylessError::NoToken),
        }
    }

    /// **Observe.** List the tenant's auth methods.
    ///
    /// # Errors
    /// [`AkeylessError::Api`] on failure.
    pub async fn list_auth_methods(&self, session: &Session) -> Result<models::ListAuthMethodsOutput> {
        let mut body = models::AuthMethodList::new();
        body.token = Some(session.token.clone());
        v2_api::auth_method_list(&self.config, body)
            .await
            .map_err(|e| describe("auth_method_list", e))
    }

    /// **Observe.** List the tenant's items (secrets, keys, targets) by path.
    ///
    /// # Errors
    /// [`AkeylessError::Api`] on failure.
    pub async fn list_items(&self, session: &Session) -> Result<models::ListItemsInPathOutput> {
        let mut body = models::ListItems::new();
        body.token = Some(session.token.clone());
        v2_api::list_items(&self.config, body)
            .await
            .map_err(|e| describe("list_items", e))
    }

    /// **Mutate.** Create an API-key auth method — the autonomous "account".
    ///
    /// The [`Authorization`] is required *by signature*: this call cannot be
    /// written without an operator grant recorded at the call site. akeyless is
    /// our tenant, but a create is still a mutation, so the gate holds here
    /// exactly as it does for a console button.
    ///
    /// # Errors
    /// [`AkeylessError::Api`] on failure.
    pub async fn create_api_key_auth_method(
        &self,
        session: &Session,
        name: &str,
        _auth: &Authorization,
    ) -> Result<NewIdentity> {
        let mut body = models::AuthMethodCreateApiKey::new(name.to_string());
        body.token = Some(session.token.clone());
        let out = v2_api::auth_method_create_api_key(&self.config, body)
            .await
            .map_err(|e| describe("auth_method_create_api_key", e))?;
        Ok(NewIdentity { name: name.to_string(), access_id: out.access_id, access_key: out.access_key })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `principal()` returns the NON-secret half for both variants, and there is
    /// deliberately no accessor for the secret half — the type is what keeps a
    /// credential out of an operator-facing string.
    #[test]
    fn principal_is_the_non_secret_half_for_both_variants() {
        let ak = Credential::AccessKey {
            access_id: "p-abc123".into(),
            access_key: "SECRET-must-not-appear".into(),
        };
        assert_eq!(ak.principal(), "p-abc123");
        assert_eq!(ak.access_type(), "access_key");

        let pw = Credential::Password {
            admin_email: "admin@example.com".into(),
            admin_password: "SECRET-must-not-appear".into(),
        };
        assert_eq!(pw.principal(), "admin@example.com");
        assert_eq!(pw.access_type(), "password");

        // The secret never leaks through the one operator-facing accessor.
        for c in [&ak, &pw] {
            assert!(
                !c.principal().contains("SECRET"),
                "principal() must never expose the secret half"
            );
        }
    }

    /// The two wire values must stay distinct and exact — akeyless dispatches on
    /// `access_type`, so a typo here authenticates as the wrong scheme (or not at
    /// all) with no local error.
    #[test]
    fn access_type_wire_values_are_exact_and_distinct() {
        let ak = Credential::AccessKey { access_id: "p".into(), access_key: "k".into() };
        let pw = Credential::Password { admin_email: "e".into(), admin_password: "p".into() };
        assert_eq!(ak.access_type(), "access_key");
        assert_eq!(pw.access_type(), "password");
        assert_ne!(ak.access_type(), pw.access_type());
    }

    #[test]
    fn effect_classification_matches_the_verb_set() {
        // The observe verbs are free; the create verb is the only mutation.
        assert_eq!(AkeylessClient::effect_of("authenticate"), Some(Effect::Observe));
        assert_eq!(AkeylessClient::effect_of("list-auth-methods"), Some(Effect::Observe));
        assert_eq!(AkeylessClient::effect_of("list-items"), Some(Effect::Observe));
        assert_eq!(AkeylessClient::effect_of("create-api-key"), Some(Effect::Mutate));
        assert_eq!(AkeylessClient::effect_of("nonsense"), None);
    }

    #[test]
    fn base_url_trailing_slash_is_normalized() {
        // A trailing slash on the base path double-slashes every request path,
        // which some gateways 404 — normalize it once at construction.
        let c = AkeylessClient::new("https://api-akeyless.example/");
        assert_eq!(c.config.base_path, "https://api-akeyless.example");
    }

    #[test]
    fn a_grant_is_required_by_type_to_name_a_mutation() {
        // This does not call the network; it proves the Authorization the mutating
        // verb demands is constructed from the operator's own words and carries
        // them, so an audit reads the authority rather than inferring it.
        let auth = Authorization::grant("akeyless.create-api-key:svc", "operator: create the svc account");
        assert_eq!(auth.granted_for(), "akeyless.create-api-key:svc");
    }
}
