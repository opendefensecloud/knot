//! Storage layer for knot — Postgres pool + storage traits.

pub mod api_key_store;
pub mod audit;
pub mod blobs;
pub mod boards;
pub mod comments;
pub mod contributors;
pub mod doc_store;
pub mod duplicate;
pub mod favorites;
pub mod grant_store;
pub mod index_seq;
pub mod invalidations;
pub mod lexorank;
pub mod links;
pub mod markdown_cache;
pub mod move_to_subpage;
pub mod notifications;
pub mod placement;
pub mod pool;
pub mod quota;
pub mod search;
pub mod session_store;
pub mod share_tokens;
pub mod short_links;
pub mod snapshot_store;
pub mod suggestions;
pub mod tasks;
#[doc(hidden)]
pub mod testing;
pub mod updates_store;
pub mod user_store;
pub mod workspace_store;

pub use api_key_store::{
    ApiKey, ApiKeyStore, ApiKeyStoreError, NewApiKey, PgApiKeyStore, Scope, ScopeError, Scopes,
};
pub use blobs::{BlobMeta, BlobMetadata, BlobStore, BlobStoreError, PgBytesStore, S3Store};
pub use boards::{Board, BoardStore, BoardStoreError, PgBoardStore};
pub use comments::{Comment, CommentStore, CommentStoreError, PgCommentStore, Reaction};
pub use contributors::{
    Contributor, ContributorStore, ContributorStoreError, DocByline, PersonRef, PgContributorStore,
};
pub use doc_store::{ArchivedRoot, DocStore, DocStoreError, Document, PgDocStore, SubtreeRow};
pub use favorites::{
    AddOutcome, FAVORITES_LIMIT, Favorite, FavoriteStore, FavoriteStoreError, PgFavoriteStore,
};
pub use grant_store::{ChainNode, Grant, GrantStore, GrantStoreError, PgGrantStore};
pub use index_seq::{IndexKind, IndexSeq, IndexWrite};
pub use links::{LinkStore, LinkStoreError, PgLinkStore};
pub use markdown_cache::{
    MarkdownCacheEntry, MarkdownCacheError, MarkdownCacheStore, PgMarkdownCache,
    STALE_RENDERER_VERSION,
};
pub use notifications::{
    NewNotification, Notification, NotificationKind, NotificationStore, NotificationStoreError,
    PgNotificationStore,
};
pub use placement::Placement;
pub use pool::{Pool, PoolError, begin, connect};
pub use search::{PgSearchStore, SearchHit, SearchStore, SearchStoreError};
pub use session_store::{PgSessionStore, Session, SessionStore, SessionStoreError};
pub use share_tokens::{PgShareTokenStore, ShareStoreError, ShareToken, ShareTokenStore};
pub use short_links::{
    PgShortLinkStore, SHORT_CODE_LEN, ShortLink, ShortLinkStore, ShortLinkStoreError,
    is_short_code, new_short_code,
};
pub use snapshot_store::{
    DocSnapshot, PgSnapshotStore, SnapshotMeta, SnapshotStamp, SnapshotStore, SnapshotStoreError,
    ThinPolicy,
};
pub use suggestions::{
    NewSuggestion, PgSuggestionStore, Suggestion, SuggestionKind, SuggestionReply,
    SuggestionStatus, SuggestionStore, SuggestionStoreError,
};
pub use tasks::{
    AssignedTask, DocTask, DocTaskInput, PgTaskStore, TaskStore, TaskStoreError, TaskWrite,
};
pub use updates_store::{
    APPEND_STATEMENT_TIMEOUT, DocUpdate, HistoryHead, NewUpdate, Persisted, PgUpdatesStore,
    RowsAfter, UnknownUpdateSource, UpdateSource, UpdatesStore, UpdatesStoreError, append_in_tx,
    rows_in_range,
};
pub use user_store::{PgUserStore, User, UserStore, UserStoreError};
pub use workspace_store::{
    Member, PgWorkspaceStore, Workspace, WorkspaceRole, WorkspaceStore, WorkspaceStoreError,
};

/// A sort key between two neighbours (`None`: an open end).
///
/// # Panics
///
/// When a neighbour is not a valid key, or `a >= b`. `lexorank::between`
/// returns those cases as a `KeyError` instead.
pub fn sort_key_between(a: Option<&str>, b: Option<&str>) -> String {
    lexorank::between(a, b).expect("valid sort keys")
}
