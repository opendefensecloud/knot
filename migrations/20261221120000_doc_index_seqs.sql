-- doc_index_seqs
--
-- One row per page: the seq (doc_updates.seq) of the newest refresh that
-- wrote the page's derived indexes, doc_links and doc_tasks. Every index
-- write takes the page row FOR KEY SHARE, then upserts this row unless it
-- already holds a later seq, and writes nothing if it does. So a refresh that
-- finishes after a newer one can't bring back links or tasks the newer one
-- removed, and two overlapping writes run one after the other. The refresh
-- sweep re-indexes a page that has no row here, or whose row is older than
-- its cached render.
--
-- Derived data: emptying the table only removes that protection, until the
-- sweep has indexed every page again.
--
-- The documents FK takes SHARE ROW EXCLUSIVE on documents. Take it up front
-- in bounded attempts (knot_lock_tables, 20261107120000), so a long
-- transaction on documents makes this migration give up instead of queueing
-- every page write behind it.
SET LOCAL lock_timeout = '5s';
SELECT knot_lock_tables('doc_index_seqs',
                        ARRAY['documents']::regclass[],
                        'SHARE ROW EXCLUSIVE');

CREATE TABLE doc_index_seqs (
    doc_id         uuid   PRIMARY KEY REFERENCES documents(id) ON DELETE CASCADE,
    indexed_at_seq bigint NOT NULL
);
