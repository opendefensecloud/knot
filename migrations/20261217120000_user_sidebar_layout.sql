-- user_sidebar_layout
-- Created 2026-12-17
--
-- The sidebar layout a person picked: 'classic' (the sidebar knot always
-- had) or 'tabs' (Pages, Inbox and Tasks as tabs). Stored per user, not per
-- browser, so the choice follows them to every device.
--
-- NULL means "not chosen yet": the web shows the classic sidebar and offers
-- the new one once. No backfill, so everyone gets that offer.
--
-- Adding a column needs ACCESS EXCLUSIVE on users, which stops every sign-in
-- and every edit save (doc_updates' foreign key reads users) until COMMIT.
-- knot_lock_tables (20261107120000) takes the lock in bounded attempts and
-- gives up after 45 s, so a long transaction on users makes this migration
-- fail and retry instead of queueing everyone behind it. No DEFAULT, so
-- nothing is rewritten; the CHECK reads the small users table once.
SET LOCAL lock_timeout = '5s';
SELECT knot_lock_tables('20261217120000_user_sidebar_layout', ARRAY['users']::regclass[], 'ACCESS EXCLUSIVE');

ALTER TABLE users ADD COLUMN sidebar_layout text NULL
    CONSTRAINT users_sidebar_layout_check CHECK (sidebar_layout IN ('classic', 'tabs'));
