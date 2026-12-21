//! Integration tests for `PgTaskStore`. Uses `knot_test_support::fresh_db`
//! against the dev compose Postgres — never spawns a new container.

use std::time::Duration;

use knot_storage::{
    DocStore, DocTaskInput, IndexSeq, IndexWrite, LinkStore, PgDocStore, PgLinkStore, PgTaskStore,
    PgUserStore, PgWorkspaceStore, TaskStore, TaskWrite, UserStore, WorkspaceRole, WorkspaceStore,
    sort_key_between,
};
use knot_test_support::locks::wait_for_lock_waits;
use sqlx::PgPool;
use uuid::Uuid;

/// The guard seq of a task write in a test that doesn't race refreshes.
const SEQ_ZERO: IndexSeq = IndexSeq::from_update_seq(0);

/// The guard seq of a write, from the `doc_updates.seq` its refresh rendered.
fn seq(update_seq: i64) -> IndexSeq {
    IndexSeq::from_update_seq(update_seq)
}

async fn setup() -> (PgTaskStore, Uuid, Uuid, Uuid) {
    let (_pool, store, ws_id, doc_id, user_id) = setup_with_pool().await;
    (store, ws_id, doc_id, user_id)
}

/// [`setup`] and the pool it runs on: (pool, store, workspace, doc, user).
async fn setup_with_pool() -> (PgPool, PgTaskStore, Uuid, Uuid, Uuid) {
    let pool = knot_test_support::fresh_db().await.pool;
    let ws = PgWorkspaceStore::new(pool.clone())
        .create("default", "W")
        .await
        .unwrap();
    let users = PgUserStore::new(pool.clone());
    let u = users.create_local("a@x.test", "A", "$h$").await.unwrap();
    PgWorkspaceStore::new(pool.clone())
        .add_member(ws.id, u.id, WorkspaceRole::Owner)
        .await
        .unwrap();
    let docs = PgDocStore::new(pool.clone());
    let sk = sort_key_between(None, None);
    let doc = docs.create(ws.id, None, "Doc", &sk, u.id).await.unwrap();
    (pool.clone(), PgTaskStore::new(pool), ws.id, doc.id, u.id)
}

/// An unassigned, open task item.
fn open_task(item_index: i32, text: &str) -> DocTaskInput {
    DocTaskInput {
        item_index,
        text: text.into(),
        ..DocTaskInput::default()
    }
}

/// The doc's task rows as (item index, text), in item order.
async fn task_texts(store: &PgTaskStore, doc_id: Uuid) -> Vec<(i32, String)> {
    let mut texts: Vec<(i32, String)> = store
        .list_for_doc(doc_id)
        .await
        .unwrap()
        .into_iter()
        .map(|task| (task.item_index, task.text))
        .collect();
    texts.sort();
    texts
}

#[tokio::test(flavor = "multi_thread")]
async fn upsert_then_list_returns_rows() {
    let (store, ws_id, doc_id, user_id) = setup().await;
    let items = vec![
        DocTaskInput {
            item_index: 0,
            text: "Buy milk".into(),
            assignee_user_id: Some(user_id),
            checked: false,
            due_at: None,
        },
        DocTaskInput {
            item_index: 1,
            text: "Read book".into(),
            assignee_user_id: Some(user_id),
            checked: true,
            due_at: None,
        },
    ];
    store
        .upsert_for_doc(ws_id, doc_id, &items, TaskWrite::Edit(None), SEQ_ZERO)
        .await
        .unwrap();
    let in_doc = store.list_for_doc(doc_id).await.unwrap();
    assert_eq!(in_doc.len(), 2);
    let mine = store
        .list_for_assignee(ws_id, user_id, true, &[])
        .await
        .unwrap();
    assert_eq!(mine.len(), 2);
    assert!(mine.iter().all(|assigned| assigned.doc_title == "Doc"));
}

#[tokio::test(flavor = "multi_thread")]
async fn list_excludes_completed_by_default() {
    let (store, ws_id, doc_id, user_id) = setup().await;
    let items = vec![
        DocTaskInput {
            item_index: 0,
            text: "Open".into(),
            assignee_user_id: Some(user_id),
            checked: false,
            due_at: None,
        },
        DocTaskInput {
            item_index: 1,
            text: "Done".into(),
            assignee_user_id: Some(user_id),
            checked: true,
            due_at: None,
        },
    ];
    store
        .upsert_for_doc(ws_id, doc_id, &items, TaskWrite::Edit(None), SEQ_ZERO)
        .await
        .unwrap();
    let open_only = store
        .list_for_assignee(ws_id, user_id, false, &[])
        .await
        .unwrap();
    assert_eq!(open_only.len(), 1);
    assert_eq!(open_only[0].task.text, "Open");
}

#[tokio::test(flavor = "multi_thread")]
async fn upsert_replaces_set_dropping_removed_items() {
    let (store, ws_id, doc_id, user_id) = setup().await;
    // First pass: three items.
    let v1 = vec![
        DocTaskInput {
            item_index: 0,
            text: "A".into(),
            assignee_user_id: Some(user_id),
            checked: false,
            due_at: None,
        },
        DocTaskInput {
            item_index: 1,
            text: "B".into(),
            assignee_user_id: Some(user_id),
            checked: false,
            due_at: None,
        },
        DocTaskInput {
            item_index: 2,
            text: "C".into(),
            assignee_user_id: Some(user_id),
            checked: false,
            due_at: None,
        },
    ];
    store
        .upsert_for_doc(ws_id, doc_id, &v1, TaskWrite::Edit(None), SEQ_ZERO)
        .await
        .unwrap();
    assert_eq!(store.list_for_doc(doc_id).await.unwrap().len(), 3);
    // Second pass: only index 0 and 2 remain. Index 1 must be deleted.
    let v2 = vec![
        DocTaskInput {
            item_index: 0,
            text: "A".into(),
            assignee_user_id: Some(user_id),
            checked: false,
            due_at: None,
        },
        DocTaskInput {
            item_index: 2,
            text: "C-renamed".into(),
            assignee_user_id: Some(user_id),
            checked: false,
            due_at: None,
        },
    ];
    store
        .upsert_for_doc(ws_id, doc_id, &v2, TaskWrite::Edit(None), SEQ_ZERO)
        .await
        .unwrap();
    let after = store.list_for_doc(doc_id).await.unwrap();
    assert_eq!(after.len(), 2);
    assert!(after.iter().any(|t| t.item_index == 0));
    assert!(after.iter().any(|t| t.item_index == 2));
    assert!(after.iter().all(|t| t.item_index != 1));
    // C's text reflects the rename.
    let c = after.iter().find(|t| t.item_index == 2).unwrap();
    assert_eq!(c.text, "C-renamed");
}

#[tokio::test(flavor = "multi_thread")]
async fn empty_upsert_clears_all_doc_tasks() {
    let (store, ws_id, doc_id, user_id) = setup().await;
    let v1 = vec![DocTaskInput {
        item_index: 0,
        text: "only".into(),
        assignee_user_id: Some(user_id),
        checked: false,
        due_at: None,
    }];
    store
        .upsert_for_doc(ws_id, doc_id, &v1, TaskWrite::Edit(None), SEQ_ZERO)
        .await
        .unwrap();
    assert_eq!(store.list_for_doc(doc_id).await.unwrap().len(), 1);
    store
        .upsert_for_doc(ws_id, doc_id, &[], TaskWrite::Edit(None), SEQ_ZERO)
        .await
        .unwrap();
    assert_eq!(store.list_for_doc(doc_id).await.unwrap().len(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn checked_transition_stamps_completed_at_and_clears_on_uncheck() {
    let (store, ws_id, doc_id, user_id) = setup().await;
    // Start unchecked.
    store
        .upsert_for_doc(
            ws_id,
            doc_id,
            &[DocTaskInput {
                item_index: 0,
                text: "t".into(),
                assignee_user_id: Some(user_id),
                checked: false,
                due_at: None,
            }],
            TaskWrite::Edit(None),
            SEQ_ZERO,
        )
        .await
        .unwrap();
    assert!(
        store.list_for_doc(doc_id).await.unwrap()[0]
            .completed_at
            .is_none()
    );
    // Flip to checked: completed_at populated.
    store
        .upsert_for_doc(
            ws_id,
            doc_id,
            &[DocTaskInput {
                item_index: 0,
                text: "t".into(),
                assignee_user_id: Some(user_id),
                checked: true,
                due_at: None,
            }],
            TaskWrite::Edit(None),
            SEQ_ZERO,
        )
        .await
        .unwrap();
    assert!(
        store.list_for_doc(doc_id).await.unwrap()[0]
            .completed_at
            .is_some()
    );
    // Flip back: completed_at cleared.
    store
        .upsert_for_doc(
            ws_id,
            doc_id,
            &[DocTaskInput {
                item_index: 0,
                text: "t".into(),
                assignee_user_id: Some(user_id),
                checked: false,
                due_at: None,
            }],
            TaskWrite::Edit(None),
            SEQ_ZERO,
        )
        .await
        .unwrap();
    assert!(
        store.list_for_doc(doc_id).await.unwrap()[0]
            .completed_at
            .is_none()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn unchanged_checked_preserves_completed_at_across_reindex() {
    let (store, ws_id, doc_id, user_id) = setup().await;
    // Land as checked once → completed_at populated.
    store
        .upsert_for_doc(
            ws_id,
            doc_id,
            &[DocTaskInput {
                item_index: 0,
                text: "t".into(),
                assignee_user_id: Some(user_id),
                checked: true,
                due_at: None,
            }],
            TaskWrite::Edit(None),
            SEQ_ZERO,
        )
        .await
        .unwrap();
    let first = store.list_for_doc(doc_id).await.unwrap()[0]
        .completed_at
        .expect("expected completed_at after first check");
    // Re-upsert identical checked=true content; completed_at must not move.
    store
        .upsert_for_doc(
            ws_id,
            doc_id,
            &[DocTaskInput {
                item_index: 0,
                text: "t".into(),
                assignee_user_id: Some(user_id),
                checked: true,
                due_at: None,
            }],
            TaskWrite::Edit(None),
            SEQ_ZERO,
        )
        .await
        .unwrap();
    let second = store.list_for_doc(doc_id).await.unwrap()[0]
        .completed_at
        .expect("expected completed_at preserved across reindex");
    assert_eq!(first, second);
}

#[tokio::test(flavor = "multi_thread")]
async fn list_for_assignee_skips_hidden_docs_and_carries_titles() {
    let pool = knot_test_support::fresh_db().await.pool;
    let workspace = PgWorkspaceStore::new(pool.clone())
        .create("default", "W")
        .await
        .unwrap();
    let assignee = PgUserStore::new(pool.clone())
        .create_local("a@x.test", "A", "$h$")
        .await
        .unwrap();
    PgWorkspaceStore::new(pool.clone())
        .add_member(workspace.id, assignee.id, WorkspaceRole::Editor)
        .await
        .unwrap();
    let docs = PgDocStore::new(pool.clone());
    let first_key = sort_key_between(None, None);
    let visible_doc = docs
        .create(workspace.id, None, "Visible", &first_key, assignee.id)
        .await
        .unwrap();
    let second_key = sort_key_between(Some(&first_key), None);
    let hidden_doc = docs
        .create(workspace.id, None, "Hidden", &second_key, assignee.id)
        .await
        .unwrap();
    let store = PgTaskStore::new(pool);
    for doc_id in [visible_doc.id, hidden_doc.id] {
        store
            .upsert_for_doc(
                workspace.id,
                doc_id,
                &[DocTaskInput {
                    item_index: 0,
                    text: "Do it".into(),
                    assignee_user_id: Some(assignee.id),
                    checked: false,
                    due_at: None,
                }],
                TaskWrite::Edit(None),
                SEQ_ZERO,
            )
            .await
            .unwrap();
    }

    for include_completed in [false, true] {
        let listed = store
            .list_for_assignee(
                workspace.id,
                assignee.id,
                include_completed,
                &[hidden_doc.id],
            )
            .await
            .unwrap();
        let listed: Vec<(Uuid, String)> = listed
            .into_iter()
            .map(|assigned| (assigned.task.doc_id, assigned.doc_title))
            .collect();
        assert_eq!(listed, vec![(visible_doc.id, "Visible".to_string())]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_older_task_write_after_a_newer_one_is_skipped() {
    let (store, ws_id, doc_id, _) = setup().await;
    let newer = store
        .upsert_for_doc(
            ws_id,
            doc_id,
            &[open_task(0, "new")],
            TaskWrite::Edit(None),
            seq(6),
        )
        .await
        .unwrap();
    assert_eq!(newer, IndexWrite::Written);

    let older_items = [open_task(0, "old"), open_task(1, "old two")];
    let older = store
        .upsert_for_doc(ws_id, doc_id, &older_items, TaskWrite::Edit(None), seq(5))
        .await
        .unwrap();
    assert_eq!(older, IndexWrite::Skipped);
    let older_quiet = store
        .sync_for_doc_quiet(ws_id, doc_id, &older_items, seq(5))
        .await
        .unwrap();
    assert_eq!(older_quiet, IndexWrite::Skipped);

    assert_eq!(task_texts(&store, doc_id).await, [(0, "new".to_owned())]);
}

/// A re-render at the same seq (a renderer upgrade) rewrites the tasks.
#[tokio::test(flavor = "multi_thread")]
async fn an_equal_seq_task_write_applies() {
    let (store, ws_id, doc_id, _) = setup().await;
    let first = store
        .upsert_for_doc(
            ws_id,
            doc_id,
            &[open_task(0, "first")],
            TaskWrite::Edit(None),
            seq(6),
        )
        .await
        .unwrap();
    assert_eq!(first, IndexWrite::Written);
    let again = store
        .upsert_for_doc(
            ws_id,
            doc_id,
            &[open_task(0, "again"), open_task(1, "again two")],
            TaskWrite::Edit(None),
            seq(6),
        )
        .await
        .unwrap();
    assert_eq!(again, IndexWrite::Written);
    assert_eq!(
        task_texts(&store, doc_id).await,
        [(0, "again".to_owned()), (1, "again two".to_owned())]
    );
}

/// Two task writes of one page that overlap run one after the other on its
/// guard row, so the table holds exactly the newer set, never a mix.
#[tokio::test(flavor = "multi_thread")]
async fn overlapping_task_writes_leave_exactly_the_newer_set() {
    let (pool, store, ws_id, doc_id, _) = setup_with_pool().await;
    store
        .upsert_for_doc(ws_id, doc_id, &[], TaskWrite::Edit(None), seq(1))
        .await
        .unwrap();

    let mut holder = pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM doc_index_seqs WHERE doc_id = $1 FOR UPDATE")
        .bind(doc_id)
        .execute(&mut *holder)
        .await
        .unwrap();

    let newer_store = PgTaskStore::new(pool.clone());
    let newer = tokio::spawn(async move {
        newer_store
            .upsert_for_doc(
                ws_id,
                doc_id,
                &[open_task(0, "new")],
                TaskWrite::Edit(None),
                seq(6),
            )
            .await
    });
    wait_for_lock_waits(&pool, 1).await;
    let older_store = PgTaskStore::new(pool.clone());
    let older = tokio::spawn(async move {
        older_store
            .sync_for_doc_quiet(
                ws_id,
                doc_id,
                &[open_task(0, "old"), open_task(1, "old two")],
                seq(5),
            )
            .await
    });
    wait_for_lock_waits(&pool, 2).await;
    holder.rollback().await.unwrap();

    let newer = tokio::time::timeout(Duration::from_secs(10), newer)
        .await
        .expect("the newer write hung")
        .unwrap()
        .unwrap();
    let older = tokio::time::timeout(Duration::from_secs(10), older)
        .await
        .expect("the older write hung")
        .unwrap()
        .unwrap();
    assert_eq!(newer, IndexWrite::Written);
    // Which waiter gets the row first is up to Postgres: the older write is
    // skipped when it comes second, and overwritten when it comes first.
    assert!(
        matches!(older, IndexWrite::Written | IndexWrite::Skipped),
        "got {older:?}"
    );
    assert_eq!(task_texts(&store, doc_id).await, [(0, "new".to_owned())]);
}

/// Each index moves only its own guard column: a newer refresh's link write
/// leaves `tasks_seq` where it was, so an older refresh's task write still
/// lands (the newer refresh's task write then replaces it), and the page's
/// tasks stay behind its links until a task write catches up.
#[tokio::test(flavor = "multi_thread")]
async fn an_index_write_moves_only_its_own_guard_column() {
    let (pool, store, ws_id, doc_id, _) = setup_with_pool().await;
    let links = PgLinkStore::new(pool.clone())
        .replace_for_doc(ws_id, doc_id, &[], seq(6))
        .await
        .unwrap();
    assert_eq!(links, IndexWrite::Written);
    let guard = |pool: PgPool| async move {
        sqlx::query_as::<_, (Option<i64>, Option<i64>)>(
            "SELECT links_seq, tasks_seq FROM doc_index_seqs WHERE doc_id = $1",
        )
        .bind(doc_id)
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    assert_eq!(guard(pool.clone()).await, (Some(6), None));

    let older_tasks = store
        .upsert_for_doc(
            ws_id,
            doc_id,
            &[open_task(0, "older")],
            TaskWrite::Edit(None),
            seq(5),
        )
        .await
        .unwrap();
    assert_eq!(older_tasks, IndexWrite::Written);
    assert_eq!(guard(pool.clone()).await, (Some(6), Some(5)));
    assert_eq!(task_texts(&store, doc_id).await, [(0, "older".to_owned())]);
}

/// The links and the tasks of one refresh share the page's guard row: the
/// links write at a seq must not make the same refresh's task write skip.
#[tokio::test(flavor = "multi_thread")]
async fn links_and_tasks_of_one_refresh_both_apply() {
    let (pool, store, ws_id, doc_id, _) = setup_with_pool().await;
    let links = PgLinkStore::new(pool)
        .replace_for_doc(ws_id, doc_id, &[], seq(6))
        .await
        .unwrap();
    assert_eq!(links, IndexWrite::Written);
    let tasks = store
        .upsert_for_doc(
            ws_id,
            doc_id,
            &[open_task(0, "task")],
            TaskWrite::Edit(None),
            seq(6),
        )
        .await
        .unwrap();
    assert_eq!(tasks, IndexWrite::Written);
    assert_eq!(task_texts(&store, doc_id).await, [(0, "task".to_owned())]);
}

/// The tasks of a copied page with no stored update yet are written at
/// `NEW_PAGE` (0), which may come right after the empty page's own refresh
/// at 0 wrote its links: they still land. Once a refresh of a later seq has
/// written, they don't.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_page_write_applies_until_a_refresh_writes() {
    let (pool, store, ws_id, doc_id, _) = setup_with_pool().await;
    let empty_page_links = PgLinkStore::new(pool)
        .replace_for_doc(ws_id, doc_id, &[], SEQ_ZERO)
        .await
        .unwrap();
    assert_eq!(empty_page_links, IndexWrite::Written);

    let copied = store
        .upsert_for_doc(
            ws_id,
            doc_id,
            &[open_task(0, "copied")],
            TaskWrite::Copy,
            IndexSeq::NEW_PAGE,
        )
        .await
        .unwrap();
    assert_eq!(copied, IndexWrite::Written);
    assert_eq!(task_texts(&store, doc_id).await, [(0, "copied".to_owned())]);

    let refreshed = store
        .upsert_for_doc(
            ws_id,
            doc_id,
            &[open_task(0, "edited")],
            TaskWrite::Edit(None),
            seq(3),
        )
        .await
        .unwrap();
    assert_eq!(refreshed, IndexWrite::Written);

    let late_copy = store
        .upsert_for_doc(
            ws_id,
            doc_id,
            &[open_task(0, "copied")],
            TaskWrite::Copy,
            IndexSeq::NEW_PAGE,
        )
        .await
        .unwrap();
    assert_eq!(late_copy, IndexWrite::Skipped);
    assert_eq!(task_texts(&store, doc_id).await, [(0, "edited".to_owned())]);
}

/// A task write for a page that was purged before it ran, the edit's and the
/// sweep's alike, reports the page gone instead of failing, and writes
/// nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_task_write_for_a_deleted_page_reports_it_gone() {
    let (pool, store, ws_id, doc_id, user_id) = setup_with_pool().await;
    sqlx::query("DELETE FROM documents WHERE id = $1")
        .bind(doc_id)
        .execute(&pool)
        .await
        .unwrap();
    let assigned = DocTaskInput {
        assignee_user_id: Some(user_id),
        ..open_task(0, "ship it")
    };

    let edited = store
        .upsert_for_doc(
            ws_id,
            doc_id,
            std::slice::from_ref(&assigned),
            TaskWrite::Edit(None),
            seq(1),
        )
        .await
        .unwrap();
    let swept = store
        .sync_for_doc_quiet(ws_id, doc_id, &[assigned], seq(1))
        .await
        .unwrap();

    assert_eq!(edited, IndexWrite::PageGone);
    assert_eq!(swept, IndexWrite::PageGone);
    let task_rows: i64 = sqlx::query_scalar("SELECT count(*) FROM doc_tasks WHERE doc_id = $1")
        .bind(doc_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(task_rows, 0);
    let guard_rows: i64 =
        sqlx::query_scalar("SELECT count(*) FROM doc_index_seqs WHERE doc_id = $1")
            .bind(doc_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(guard_rows, 0);
    let notified: i64 = sqlx::query_scalar("SELECT count(*) FROM notifications WHERE user_id = $1")
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(notified, 0);
}
