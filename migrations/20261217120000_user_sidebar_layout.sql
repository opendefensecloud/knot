-- user_sidebar_layout
-- Created 2026-12-17
--
-- The sidebar layout a person picked: 'classic' (the sidebar knot always
-- had) or 'tabs' (Pages, Inbox and Tasks as tabs). Stored per user, not per
-- browser, so the choice follows them to every device.
--
-- NULL means "not chosen yet": the web shows the classic sidebar and offers
-- the new one once. No backfill, so everyone gets that offer.
ALTER TABLE users ADD COLUMN sidebar_layout text NULL
    CONSTRAINT users_sidebar_layout_check CHECK (sidebar_layout IN ('classic', 'tabs'));
