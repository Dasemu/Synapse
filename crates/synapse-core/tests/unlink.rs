//! Deleting a page turns the references to it into plain text, so nothing creates it again.

use synapse_core::{Graph, NewPage, PageId, Placement, Properties};

fn graph() -> (tempfile::TempDir, Graph) {
    let dir = tempfile::tempdir().unwrap();
    let g = Graph::open(dir.path()).unwrap();
    g.enable_undo(100);
    (dir, g)
}

fn page(g: &Graph, title: &str) -> PageId {
    g.ensure_page(title, None).unwrap().id
}

fn content(g: &Graph, p: PageId) -> Vec<String> {
    g.page_tree(p)
        .unwrap()
        .into_iter()
        .map(|(_, b)| b.content)
        .collect()
}

fn add(g: &Graph, p: PageId, text: &str) -> synapse_core::BlockId {
    g.insert_block(p, Placement::LastChildOf(None), text)
        .unwrap()
        .id
}

#[test]
fn links_and_tags_become_text_and_the_page_stays_deleted() {
    let (_d, g) = graph();
    let note = page(&g, "Note");
    let b = add(&g, note, "see [[Foo Bar]], #[[foo bar]] and [[Other]]");
    let foo = g.page_by_title("Foo Bar").unwrap().unwrap().id;
    g.delete_page(foo).unwrap();
    assert_eq!(content(&g, note), ["see Foo Bar, foo bar and [[Other]]"]);
    // Editing the block again must not bring the page back.
    g.update_block(b, "see Foo Bar, foo bar and [[Other]] again")
        .unwrap();
    assert!(g.page_by_title("Foo Bar").unwrap().is_none());
}

#[test]
fn aliases_labels_embeds_and_properties_are_unlinked() {
    let (_d, g) = graph();
    let foo = page(&g, "Foo");
    g.set_alias("Fu", Some(foo)).unwrap();
    let note = page(&g, "Note");
    add(
        &g,
        note,
        "#foo [[Fu]] [the foo]([[Foo]]) {{embed [[Foo]]}}\ntype:: [[Foo]]",
    );
    let b = add(&g, note, "props");
    let mut props = Properties::new();
    props.insert("about".into(), serde_json::json!(["[[Foo]]", "[[Keep]]"]));
    g.set_block_properties(b, props.clone()).unwrap();
    g.set_page_properties(note, props).unwrap();
    g.delete_page(foo).unwrap();
    assert_eq!(
        content(&g, note),
        ["foo Fu the foo Foo\ntype:: Foo", "props"]
    );
    let want = serde_json::json!(["Foo", "[[Keep]]"]);
    assert_eq!(g.get_block(b).unwrap().unwrap().properties["about"], want);
    assert_eq!(g.get_page(note).unwrap().unwrap().properties["about"], want);
}

#[test]
fn code_and_the_flashcard_marker_are_left_alone() {
    let (_d, g) = graph();
    let note = page(&g, "Note");
    add(
        &g,
        note,
        "[[card]] `[[card]]` question #card #[[Card]]\n```\n[[card]]\n```",
    );
    let card = g.page_by_title("card").unwrap().unwrap().id;
    g.delete_page(card).unwrap();
    assert_eq!(
        content(&g, note),
        ["card `[[card]]` question #card #[[Card]]\n```\n[[card]]\n```"]
    );
}

#[test]
fn undo_restores_the_links() {
    let (_d, g) = graph();
    let note = page(&g, "Note");
    add(&g, note, "see [[Foo]]");
    let foo = g.page_by_title("Foo").unwrap().unwrap().id;
    g.delete_page(foo).unwrap();
    g.undo().unwrap();
    assert_eq!(content(&g, note), ["see [[Foo]]"]);
    assert!(g.get_page(foo).unwrap().is_some());
}

#[test]
fn keeping_links_deletes_only_the_page() {
    let (_d, g) = graph();
    let note = page(&g, "Note");
    add(&g, note, "see [[Foo]]");
    let foo = g.page_by_title("Foo").unwrap().unwrap().id;
    g.delete_page_keeping_links(foo).unwrap();
    assert_eq!(content(&g, note), ["see [[Foo]]"]);
    let other = g.create_page(NewPage::titled("Empty")).unwrap().id;
    g.delete_page(other).unwrap();
}
