//! Page-link extraction: `knot://doc/<uuid>` sentinel links in a markdown
//! source, as the page graph and the public share view read them, and
//! `instance_page_link_targets`, which also reads page addresses written as
//! web addresses (page graph only).

use knot_markdown::links::{
    InstancePageLinks, doc_link_target, doc_link_targets, instance_page_link_targets,
};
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

const BASE: &str = "https://knot.example";

fn link(href: &str) -> String {
    format!("[x]({href})\n\n")
}

fn links_of(hrefs: &[String], base_url: &str) -> InstancePageLinks {
    let markdown: String = hrefs.iter().map(|href| link(href)).collect();
    instance_page_link_targets(&markdown, base_url)
}

#[test]
fn page_addresses_on_any_host_count() {
    let (first_id, second_id, third_id) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let found = links_of(
        &[
            format!("https://knot.example/doc/{first_id}"),
            format!("http://other.example:8080/doc/{second_id}"),
            format!("https://knot.example/doc/{third_id}/permissions?x=1#h"),
        ],
        BASE,
    );
    assert_eq!(found.page_ids, vec![first_id, second_id, third_id]);
    assert!(found.short_codes.is_empty());
}

#[test]
fn host_less_page_addresses_count() {
    let (first_id, second_id, third_id) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let found = links_of(
        &[
            format!("/doc/{first_id}"),
            format!("/doc/{second_id}#part"),
            format!("/doc/{third_id}?tab=1"),
        ],
        BASE,
    );
    assert_eq!(found.page_ids, vec![first_id, second_id, third_id]);
    assert!(found.short_codes.is_empty());
}

#[test]
fn upper_case_ids_count() {
    let first_id = Uuid::new_v4();
    let first_id_upper = first_id.to_string().to_uppercase();
    let found = links_of(
        &[format!("https://knot.example/doc/{first_id_upper}")],
        BASE,
    );
    assert_eq!(found.page_ids, vec![first_id]);
}

#[test]
fn other_paths_and_forms_do_not_count() {
    let first_id = Uuid::new_v4();
    for href in [
        format!("https://knot.example/docs/{first_id}"),
        format!("https://knot.example/x/doc/{first_id}"),
        "https://knot.example/doc/not-a-uuid".to_string(),
        format!("https://knot.example/doc/{}", first_id.simple()),
        format!("doc/{first_id}"),
        format!("//knot.example/doc/{first_id}"),
        format!("ftp://knot.example/doc/{first_id}"),
        format!("knot://doc/{first_id}"),
        "https://knot.example/p/sometoken".to_string(),
    ] {
        assert_eq!(
            links_of(std::slice::from_ref(&href), BASE),
            InstancePageLinks::default(),
            "{href}"
        );
    }
    let found = links_of(&["https://knot.example/doc".to_string()], BASE);
    assert!(found.page_ids.is_empty());
    assert_eq!(found.short_codes, vec!["doc".to_string()]);
}

#[test]
fn addresses_in_code_and_images_do_not_count() {
    let first_id = Uuid::new_v4();
    let address = format!("https://knot.example/doc/{first_id}");
    let markdown = format!("```\n[x]({address})\n```\n\n`[x]({address})`\n\n![img]({address})\n");
    assert_eq!(
        instance_page_link_targets(&markdown, BASE),
        InstancePageLinks::default()
    );
}

#[test]
fn short_codes_come_from_the_base_origin_only() {
    let found = links_of(
        &[
            "https://knot.example/aB3cdE2".to_string(),
            "https://knot.example/aB3cdE2?x#y".to_string(),
            "https://other.example/k3x9Fa7".to_string(),
            "https://knot.example/aB3cdE2/".to_string(),
            "https://knot.example/a/b".to_string(),
            "https://knot.example/AB3CDE2".to_string(),
        ],
        BASE,
    );
    assert!(found.page_ids.is_empty());
    assert_eq!(found.short_codes, vec!["aB3cdE2", "AB3CDE2"]);
}

#[test]
fn short_codes_match_the_base_origin_after_normalising() {
    let found = links_of(
        &["http://knot.example/aB3cdE2".to_string()],
        "HTTP://Knot.Example:80/",
    );
    assert_eq!(found.short_codes, vec!["aB3cdE2"]);
    let found = links_of(
        &["https://KNOT.example:443/k3x9Fa7".to_string()],
        "https://knot.example/",
    );
    assert_eq!(found.short_codes, vec!["k3x9Fa7"]);
}

#[test]
fn no_base_url_means_no_short_codes() {
    let first_id = Uuid::new_v4();
    for base_url in ["", "not a url"] {
        let found = links_of(
            &[
                "https://knot.example/aB3cdE2".to_string(),
                format!("https://knot.example/doc/{first_id}"),
            ],
            base_url,
        );
        assert!(found.short_codes.is_empty(), "{base_url}");
        assert_eq!(found.page_ids, vec![first_id], "{base_url}");
    }
}

#[test]
fn instance_links_dedupe_in_first_appearance_order() {
    let (first_id, second_id) = (Uuid::new_v4(), Uuid::new_v4());
    let found = links_of(
        &[
            format!("/doc/{second_id}"),
            format!("https://x.example/doc/{first_id}"),
            format!("https://knot.example/doc/{second_id}"),
            "https://knot.example/aB3cdE2".to_string(),
            "https://knot.example/aB3cdE2".to_string(),
        ],
        BASE,
    );
    assert_eq!(found.page_ids, vec![second_id, first_id]);
    assert_eq!(found.short_codes, vec!["aB3cdE2"]);
}

/// Version 4 is the bump that makes every instance re-index its pages once,
/// so links written as addresses or short links before the upgrade reach
/// the page graph (spec 2026-12-21-page-graph-followups-design.md, section
/// 3). The sweep test seeds `RENDERER_VERSION - 1`, which stays green if the
/// bump is lost (say, in a rebase onto a main still at 3); this does not.
#[test]
fn renderer_version_is_raised_for_the_address_link_reindex() {
    assert_eq!(knot_markdown::RENDERER_VERSION, 4);
}
