//! Users CRUD — local credentials and OIDC linkage.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::{AssertSqlSafe, PgPool};
use thiserror::Error;
use uuid::Uuid;

use crate::workspace_store::WorkspaceRole;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub id: Uuid,
    pub email: String,
    pub display_name: String,
    pub password_hash: Option<String>,
    pub oidc_subject: Option<String>,
    pub oidc_issuer: Option<String>,
    pub created_at: DateTime<Utc>,
    pub kind: UserKind,
    /// `users.sidebar_layout`: `"classic"`, `"tabs"`, or `None` while the
    /// user has not chosen yet.
    pub sidebar_layout: Option<String>,
}

/// `users.kind`. A bot has no password and no OIDC identity (DB CHECK
/// `users_bot_has_no_credentials`), so it can only authenticate with an API
/// key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserKind {
    Human,
    Bot,
}

impl UserKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Human => "human",
            Self::Bot => "bot",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "human" => Some(Self::Human),
            "bot" => Some(Self::Bot),
            _ => None,
        }
    }
}

#[derive(Debug, Error)]
pub enum UserStoreError {
    #[error("sqlx: {0}")]
    Sqlx(#[from] sqlx::Error),
    #[error("email already exists")]
    EmailExists,
    #[error("oidc subject already linked")]
    OidcExists,
    #[error("invalid user kind: {0}")]
    InvalidKind(String),
}

#[async_trait]
pub trait UserStore: Send + Sync + 'static {
    async fn create_local(
        &self,
        email: &str,
        display_name: &str,
        password_hash: &str,
    ) -> Result<User, UserStoreError>;

    async fn create_oidc(
        &self,
        email: &str,
        display_name: &str,
        issuer: &str,
        subject: &str,
    ) -> Result<User, UserStoreError>;

    /// Insert a `kind = 'bot'` user with no password and no OIDC identity.
    async fn create_bot(&self, email: &str, display_name: &str) -> Result<User, UserStoreError>;

    /// [`Self::create_bot`] and its workspace membership, in one transaction:
    /// if the membership is refused no user is left behind holding the email.
    async fn create_bot_member(
        &self,
        workspace_id: Uuid,
        email: &str,
        display_name: &str,
        role: WorkspaceRole,
    ) -> Result<User, UserStoreError>;

    async fn find_by_email(&self, email: &str) -> Result<Option<User>, UserStoreError>;
    async fn find_by_oidc(
        &self,
        issuer: &str,
        subject: &str,
    ) -> Result<Option<User>, UserStoreError>;
    async fn find_by_id(&self, id: Uuid) -> Result<Option<User>, UserStoreError>;
    async fn count(&self) -> Result<i64, UserStoreError>;

    /// The newest release whose notes the user has seen. `None` until it is
    /// first set (users created after the column was added), and for an
    /// unknown user.
    async fn last_seen_version(&self, id: Uuid) -> Result<Option<String>, UserStoreError>;

    /// Compare-and-set: writes `version` only while the stored value is
    /// still `current`, and returns whether it did. The store does not know
    /// how versions order; the caller decides what counts as newer and
    /// re-reads on `false`, so two requests cannot overwrite each other.
    async fn set_last_seen_version(
        &self,
        id: Uuid,
        current: Option<&str>,
        version: &str,
    ) -> Result<bool, UserStoreError>;

    /// Stores the user's sidebar layout and returns whether a row changed
    /// (false for an unknown user). The database CHECK refuses anything but
    /// `"classic"` and `"tabs"`; callers validate first for a clean 400.
    async fn set_sidebar_layout(&self, id: Uuid, layout: &str) -> Result<bool, UserStoreError>;
}

#[derive(Clone)]
pub struct PgUserStore {
    pool: PgPool,
}

impl PgUserStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

type UserRow = (
    Uuid,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    DateTime<Utc>,
    String,
    Option<String>,
);

/// An unexpected `kind` is an error, never a silent `Human`.
fn user_from_row(r: UserRow) -> Result<User, UserStoreError> {
    let kind = UserKind::parse(&r.7).ok_or_else(|| UserStoreError::InvalidKind(r.7.clone()))?;
    Ok(User {
        id: r.0,
        email: r.1,
        display_name: r.2,
        password_hash: r.3,
        oidc_subject: r.4,
        oidc_issuer: r.5,
        created_at: r.6,
        kind,
        sidebar_layout: r.8,
    })
}

const EMAIL_UNIQUE_CONSTRAINT: &str = "users_email_key";
const OIDC_UNIQUE_CONSTRAINT: &str = "users_oidc_issuer_oidc_subject_key";

/// Map a sqlx error to the right `UserStoreError` variant based on which
/// unique constraint was violated. Falls through to `Sqlx` for non-unique
/// errors or any unrecognised constraint name.
fn map_user_violation(e: sqlx::Error) -> UserStoreError {
    if let sqlx::Error::Database(ref db) = e
        && db.is_unique_violation()
    {
        match db.constraint() {
            Some(EMAIL_UNIQUE_CONSTRAINT) => return UserStoreError::EmailExists,
            Some(OIDC_UNIQUE_CONSTRAINT) => return UserStoreError::OidcExists,
            _ => {}
        }
    }
    UserStoreError::Sqlx(e)
}

/// Shared SELECT column list. As with `doc_store::COLS`, this constant is the
/// only value interpolated into the query strings that `AssertSqlSafe` wraps;
/// all caller-supplied values stay `$N` binds.
const SELECT_USER_COLS: &str =
    "id, email::text, display_name, password_hash, oidc_subject, oidc_issuer, created_at, kind, sidebar_layout";

#[async_trait]
impl UserStore for PgUserStore {
    async fn create_local(
        &self,
        email: &str,
        display_name: &str,
        password_hash: &str,
    ) -> Result<User, UserStoreError> {
        let row = sqlx::query_as::<_, UserRow>(AssertSqlSafe(format!(
            "INSERT INTO users (email, display_name, password_hash)
             VALUES ($1, $2, $3)
             RETURNING {SELECT_USER_COLS}"
        )))
        .bind(email)
        .bind(display_name)
        .bind(password_hash)
        .fetch_one(&self.pool)
        .await
        .map_err(map_user_violation)?;
        user_from_row(row)
    }

    async fn create_oidc(
        &self,
        email: &str,
        display_name: &str,
        issuer: &str,
        subject: &str,
    ) -> Result<User, UserStoreError> {
        let row = sqlx::query_as::<_, UserRow>(AssertSqlSafe(format!(
            "INSERT INTO users (email, display_name, oidc_issuer, oidc_subject)
             VALUES ($1, $2, $3, $4)
             RETURNING {SELECT_USER_COLS}"
        )))
        .bind(email)
        .bind(display_name)
        .bind(issuer)
        .bind(subject)
        .fetch_one(&self.pool)
        .await
        .map_err(map_user_violation)?;
        user_from_row(row)
    }

    async fn create_bot(&self, email: &str, display_name: &str) -> Result<User, UserStoreError> {
        let row = sqlx::query_as::<_, UserRow>(AssertSqlSafe(format!(
            "INSERT INTO users (email, display_name, kind)
             VALUES ($1, $2, 'bot')
             RETURNING {SELECT_USER_COLS}"
        )))
        .bind(email)
        .bind(display_name)
        .fetch_one(&self.pool)
        .await
        .map_err(map_user_violation)?;
        user_from_row(row)
    }

    async fn create_bot_member(
        &self,
        workspace_id: Uuid,
        email: &str,
        display_name: &str,
        role: WorkspaceRole,
    ) -> Result<User, UserStoreError> {
        let mut tx = crate::begin(&self.pool).await?;
        let row = sqlx::query_as::<_, UserRow>(AssertSqlSafe(format!(
            "INSERT INTO users (email, display_name, kind)
             VALUES ($1, $2, 'bot')
             RETURNING {SELECT_USER_COLS}"
        )))
        .bind(email)
        .bind(display_name)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_user_violation)?;
        let user = user_from_row(row)?;
        sqlx::query(
            "INSERT INTO workspace_members (workspace_id, user_id, role)
             VALUES ($1, $2, $3)",
        )
        .bind(workspace_id)
        .bind(user.id)
        .bind(role.as_str())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(user)
    }

    async fn find_by_email(&self, email: &str) -> Result<Option<User>, UserStoreError> {
        // Cast the bound parameter to citext so the comparison uses
        // citext (case-insensitive) semantics; binding a Rust &str produces
        // a plain `text` parameter which would do a case-sensitive compare.
        let row = sqlx::query_as::<_, UserRow>(AssertSqlSafe(format!(
            "SELECT {SELECT_USER_COLS} FROM users WHERE email = $1::citext"
        )))
        .bind(email)
        .fetch_optional(&self.pool)
        .await?;
        row.map(user_from_row).transpose()
    }

    async fn find_by_oidc(
        &self,
        issuer: &str,
        subject: &str,
    ) -> Result<Option<User>, UserStoreError> {
        let row = sqlx::query_as::<_, UserRow>(AssertSqlSafe(format!(
            "SELECT {SELECT_USER_COLS} FROM users
             WHERE oidc_issuer = $1 AND oidc_subject = $2"
        )))
        .bind(issuer)
        .bind(subject)
        .fetch_optional(&self.pool)
        .await?;
        row.map(user_from_row).transpose()
    }

    async fn find_by_id(&self, id: Uuid) -> Result<Option<User>, UserStoreError> {
        let row = sqlx::query_as::<_, UserRow>(AssertSqlSafe(format!(
            "SELECT {SELECT_USER_COLS} FROM users WHERE id = $1"
        )))
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        row.map(user_from_row).transpose()
    }

    async fn count(&self) -> Result<i64, UserStoreError> {
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
            .fetch_one(&self.pool)
            .await?;
        Ok(n)
    }

    async fn last_seen_version(&self, id: Uuid) -> Result<Option<String>, UserStoreError> {
        let v: Option<Option<String>> =
            sqlx::query_scalar("SELECT last_seen_version FROM users WHERE id = $1")
                .bind(id)
                .fetch_optional(&self.pool)
                .await?;
        Ok(v.flatten())
    }

    async fn set_last_seen_version(
        &self,
        id: Uuid,
        current: Option<&str>,
        version: &str,
    ) -> Result<bool, UserStoreError> {
        let r = sqlx::query(
            "UPDATE users SET last_seen_version = $3
             WHERE id = $1 AND last_seen_version IS NOT DISTINCT FROM $2",
        )
        .bind(id)
        .bind(current)
        .bind(version)
        .execute(&self.pool)
        .await?;
        Ok(r.rows_affected() == 1)
    }

    async fn set_sidebar_layout(&self, id: Uuid, layout: &str) -> Result<bool, UserStoreError> {
        let r = sqlx::query("UPDATE users SET sidebar_layout = $2 WHERE id = $1")
            .bind(id)
            .bind(layout)
            .execute(&self.pool)
            .await?;
        Ok(r.rows_affected() == 1)
    }
}
