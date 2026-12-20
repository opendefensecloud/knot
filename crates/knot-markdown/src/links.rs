//! Page links in a markdown source: the `knot://doc/<uuid>` sentinel the
//! editor writes for a link to another page.

use std::collections::HashSet;

use pulldown_cmark::{Event, Options, Parser, Tag};
use uuid::Uuid;

use crate::DOC_URL_PREFIX;

/// If `url` matches the sentinel `knot://doc/<uuid>`, return the target
/// doc id. Otherwise return `None`.
pub fn doc_link_target(url: &str) -> Option<Uuid> {
    let rest = url.strip_prefix(DOC_URL_PREFIX)?;
    // Strip an optional trailing slash / fragment / query.
    let id_part = rest.split(['?', '#', '/']).next().unwrap_or(rest);
    Uuid::parse_str(id_part).ok()
}

/// Walk the markdown source for `knot://doc/<uuid>` link targets, deduped,
/// in order of first appearance. Images and code never count: only a link
/// event does.
pub fn doc_link_targets(md: &str) -> Vec<Uuid> {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_TASKLISTS);
    let mut out: Vec<Uuid> = Vec::new();
    let mut seen: HashSet<Uuid> = HashSet::new();
    for ev in Parser::new_ext(md, opts) {
        if let Event::Start(Tag::Link { dest_url, .. }) = ev
            && let Some(id) = doc_link_target(&dest_url)
            && seen.insert(id)
        {
            out.push(id);
        }
    }
    out
}
