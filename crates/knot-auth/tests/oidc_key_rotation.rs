//! An IdP may replace its ID-token signing key at any time (OIDC Core
//! §10.1.1). These tests run `OidcClient` against a local IdP that does so
//! while the client is already running.

use std::sync::{Arc, Mutex};

use axum::{Json, Router, extract::State, routing::get, routing::post};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{Duration, Utc};
use knot_auth::oidc::{OidcClient, OidcError, VerifiedIdentity};
use openidconnect::{
    Audience, EmptyAdditionalClaims, EndUserEmail, IssuerUrl, JsonWebKeyId, Nonce,
    PrivateSigningKey, StandardClaims, SubjectIdentifier,
    core::{
        CoreEdDsaPrivateSigningKey, CoreIdToken, CoreIdTokenClaims, CoreJsonWebKeySet,
        CoreJwsSigningAlgorithm,
    },
};
use serde_json::{Value, json};

const CLIENT_ID: &str = "knot";

/// Key `kid`, with key material derived from `seed`.
fn signing_key(kid: &str, seed: u8) -> CoreEdDsaPrivateSigningKey {
    // Fixed PKCS#8 header of an Ed25519 private key, then the 32-byte seed.
    let mut der = vec![
        0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04,
        0x20,
    ];
    der.extend([seed; 32]);
    let label = "PRIVATE KEY";
    let pem = format!(
        "-----BEGIN {label}-----\n{}\n-----END {label}-----\n",
        STANDARD.encode(der)
    );
    CoreEdDsaPrivateSigningKey::from_ed25519_pem(&pem, Some(JsonWebKeyId::new(kid.into())))
        .expect("signing key")
}

fn old_key() -> CoreEdDsaPrivateSigningKey {
    signing_key("old", 1)
}

fn new_key() -> CoreEdDsaPrivateSigningKey {
    signing_key("new", 2)
}

struct IdpState {
    published: Vec<CoreEdDsaPrivateSigningKey>,
    signs_with: CoreEdDsaPrivateSigningKey,
    nonce: String,
    jwks_requests: usize,
}

struct FakeIdp {
    issuer: String,
    state: Arc<Mutex<IdpState>>,
}

type Shared = State<(String, Arc<Mutex<IdpState>>)>;

async fn discovery(State((issuer, _)): Shared) -> Json<Value> {
    Json(json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/authorize"),
        "token_endpoint": format!("{issuer}/token"),
        "jwks_uri": format!("{issuer}/keys"),
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["EdDSA"],
    }))
}

async fn keys(State((_, state)): Shared) -> Json<CoreJsonWebKeySet> {
    let mut idp = state.lock().unwrap();
    idp.jwks_requests += 1;
    Json(CoreJsonWebKeySet::new(
        idp.published
            .iter()
            .map(|key| key.as_verification_key())
            .collect(),
    ))
}

async fn token(State((issuer, state)): Shared) -> Json<Value> {
    let idp = state.lock().unwrap();
    let claims = CoreIdTokenClaims::new(
        IssuerUrl::new(issuer).unwrap(),
        vec![Audience::new(CLIENT_ID.into())],
        Utc::now() + Duration::minutes(5),
        Utc::now(),
        StandardClaims::new(SubjectIdentifier::new("user-1".into()))
            .set_email(Some(EndUserEmail::new("ada@example.com".into()))),
        EmptyAdditionalClaims {},
    )
    .set_nonce(Some(Nonce::new(idp.nonce.clone())));
    let id_token = CoreIdToken::new(
        claims,
        &idp.signs_with,
        CoreJwsSigningAlgorithm::EdDsa,
        None,
        None,
    )
    .expect("sign id token");
    Json(json!({
        "access_token": "access",
        "token_type": "Bearer",
        "id_token": id_token.to_string(),
    }))
}

impl FakeIdp {
    /// Starts an IdP that publishes and signs with `old_key()`.
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let issuer = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(IdpState {
            published: vec![old_key()],
            signs_with: old_key(),
            nonce: String::new(),
            jwks_requests: 0,
        }));
        let app = Router::new()
            .route("/.well-known/openid-configuration", get(discovery))
            .route("/keys", get(keys))
            .route("/token", post(token))
            .with_state((issuer.clone(), state.clone()));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { issuer, state }
    }

    async fn client(&self) -> OidcClient {
        OidcClient::discover(
            &self.issuer,
            CLIENT_ID,
            "secret",
            "http://knot.test/auth/oidc/callback",
            vec![],
        )
        .await
        .expect("discovery")
    }

    /// Publishes `new_key()` next to the old key and signs with it.
    fn rotate(&self) {
        let mut idp = self.state.lock().unwrap();
        idp.published = vec![old_key(), new_key()];
        idp.signs_with = new_key();
    }

    fn sign_with(&self, key: CoreEdDsaPrivateSigningKey) {
        self.state.lock().unwrap().signs_with = key;
    }

    fn jwks_requests(&self) -> usize {
        self.state.lock().unwrap().jwks_requests
    }

    async fn log_in(&self, client: &OidcClient) -> Result<VerifiedIdentity, OidcError> {
        let flow = client.build_authorize_url();
        self.state.lock().unwrap().nonce = flow.nonce.clone();
        client
            .exchange_code("code", &flow.pkce_verifier, &flow.nonce)
            .await
    }
}

#[tokio::test]
async fn login_works_after_the_idp_rotates_its_signing_key() {
    let idp = FakeIdp::start().await;
    let client = idp.client().await;
    idp.log_in(&client).await.expect("login before rotation");

    idp.rotate();

    let identity = idp.log_in(&client).await.expect("login after rotation");
    assert_eq!(identity.email, "ada@example.com");
}

#[tokio::test]
async fn keys_are_fetched_once_per_rotation_not_once_per_login() {
    let idp = FakeIdp::start().await;
    let client = idp.client().await;
    idp.rotate();

    for _ in 0..3 {
        idp.log_in(&client).await.expect("login after rotation");
    }

    // One at startup, one for the rotation.
    assert_eq!(idp.jwks_requests(), 2);
}

#[tokio::test]
async fn a_token_signed_by_an_unpublished_key_is_rejected_after_one_refresh() {
    let idp = FakeIdp::start().await;
    let client = idp.client().await;
    idp.sign_with(signing_key("unpublished", 3));

    let error = idp.log_in(&client).await.expect_err("must be rejected");

    assert!(
        error.to_string().contains("No matching key found"),
        "the log must name the cause, got: {error}"
    );
    assert_eq!(idp.jwks_requests(), 2);
}

#[tokio::test]
async fn a_bad_signature_under_a_known_key_id_is_rejected_without_a_refresh() {
    let idp = FakeIdp::start().await;
    let client = idp.client().await;
    idp.sign_with(signing_key("old", 9));

    idp.log_in(&client).await.expect_err("must be rejected");

    assert_eq!(idp.jwks_requests(), 1);
}
