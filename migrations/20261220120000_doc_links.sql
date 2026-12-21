-- doc_links
--
-- One row per (source page, target page) link between pages of a workspace,
-- filled by the reindex worker from each page's Markdown. Reads filter out
-- archived pages, so restoring a page brings its links back; purging either
-- page, or deleting the workspace, removes its rows (ON DELETE CASCADE).
--
-- The two documents FKs and the workspaces FK take SHARE ROW EXCLUSIVE.
-- Take them up front in bounded attempts (knot_lock_tables, 20261107120000),
-- which never waits on one table while holding another, so a long
-- transaction on either makes this migration give up instead of queueing
-- every page write behind it.
SET LOCAL lock_timeout = '5s';
SELECT knot_lock_tables('doc_links',
                        ARRAY['documents', 'workspaces']::regclass[],
                        'SHARE ROW EXCLUSIVE');

CREATE TABLE doc_links (
    workspace_id  uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    source_doc_id uuid NOT NULL REFERENCES documents(id)  ON DELETE CASCADE,
    target_doc_id uuid NOT NULL REFERENCES documents(id)  ON DELETE CASCADE,
    PRIMARY KEY (source_doc_id, target_doc_id)
);
CREATE INDEX doc_links_workspace ON doc_links (workspace_id);
-- The documents FK cascade deletes `WHERE target_doc_id = ?` once per purged
-- page; without this, each of those scans the table inside the purge
-- transaction. (The primary key already serves the source side.)
CREATE INDEX doc_links_target ON doc_links (target_doc_id);
