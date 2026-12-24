//! Every tool on a temp graph, through the same read/write wrappers the server uses.

use chrono::NaiveDate;
use synapse_core::{Graph, NewPage, Placement};
use synapse_mcp::params::*;
use synapse_mcp::tools::{self, ToolResult};
use synapse_mcp::{read_job, write_job};

fn day(s: &str) -> NaiveDate {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
}

/// 2026-03-10 is "today". Journals on 03-08 and 03-10; a typed+tagged book in hub "Reading".
fn fixture() -> (tempfile::TempDir, Graph) {
    let dir = tempfile::tempdir().unwrap();
    let g = Graph::open(dir.path()).unwrap();
    let noon = |d: &str| {
        day(d)
            .and_hms_opt(12, 0, 0)
            .unwrap()
            .and_local_timezone(chrono::Local)
            .unwrap()
            .timestamp_millis()
    };
    g.set_now(Some(noon("2026-03-08")));
    let j1 = g.journal(day("2026-03-08")).unwrap();
    let b = g
        .insert_block(
            j1.id,
            Placement::LastChildOf(None),
            "Started reading [[Dune]] by Frank Herbert",
        )
        .unwrap();
    g.insert_block(
        j1.id,
        Placement::LastChildOf(Some(b.id)),
        "the canción of spice",
    )
    .unwrap();
    let hub = g.create_hub("Reading", "Books and articles").unwrap();
    let dune = g.page_by_title("Dune").unwrap().unwrap();
    g.set_page_type(dune.id, Some("Book")).unwrap();
    g.set_page_tags(dune.id, vec!["scifi".into()]).unwrap();
    g.add_to_hub(dune.id, hub.id).unwrap();
    g.insert_block(
        dune.id,
        Placement::LastChildOf(None),
        "Arrakis is a desert planet",
    )
    .unwrap();
    g.set_now(Some(noon("2026-03-10")));
    let j2 = g.journal(day("2026-03-10")).unwrap();
    g.insert_block(
        j2.id,
        Placement::LastChildOf(None),
        "Talked about Dune and [[Gardening]] with Ana",
    )
    .unwrap();
    (dir, g)
}

fn read(g: &Graph, f: impl Fn(&Graph) -> ToolResult + Send + Sync + 'static) -> String {
    read_job(f)(g).unwrap_or_else(|e| panic!("tool failed: {e}"))
}

fn read_err(g: &Graph, f: impl Fn(&Graph) -> ToolResult + Send + Sync + 'static) -> String {
    read_job(f)(g).expect_err("expected an error").message
}

fn write(g: &Graph, f: impl Fn(&Graph) -> ToolResult + Send + Sync + 'static) -> ToolResult {
    write_job(f)(g)
}

#[test]
fn search_finds_blocks_and_titles_with_filters() {
    let (_d, g) = fixture();
    let out = read(&g, |g| {
        tools::search(
            g,
            &SearchParams {
                query: "dune".into(),
                ..Default::default()
            },
        )
    });
    assert!(out.starts_with("3 results"), "{out}");
    assert!(
        out.lines().nth(1).unwrap().contains("[[Dune]] (page"),
        "{out}"
    );
    assert!(out.contains("[[2026-03-08]] (("), "{out}");
    // Accent-insensitive, journals only, date filter.
    let out = read(&g, |g| {
        tools::search(
            g,
            &SearchParams {
                query: "cancion".into(),
                journals: Some("only".into()),
                from: Some("2026-03-08".into()),
                to: Some("2026-03-08".into()),
                ..Default::default()
            },
        )
    });
    assert!(out.contains("canción of spice"), "{out}");
    // Tag filter keeps only the tagged page's content.
    let out = read(&g, |g| {
        tools::search(
            g,
            &SearchParams {
                query: "arrakis".into(),
                tag: Some("scifi".into()),
                ..Default::default()
            },
        )
    });
    assert!(out.starts_with("1 results"), "{out}");
    let out = read(&g, |g| {
        tools::search(
            g,
            &SearchParams {
                query: "dune".into(),
                limit: Some(1),
                ..Default::default()
            },
        )
    });
    assert!(out.contains("next cursor: 1"), "{out}");
    assert!(read_err(&g, |g| tools::search(g, &SearchParams::default())).contains("empty"));
}

#[test]
fn get_page_renders_header_and_outline() {
    let (_d, g) = fixture();
    let out = read(&g, |g| {
        tools::get_page(
            g,
            &GetPageParams {
                page: "dune".into(),
                ..Default::default()
            },
        )
    });
    assert!(out.starts_with("# Dune\n"), "{out}");
    assert!(out.contains("- type: Book"), "{out}");
    assert!(out.contains("- tags: scifi"), "{out}");
    assert!(out.contains("- hub: Reading"), "{out}");
    assert!(out.contains("born in [[2026-03-08]]"), "{out}");
    assert!(out.contains("- Arrakis is a desert planet (("), "{out}");
    // Journal by date, subtree and depth, no ids.
    let out = read(&g, |g| {
        tools::get_page(
            g,
            &GetPageParams {
                page: "2026-03-08".into(),
                max_depth: Some(0),
                ids: Some(false),
                ..Default::default()
            },
        )
    });
    assert!(
        out.contains("- Started reading [[Dune]] by Frank Herbert\n"),
        "{out}"
    );
    assert!(!out.contains("spice"), "{out}");
    // Hub lists members.
    let out = read(&g, |g| {
        tools::get_page(
            g,
            &GetPageParams {
                page: "Reading".into(),
                ..Default::default()
            },
        )
    });
    assert!(out.contains("## Members (1)\n- [[Dune]]"), "{out}");
    let e = read_err(&g, |g| {
        tools::get_page(
            g,
            &GetPageParams {
                page: "Dun".into(),
                ..Default::default()
            },
        )
    });
    assert!(e.contains("did you mean: [[Dune]]"), "{e}");
}

#[test]
fn get_journal_day_and_range_never_create() {
    let (_d, g) = fixture();
    let seq = g.last_seq().unwrap();
    let out = read(&g, |g| {
        tools::get_journal(
            g,
            &GetJournalParams {
                date: Some("today".into()),
                ..Default::default()
            },
        )
    });
    assert!(out.starts_with("# 2026-03-10\n- Talked about"), "{out}");
    let out = read(&g, |g| {
        tools::get_journal(
            g,
            &GetJournalParams {
                date: Some("2026-03-09".into()),
                ..Default::default()
            },
        )
    });
    assert!(out.contains("(no journal)"), "{out}");
    let out = read(&g, |g| {
        tools::get_journal(
            g,
            &GetJournalParams {
                from: Some("2026-03-01".into()),
                ..Default::default()
            },
        )
    });
    let a = out.find("# 2026-03-08").unwrap();
    let b = out.find("# 2026-03-10").unwrap();
    assert!(a < b, "oldest first: {out}");
    assert_eq!(g.last_seq().unwrap(), seq, "reads must not write");
    assert!(
        g.get_page(synapse_core::store::journal_id(day("2026-03-09")))
            .unwrap()
            .is_none()
    );
}

#[test]
fn list_pages_filters_and_sorts() {
    let (_d, g) = fixture();
    let out = read(&g, |g| tools::list_pages(g, &ListPagesParams::default()));
    assert!(
        out.contains("- [[Dune]] · type: Book · tags: scifi · hub: Reading"),
        "{out}"
    );
    assert!(!out.contains("[[2026-03-08]]"), "journals excluded: {out}");
    let out = read(&g, |g| {
        tools::list_pages(
            g,
            &ListPagesParams {
                untyped: Some(true),
                ..Default::default()
            },
        )
    });
    assert!(
        out.contains("[[Gardening]]") && !out.contains("[[Dune]]"),
        "{out}"
    );
    assert!(!out.contains("[[Reading]]"), "hubs excluded: {out}");
    let out = read(&g, |g| {
        tools::list_pages(
            g,
            &ListPagesParams {
                page_type: Some("book".into()),
                ..Default::default()
            },
        )
    });
    assert!(out.starts_with("1 pages"), "{out}");
    let out = read(&g, |g| {
        tools::list_pages(
            g,
            &ListPagesParams {
                journals: Some("only".into()),
                sort: Some("title".into()),
                ..Default::default()
            },
        )
    });
    assert!(
        out.find("2026-03-08").unwrap() < out.find("2026-03-10").unwrap(),
        "{out}"
    );
    let out = read(&g, |g| {
        tools::list_pages(
            g,
            &ListPagesParams {
                created_since: Some("2026-03-10".into()),
                ..Default::default()
            },
        )
    });
    assert!(
        out.contains("[[Gardening]]") && !out.contains("[[Dune]]"),
        "{out}"
    );
}

#[test]
fn backlinks_and_related() {
    let (_d, g) = fixture();
    let out = read(&g, |g| {
        tools::backlinks(
            g,
            &PageRefParams {
                page: "Dune".into(),
                ..Default::default()
            },
        )
    });
    assert!(
        out.starts_with("1 linked references to [[Dune]] from 1 pages"),
        "{out}"
    );
    assert!(
        out.contains("## [[2026-03-08]]\n- Started reading"),
        "{out}"
    );
    let out = read(&g, |g| {
        tools::related(
            g,
            &PageRefParams {
                page: "Dune".into(),
                ..Default::default()
            },
        )
    });
    assert!(out.contains("[[2026-03-08]]"), "{out}");
}

#[test]
fn tags_types_hubs_timeline() {
    let (_d, g) = fixture();
    let out = read(&g, |g| tools::list_tags(g, &ListParams::default()));
    assert!(out.contains("- scifi — 1 (1/0/0)"), "{out}");
    assert!(out.contains("- Book — 1 (0/1/0)"), "{out}");
    assert!(out.contains("- Reading — 1 (0/0/1)"), "{out}");
    let out = read(&g, |g| tools::list_types(g, &ListParams::default()));
    assert!(
        out.starts_with("1 types in use:\n- Book — 1 pages"),
        "{out}"
    );
    let out = read(&g, |g| {
        tools::hubs(
            g,
            &HubsParams {
                members: Some(true),
                ..Default::default()
            },
        )
    });
    assert!(
        out.contains("- [[Reading]] (1 notes) — Books and articles\n  - Dune"),
        "{out}"
    );
    let out = read(&g, |g| {
        tools::hubs(
            g,
            &HubsParams {
                hub: Some("Reading".into()),
                ..Default::default()
            },
        )
    });
    assert!(
        out.contains("- [[Dune]] · type: Book · tags: scifi"),
        "{out}"
    );
    let out = read(&g, |g| tools::timeline(g, &RangeParams::default()));
    assert!(out.contains("## 2026-03-08 (journal)\n- born: "), "{out}");
    assert!(out.contains("[[Dune]]"), "{out}");
    let e = read_err(&g, |g| {
        tools::timeline(
            g,
            &RangeParams {
                from: Some("2025-01-01".into()),
                to: None,
            },
        )
    });
    assert!(e.contains("range too long"), "{e}");
}

#[test]
fn journal_links_reports_status_and_unlinked_mentions() {
    let (_d, g) = fixture();
    let out = read(&g, |g| tools::journal_links(g, &RangeParams::default()));
    assert!(
        out.contains("## 2026-03-08\n- linked [[Dune]] · type: Book"),
        "{out}"
    );
    assert!(
        out.contains("- linked [[Gardening]] · untyped · untagged · empty"),
        "{out}"
    );
    assert!(out.contains("- mentioned (not linked) [[Dune]]"), "{out}");
}

#[test]
fn write_tools_curate_pages() {
    let (_d, g) = fixture();
    let out = write(&g, |g| {
        tools::create_page(
            g,
            &CreatePageParams {
                title: "Frank Herbert".into(),
                page_type: Some("Person".into()),
                tags: Some(vec!["author".into(), "scifi".into()]),
                hub: Some("Reading".into()),
                content: Some("- Wrote [[Dune]]\n  - 1965\n- born:: 1920".into()),
                source_journal: Some("2026-03-08".into()),
            },
        )
    })
    .unwrap();
    assert!(out.starts_with("Created [[Frank Herbert]]"), "{out}");
    assert!(out.contains("with 3 blocks"), "{out}");
    let p = g.page_by_title("frank herbert").unwrap().unwrap();
    assert_eq!(p.page_type(), Some("Person"));
    assert_eq!(p.tags, vec!["author", "scifi"]);
    assert_eq!(p.origin_journal, Some(day("2026-03-08")));
    let tree = g.page_tree(p.id).unwrap();
    assert_eq!(tree[1].0, 1, "nested child");
    // Duplicate title.
    let e = write(&g, |g| {
        tools::create_page(
            g,
            &CreatePageParams {
                title: "Dune".into(),
                ..Default::default()
            },
        )
    })
    .unwrap_err();
    assert!(e.message.contains("already exists"), "{e}");

    let out = write(&g, |g| {
        tools::append_blocks(
            g,
            &AppendBlocksParams {
                page: "Frank Herbert".into(),
                content: "- Also wrote [[Children of Dune]]".into(),
                parent: None,
            },
        )
    })
    .unwrap();
    assert!(out.starts_with("Appended 1 blocks"), "{out}");
    let first = g.page_tree(p.id).unwrap()[0].1.id;
    let out = write(&g, move |g| {
        tools::update_block(
            g,
            &UpdateBlockParams {
                block: format!("(({first}))"),
                content: "Wrote [[Dune]] (1965)".into(),
            },
        )
    })
    .unwrap();
    assert!(out.contains("Wrote [[Dune]] (1965)"), "{out}");
    let out = write(&g, move |g| {
        tools::delete_block(
            g,
            &DeleteBlockParams {
                block: first.to_string(),
            },
        )
    })
    .unwrap();
    assert!(out.contains("and 1 children"), "{out}");

    write(&g, |g| {
        tools::set_page_type(
            g,
            &SetPageTypeParams {
                page: "Gardening".into(),
                page_type: Some("Topic".into()),
            },
        )
    })
    .unwrap();
    let out = write(&g, |g| {
        tools::set_page_tags(
            g,
            &SetPageTagsParams {
                page: "Gardening".into(),
                add: Some(vec!["hobby".into(), "outdoors".into()]),
                remove: Some(vec!["Outdoors".into()]),
                ..Default::default()
            },
        )
    })
    .unwrap();
    assert_eq!(out, "[[Gardening]] tags: hobby\n");
    let out = write(&g, |g| {
        tools::set_page_hub(
            g,
            &SetPageHubParams {
                page: "Gardening".into(),
                hub: Some("Reading".into()),
            },
        )
    })
    .unwrap();
    assert!(out.contains("now in hub [[Reading]]"), "{out}");
    write(&g, |g| {
        tools::set_page_hub(
            g,
            &SetPageHubParams {
                page: "Gardening".into(),
                hub: None,
            },
        )
    })
    .unwrap();
    let gp = g.page_by_title("Gardening").unwrap().unwrap();
    assert_eq!(gp.page_type(), Some("Topic"));
    assert!(gp.hubs.is_empty());
}

/// The text of a day's journal blocks, in order.
fn journal_text(g: &Graph, d: &str) -> Vec<String> {
    g.page_tree(synapse_core::store::journal_id(day(d)))
        .unwrap()
        .into_iter()
        .map(|(_, b)| b.content)
        .collect()
}

fn append(g: &Graph, page: &str, content: &str) -> ToolResult {
    let (page, content) = (page.to_string(), content.to_string());
    write(g, move |g| {
        tools::append_blocks(
            g,
            &AppendBlocksParams {
                page: page.clone(),
                content: content.clone(),
                parent: None,
            },
        )
    })
}

#[test]
fn journals_can_be_written() {
    let (_d, g) = fixture();
    // An existing journal keeps what it had.
    let out = append(&g, "today", "- Called Ana\n  - about [[Dune]]").unwrap();
    assert!(
        out.starts_with("Appended 2 blocks to [[2026-03-10]]"),
        "{out}"
    );
    assert_eq!(
        journal_text(&g, "2026-03-10"),
        [
            "Talked about Dune and [[Gardening]] with Ana",
            "Called Ana",
            "about [[Dune]]"
        ]
    );
    // A missing one is created, whatever the way to name the day.
    append(&g, "yesterday", "- one").unwrap();
    append(&g, "[[2026-03-09]]", "- two").unwrap();
    assert_eq!(journal_text(&g, "2026-03-09"), ["one", "two"]);

    let id = g
        .page_tree(synapse_core::store::journal_id(day("2026-03-09")))
        .unwrap()[0]
        .1
        .id;
    write(&g, move |g| {
        tools::update_block(
            g,
            &UpdateBlockParams {
                block: id.to_string(),
                content: "uno".into(),
            },
        )
    })
    .unwrap();
    assert_eq!(journal_text(&g, "2026-03-09"), ["uno", "two"]);
    write(&g, move |g| {
        tools::delete_block(
            g,
            &DeleteBlockParams {
                block: id.to_string(),
            },
        )
    })
    .unwrap();
    assert_eq!(journal_text(&g, "2026-03-09"), ["two"]);

    // A page that does not exist is still an error, not a new journal.
    assert!(append(&g, "No such page", "- x").is_err());
}

#[test]
fn a_journal_started_here_gets_the_template() {
    let dir = tempfile::tempdir().unwrap();
    let g = Graph::open(dir.path()).unwrap();
    let t = g.create_page(NewPage::titled("Daily")).unwrap();
    g.insert_block(t.id, Placement::LastChildOf(None), "Plan")
        .unwrap();
    g.set_page_template(t.id, true).unwrap();
    g.set_journal_template(Some(t.id)).unwrap();
    append(&g, "today", "- written").unwrap();
    let today = g.today().to_string();
    assert_eq!(journal_text(&g, &today), ["Plan", "written"]);
}

#[test]
fn journal_metadata_is_refused_and_errors_roll_back() {
    let (_d, g) = fixture();
    let seq = g.last_seq().unwrap();
    for e in [
        // Fails after creating the journal: the day must not stay behind.
        append(&g, "2026-03-09", "   "),
        write(&g, |g| {
            tools::set_page_tags(
                g,
                &SetPageTagsParams {
                    page: "2026-03-08".into(),
                    tags: Some(vec!["x".into()]),
                    ..Default::default()
                },
            )
        }),
        write(&g, |g| {
            tools::create_page(
                g,
                &CreatePageParams {
                    title: "2026-04-01".into(),
                    ..Default::default()
                },
            )
        }),
        // Fails after creating the page (unknown hub is checked first; bad tag is not):
        // the whole call must roll back.
        write(&g, |g| {
            tools::create_page(
                g,
                &CreatePageParams {
                    title: "Half done".into(),
                    tags: Some(vec!["x".repeat(500)]),
                    ..Default::default()
                },
            )
        }),
        write(&g, |g| {
            tools::create_page(
                g,
                &CreatePageParams {
                    title: "From missing day".into(),
                    source_journal: Some("2026-03-09".into()),
                    ..Default::default()
                },
            )
        }),
    ] {
        assert!(e.is_err(), "{e:?}");
    }
    assert_eq!(g.last_seq().unwrap(), seq, "nothing written");
    assert!(g.page_by_title("Half done").unwrap().is_none());
}

#[test]
fn reads_are_rolled_back() {
    let (_d, g) = fixture();
    let seq = g.last_seq().unwrap();
    // A read job that tries to write is undone.
    let out = read(&g, |g| {
        g.create_page(NewPage::titled("Sneaky"))?;
        Ok("ok".into())
    });
    assert_eq!(out, "ok");
    assert_eq!(g.last_seq().unwrap(), seq);
    assert!(g.page_by_title("Sneaky").unwrap().is_none());
}

#[test]
fn resources_render_pages() {
    let (_d, g) = fixture();
    let out = read(&g, |g| tools::page_resource(g, "Dune"));
    assert!(out.contains("- Arrakis is a desert planet\n"), "{out}");
}

#[test]
fn extreme_dates_and_cursors_are_rejected() {
    let (_d, g) = fixture();
    let e = read_err(&g, |g| {
        tools::timeline(
            g,
            &RangeParams {
                from: None,
                to: Some("-262143-01-03".into()),
            },
        )
    });
    assert!(e.contains("bad date"), "{e}");
    let e = read_err(&g, |g| {
        tools::list_pages(
            g,
            &ListPagesParams {
                cursor: Some(usize::MAX.to_string()),
                ..Default::default()
            },
        )
    });
    assert!(e.contains("bad cursor"), "{e}");
}

/// The app writes between the MCP call opening the graph and taking the write lock.
#[test]
fn a_write_sorts_after_the_app_edits_it_did_not_see() {
    let (dir, app) = fixture();
    let page = app.page_by_title("Dune").unwrap().unwrap().id;
    let id = app.page_tree(page).unwrap()[0].1.id;
    let mcp = Graph::open(dir.path()).unwrap();
    mcp.set_now(Some(app.now_ms()));
    for i in 0..5 {
        app.update_block(id, &format!("app {i}")).unwrap();
    }
    write_job(move |g| {
        g.update_block(id, "mcp")?;
        Ok(String::new())
    })(&mcp)
    .unwrap();

    let other = tempfile::tempdir().unwrap();
    let replica = Graph::open(other.path()).unwrap();
    for r in app.ops_since(0, u32::MAX).unwrap() {
        replica.apply_remote(&r.hlc, &r.op).unwrap();
    }
    assert_eq!(app.get_block(id).unwrap().unwrap().content, "mcp");
    assert_eq!(replica.get_block(id).unwrap().unwrap().content, "mcp");
}

#[test]
fn hubs_can_be_created_and_converted() {
    let (_d, g) = fixture();
    let out = write(&g, |g| {
        tools::create_hub(
            g,
            &CreateHubParams {
                title: "Sci-fi".into(),
                description: Some("Space".into()),
                hub: Some("Reading".into()),
            },
        )
    })
    .unwrap();
    assert!(out.contains("in [[Reading]]"), "{out}");
    let hub = g.page_by_title("Sci-fi").unwrap().unwrap();
    assert!(hub.is_hub());

    // Prose is kept in a member note; linked pages join.
    write(&g, |g| {
        tools::create_page(
            g,
            &CreatePageParams {
                title: "Films".into(),
                content: Some("- Things to watch\n- [[Dune]]".into()),
                ..Default::default()
            },
        )
    })
    .unwrap();
    let out = write(&g, |g| {
        tools::convert_to_hub(
            g,
            &ConvertToHubParams {
                page: "Films".into(),
                ..Default::default()
            },
        )
    })
    .unwrap();
    assert!(out.contains("outline moved to [[Films (notes)]]"), "{out}");
    let films = g.page_by_title("Films").unwrap().unwrap();
    assert!(films.is_hub());
    assert_eq!(g.hub_members(films.id).unwrap().len(), 2);

    let out = write(&g, |g| {
        tools::convert_to_page(
            g,
            &ConvertToPageParams {
                hub: "Films".into(),
            },
        )
    })
    .unwrap();
    assert!(out.contains("2 members"), "{out}");
    assert!(!g.page_by_title("Films").unwrap().unwrap().is_hub());
}

#[test]
fn hub_tools_refuse_bad_input_without_writing() {
    let (_d, g) = fixture();
    write(&g, |g| {
        tools::create_hub(
            g,
            &CreateHubParams {
                title: "Inner".into(),
                hub: Some("Reading".into()),
                ..Default::default()
            },
        )
    })
    .unwrap();
    let seq = g.last_seq().unwrap();
    let convert = |page: &str, members: Option<Vec<String>>| {
        let page = page.to_string();
        write(&g, move |g| {
            tools::convert_to_hub(
                g,
                &ConvertToHubParams {
                    page: page.clone(),
                    members: members.clone(),
                    ..Default::default()
                },
            )
        })
    };
    for e in [
        convert("2026-03-08", None),
        convert("Reading", None),
        convert("Dune", Some(vec!["Nope".into()])),
        convert("Dune", Some(vec!["2026-03-08".into()])),
        write(&g, |g| {
            tools::create_hub(
                g,
                &CreateHubParams {
                    title: "2026-04-01".into(),
                    ..Default::default()
                },
            )
        }),
        write(&g, |g| {
            tools::create_hub(
                g,
                &CreateHubParams {
                    title: "Orphan".into(),
                    hub: Some("Dune".into()),
                    ..Default::default()
                },
            )
        }),
        write(&g, |g| {
            tools::convert_to_page(g, &ConvertToPageParams { hub: "Dune".into() })
        }),
    ] {
        assert!(e.is_err(), "{e:?}");
    }
    assert_eq!(g.last_seq().unwrap(), seq, "nothing written");
}

fn p<T: Send + Sync + 'static>(
    g: &Graph,
    tool: fn(&Graph, &T) -> ToolResult,
    params: T,
) -> ToolResult {
    write(g, move |g| tool(g, &params))
}

fn s(v: &str) -> String {
    v.to_string()
}

#[test]
fn pages_can_be_renamed_described_and_deleted() {
    let (_d, g) = fixture();
    let out = p(
        &g,
        tools::rename_page,
        RenamePageParams {
            page: s("Dune"),
            title: s("Dune (novel)"),
        },
    )
    .unwrap();
    assert!(out.contains("[[Dune (novel)]]"), "{out}");
    p(
        &g,
        tools::set_page_aliases,
        SetPageAliasesParams {
            page: s("Dune (novel)"),
            add: Some(vec![s("Arrakis")]),
            ..Default::default()
        },
    )
    .unwrap();
    let taken = p(
        &g,
        tools::set_page_aliases,
        SetPageAliasesParams {
            page: s("Dune (novel)"),
            add: Some(vec![s("Reading")]),
            ..Default::default()
        },
    );
    assert!(taken.is_err(), "{taken:?}");
    let out = p(
        &g,
        tools::set_page_properties,
        SetPagePropertiesParams {
            page: s("Arrakis"),
            set: Some([(s("author"), s("Herbert"))].into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(out.contains("Herbert"), "{out}");
    let out = p(
        &g,
        tools::delete_page,
        DeletePageParams { page: s("Reading") },
    )
    .unwrap();
    assert!(out.contains("1 members left"), "{out}");
    let out = p(
        &g,
        tools::delete_page,
        DeletePageParams { page: s("Arrakis") },
    )
    .unwrap();
    assert!(out.contains("still link to it"), "{out}");
    assert!(g.page_by_title("Dune (novel)").unwrap().is_none());
}

#[test]
fn blocks_move_between_pages_and_levels() {
    let (_d, g) = fixture();
    append(&g, "2026-03-09", "- one\n- two").unwrap();
    let day9 = synapse_core::store::journal_id(day("2026-03-09"));
    let ids: Vec<String> = g
        .page_tree(day9)
        .unwrap()
        .iter()
        .map(|(_, b)| b.id.to_string())
        .collect();
    let mv = |params| p(&g, tools::move_block, params);
    mv(MoveBlockParams {
        block: ids[1].clone(),
        parent: Some(ids[0].clone()),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(g.page_tree(day9).unwrap()[1].0, 1);
    mv(MoveBlockParams {
        block: ids[0].clone(),
        page: Some(s("Dune")),
        ..Default::default()
    })
    .unwrap();
    assert!(g.page_tree(day9).unwrap().is_empty());
    let into_itself = mv(MoveBlockParams {
        block: ids[0].clone(),
        parent: Some(ids[1].clone()),
        ..Default::default()
    });
    assert!(into_itself.is_err(), "{into_itself:?}");
}

#[test]
fn tags_and_types_are_managed() {
    let (_d, g) = fixture();
    let rename = |name, new_name| RenameParams {
        name: s(name),
        new_name: s(new_name),
    };
    p(&g, tools::rename_tag, rename("scifi", "sf")).unwrap();
    p(&g, tools::delete_tag, NameParams { name: s("sf") }).unwrap();
    p(
        &g,
        tools::set_type,
        SetTypeParams {
            name: s("Film"),
            icon: Some(s("🎬")),
        },
    )
    .unwrap();
    p(&g, tools::rename_type, rename("Book", "Novel")).unwrap();
    let out = p(&g, tools::delete_type, NameParams { name: s("Novel") }).unwrap();
    assert!(out.contains("1 pages"), "{out}");
    let dune = g.page_by_title("Dune").unwrap().unwrap();
    assert!(dune.tags.is_empty() && dune.types.is_empty());
    assert!(p(&g, tools::delete_type, NameParams { name: s("Nope") }).is_err());
    assert!(p(&g, tools::rename_tag, rename("nope", "x")).is_err());
}

#[test]
fn templates_are_listed_inserted_and_hidden() {
    let (_d, g) = fixture();
    p(
        &g,
        tools::create_page,
        CreatePageParams {
            title: s("Meeting"),
            content: Some(s("- Agenda")),
            ..Default::default()
        },
    )
    .unwrap();
    p(
        &g,
        tools::set_template,
        SetTemplateParams {
            page: s("Meeting"),
            template: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    p(
        &g,
        tools::insert_template,
        InsertTemplateParams {
            template: s("Meeting"),
            page: s("2026-03-09"),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(journal_text(&g, "2026-03-09"), ["Agenda"]);

    // The hub's own template takes blocks and stays out of lists and search.
    let out = read(&g, |g| {
        tools::hubs(
            g,
            &HubsParams {
                hub: Some(s("Reading")),
                ..Default::default()
            },
        )
    });
    let id = out
        .lines()
        .find_map(|l| l.strip_prefix("Template page for new notes: "))
        .unwrap()
        .to_string();
    append(&g, &id, "- Zanzibar").unwrap();
    let list = read(&g, |g| tools::list_pages(g, &ListPagesParams::default()));
    assert!(!list.contains("Template: Reading"), "{list}");
    let found = read(&g, |g| {
        tools::search(
            g,
            &SearchParams {
                query: s("Zanzibar"),
                ..Default::default()
            },
        )
    });
    assert!(!found.contains("Zanzibar (("), "{found}");
    assert!(!found.contains("Template:"), "{found}");
    let templates = read(&g, |g| tools::list_templates(g, &ListParams::default()));
    assert!(templates.contains("Reading (hub)"), "{templates}");
}

#[test]
fn property_lines_stay_visible_in_the_text() {
    let (_d, g) = fixture();
    append(
        &g,
        "2026-03-09",
        "despliegue:: LXC\n\n- Server\n  puerto:: 8080",
    )
    .unwrap();
    assert_eq!(
        journal_text(&g, "2026-03-09"),
        ["despliegue:: LXC", "Server\npuerto:: 8080"]
    );
    p(
        &g,
        tools::create_page,
        CreatePageParams {
            title: s("Infra"),
            content: Some(s("- despliegue:: systemd")),
            ..Default::default()
        },
    )
    .unwrap();
    let page = g.page_by_title("Infra").unwrap().unwrap();
    assert!(page.properties.is_empty());
    let blocks = g.page_tree(page.id).unwrap();
    assert_eq!(blocks[0].1.content, "despliegue:: systemd");
}

#[test]
fn templates_take_no_type_tags_or_hub() {
    let (_d, g) = fixture();
    p(
        &g,
        tools::set_template,
        SetTemplateParams {
            page: s("Dune"),
            template: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    let seq = g.last_seq().unwrap();
    for e in [
        p(
            &g,
            tools::set_page_type,
            SetPageTypeParams {
                page: s("Dune"),
                page_type: Some(s("Film")),
            },
        ),
        p(
            &g,
            tools::set_page_tags,
            SetPageTagsParams {
                page: s("Dune"),
                add: Some(vec![s("x")]),
                ..Default::default()
            },
        ),
        p(
            &g,
            tools::set_page_hub,
            SetPageHubParams {
                page: s("Dune"),
                hub: None,
            },
        ),
    ] {
        assert!(e.is_err(), "{e:?}");
    }
    assert_eq!(g.last_seq().unwrap(), seq, "nothing written");
}
