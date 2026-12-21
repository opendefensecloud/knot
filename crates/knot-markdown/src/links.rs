//! Page links in a markdown source: the `knot://doc/<uuid>` sentinel the
//! editor writes for a link to another page.
//!
//! [`instance_page_link_targets`] also reads links to pages of this instance
//! written as web addresses (`https://host/doc/<uuid>`, `/doc/<uuid>`, short
//! links on the instance origin). Those are read only for the page-link index,
//! never for public shares, which keep reading `knot://doc` only. See the
//! page-graph follow-ups spec, section 3.

use std::collections::HashSet;

use pulldown_cmark::{CowStr, Event, Options, Parser, Tag};
use url::{Origin, Url};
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

/// The `dest_url` of each link in the markdown source, in document order.
/// Images and code never yield one: only a link start event does.
fn link_destinations(markdown: &str) -> impl Iterator<Item = CowStr<'_>> {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_TASKLISTS);
    Parser::new_ext(markdown, opts).filter_map(|event| match event {
        Event::Start(Tag::Link { dest_url, .. }) => Some(dest_url),
        _ => None,
    })
}

/// Walk the markdown source for `knot://doc/<uuid>` link targets, deduped,
/// in order of first appearance. Images and code never count: only a link
/// event does.
pub fn doc_link_targets(md: &str) -> Vec<Uuid> {
    let mut out: Vec<Uuid> = Vec::new();
    let mut seen: HashSet<Uuid> = HashSet::new();
    for destination in link_destinations(md) {
        if let Some(id) = doc_link_target(&destination)
            && seen.insert(id)
        {
            out.push(id);
        }
    }
    out
}

/// Links to pages of this instance written as web addresses.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct InstancePageLinks {
    /// Ids from `/doc/<uuid>` addresses on any host or none, deduped, first appearance first.
    pub page_ids: Vec<Uuid>,
    /// The single path segment of each address on the `base_url` origin, exactly as written,
    /// deduped, first appearance first. Candidates only: the caller checks the shape
    /// (`knot_storage::is_short_code`) and looks them up.
    pub short_codes: Vec<String>,
}

/// The page id of a `/doc/<id>` or `/doc/<id>/…` path. Only the hyphenated
/// 36-character form counts.
fn page_id_in_path(path: &str) -> Option<Uuid> {
    let rest = path.strip_prefix("/doc/")?;
    let id_text = rest.split('/').next().unwrap_or(rest);
    if id_text.len() != 36 {
        return None;
    }
    Uuid::parse_str(id_text).ok()
}

/// Walk the markdown source for links to pages of this instance written as
/// web addresses: `http(s)://<any host>/doc/<uuid>` and host-less
/// `/doc/<uuid>` give page ids; `http(s)://<base_url origin>/<segment>` gives
/// a short-code candidate. `knot://doc` links are `doc_link_targets`' business.
///
/// Never used for public shares, which must keep reading `knot://doc` only.
pub fn instance_page_link_targets(markdown: &str, base_url: &str) -> InstancePageLinks {
    let base_origin: Option<Origin> = Url::parse(base_url).ok().map(|url| url.origin());
    let mut found = InstancePageLinks::default();
    let mut seen_ids: HashSet<Uuid> = HashSet::new();
    let mut seen_codes: HashSet<String> = HashSet::new();
    for destination in link_destinations(markdown) {
        if destination.starts_with('/') && !destination.starts_with("//") {
            let path = destination.split(['?', '#']).next().unwrap_or(&destination);
            if let Some(id) = page_id_in_path(path)
                && seen_ids.insert(id)
            {
                found.page_ids.push(id);
            }
            continue;
        }
        let Ok(url) = Url::parse(&destination) else {
            continue;
        };
        if !matches!(url.scheme(), "http" | "https") {
            continue;
        }
        if let Some(id) = page_id_in_path(url.path()) {
            if seen_ids.insert(id) {
                found.page_ids.push(id);
            }
            continue;
        }
        let on_base_origin = base_origin
            .as_ref()
            .is_some_and(|origin| origin.is_tuple() && url.origin() == *origin);
        if on_base_origin
            && let Some(segment) = url.path().strip_prefix('/')
            && !segment.is_empty()
            && !segment.contains('/')
            && seen_codes.insert(segment.to_string())
        {
            found.short_codes.push(segment.to_string());
        }
    }
    found
}
