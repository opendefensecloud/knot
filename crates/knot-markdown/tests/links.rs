//! Page-link extraction: `knot://doc/<uuid>` sentinel links in a markdown
//! source, as the page graph and the public share view read them.

use knot_markdown::links::{doc_link_target, doc_link_targets};
use uuid::Uuid;

#[test]
fn target_accepts_sentinel_with_trailing_parts() {
    let id = Uuid::new_v4();
    for url in [
        format!("knot://doc/{id}"),
        format!("knot://doc/{id}#h"),
        format!("knot://doc/{id}?x=1"),
        format!("knot://doc/{id}/permissions"),
    ] {
        assert_eq!(doc_link_target(&url), Some(id), "{url}");
    }
}

#[test]
fn target_rejects_other_urls() {
    let id = Uuid::new_v4();
    for url in [
        "https://example.com".to_string(),
        "knot://doc/not-a-uuid".to_string(),
        format!("knot://board/{id}.svg"),
        format!("knot://user/{id}"),
    ] {
        assert_eq!(doc_link_target(&url), None, "{url}");
    }
}

#[test]
fn targets_dedupe_in_first_appearance_order() {
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    let md = format!("[a](knot://doc/{b}) [b](knot://doc/{a}) [c](knot://doc/{b})");
    assert_eq!(doc_link_targets(&md), vec![b, a]);
}

#[test]
fn targets_ignore_code_and_images() {
    let a = Uuid::new_v4();
    let md = format!(
        "```\n[x](knot://doc/{a})\n```\n\n`[x](knot://doc/{a})`\n\n![img](knot://doc/{a})\n"
    );
    assert_eq!(doc_link_targets(&md), Vec::<Uuid>::new());
}

#[test]
fn targets_inside_tables_and_lists_count() {
    let c = Uuid::new_v4();
    let md = format!("| h |\n|---|\n| [t](knot://doc/{c}) |\n\n- [ ] [task](knot://doc/{c})\n");
    assert_eq!(doc_link_targets(&md), vec![c]);
}
