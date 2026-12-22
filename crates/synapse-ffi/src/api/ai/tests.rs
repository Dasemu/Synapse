use std::sync::mpsc;
use std::time::Duration;

use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::api::dto::{Place, PlaceKind};
use crate::api::search_service::{SearchJournals, SearchScope};

fn open() -> (tempfile::TempDir, SynapseGraph, AiService) {
    let dir = tempfile::tempdir().unwrap();
    let g = SynapseGraph::open(dir.path().to_string_lossy().into_owned()).unwrap();
    let ai = AiService::open(&g).unwrap();
    (dir, g, ai)
}

fn add(g: &SynapseGraph, title: &str, content: &str) -> (String, String) {
    let page = g.open_page(title.into()).unwrap().page.id;
    let place = Place {
        kind: PlaceKind::LastChildOf,
        anchor: None,
    };
    let block = g.insert_block(page.clone(), place, content.into()).unwrap();
    (page, block.id)
}

fn provider(server: &MockServer) -> AiProvider {
    AiProvider {
        kind: "openai_compatible".into(),
        base_url: Some(server.uri()),
        model: "m".into(),
        key: Some("sk-secret-123".into()),
    }
}

fn configured(server: &MockServer) -> (tempfile::TempDir, SynapseGraph, AiService) {
    let (dir, g, ai) = open();
    ai.configure(Some(provider(server)), Some(provider(server)))
        .unwrap();
    (dir, g, ai)
}

/// The mock server needs its own runtime: the service blocks on its own.
fn server() -> (tokio::runtime::Runtime, MockServer) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let server = rt.block_on(MockServer::start());
    (rt, server)
}

fn chat_reply(text: &str) -> ResponseTemplate {
    let delta = json!({"choices": [{"delta": {"content": text}}]});
    let end = json!({"choices": [], "usage": {"prompt_tokens": 9, "completion_tokens": 4}});
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(format!("data: {delta}\n\ndata: {end}\n\ndata: [DONE]\n\n"))
}

fn mock(rt: &tokio::runtime::Runtime, server: &MockServer, at: &str, reply: ResponseTemplate) {
    rt.block_on(
        Mock::given(method("POST"))
            .and(path(at))
            .respond_with(reply)
            .mount(server),
    );
}

fn ask(ai: &AiService, search: &SearchService, question: &str) -> (String, AiAskEvent) {
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    ai.ask_with(search, 1, question.into(), move |e| {
        let _ = locked(&tx).send(e);
    })
    .unwrap();
    let mut text = String::new();
    loop {
        let e = rx.recv_timeout(Duration::from_secs(20)).unwrap();
        if e.done {
            return (text, e);
        }
        text.push_str(&e.delta);
    }
}

#[test]
fn ask_streams_and_cites_retrieved_notes() {
    let (rt, server) = server();
    let (_d, g, ai) = configured(&server);
    let (_, block) = add(&g, "Homelab", "The server runs Debian");
    mock(
        &rt,
        &server,
        "/chat/completions",
        chat_reply(&format!("It runs Debian (({block})).")),
    );
    let search = SearchService::open(&g).unwrap();
    let (text, end) = ask(&ai, &search, "server");
    assert!(text.starts_with("It runs Debian"));
    assert_eq!(end.error, None);
    assert_eq!(end.citations.len(), 1);
    assert_eq!(end.citations[0].block_id, block);
    assert_eq!(end.citations[0].page_title, "Homelab");
    assert_eq!(end.context_notes, 1);
    assert_eq!(
        end.tokens,
        AiTokens {
            input: 9,
            output: 4
        }
    );
}

#[test]
fn errors_never_contain_the_key() {
    let (rt, server) = server();
    let (_d, g, ai) = configured(&server);
    mock(
        &rt,
        &server,
        "/chat/completions",
        ResponseTemplate::new(401)
            .set_body_json(json!({"error": {"message": "bad key sk-secret-123"}})),
    );
    let search = SearchService::open(&g).unwrap();
    let (_, end) = ask(&ai, &search, "anything");
    let message = end.error.unwrap();
    assert!(message.contains("401"), "{message}");
    assert!(!message.contains("sk-secret-123"), "{message}");
    let e = rt.block_on(ai.test_chat(2)).unwrap_err().to_string();
    assert!(!e.contains("sk-secret-123"), "{e}");
}

#[test]
fn cancelled_operations_do_not_reach_the_provider() {
    let (rt, server) = server();
    let (_d, g, ai) = configured(&server);
    add(&g, "P", "text");
    ai.cancel(7);
    assert!(rt.block_on(ai.test_chat(7)).is_err());
    assert!(rt.block_on(server.received_requests()).unwrap().is_empty());
}

#[test]
fn indexing_stores_vectors_and_enables_semantic_retrieval() {
    let (rt, server) = server();
    let (_d, g, ai) = configured(&server);
    add(&g, "Cats", "felines purr");
    // Page title + block.
    let vectors = json!({"data": [
        {"index": 0, "embedding": [1.0, 0.0]},
        {"index": 1, "embedding": [0.0, 1.0]},
    ]});
    mock(
        &rt,
        &server,
        "/embeddings",
        ResponseTemplate::new(200).set_body_json(vectors),
    );
    let search = SearchService::open(&g).unwrap();
    let before = ai.index_status(&search).unwrap();
    assert_eq!((before.pages, before.blocks, before.pending), (0, 0, 2));
    assert_eq!(rt.block_on(ai.index_batch(&search, 3)).unwrap(), 2);
    let after = ai.index_status(&search).unwrap();
    assert_eq!((after.pages, after.blocks, after.pending), (1, 1, 0));
    assert_eq!(rt.block_on(ai.index_batch(&search, 4)).unwrap(), 0);
    assert!(ai.has_vectors(&search).unwrap());

    // A query sharing no word with the note still finds it by meaning.
    rt.block_on(server.reset());
    mock(
        &rt,
        &server,
        "/embeddings",
        ResponseTemplate::new(200)
            .set_body_json(json!({"data": [{"index": 0, "embedding": [1.0, 0.0]}]})),
    );
    let options = NoteSearchOptions {
        scope: SearchScope::All,
        journals: SearchJournals::Any,
        from: None,
        to: None,
    };
    let found = rt
        .block_on(ai.semantic_search(&search, 5, "kittens".into(), options, 10))
        .unwrap();
    assert!(found.hits.iter().any(|h| h.page_title == "Cats"));
}

#[test]
fn suggestions_tasks_and_proposals_only_write_when_applied() {
    let (rt, server) = server();
    let (_d, g, ai) = configured(&server);
    let (page, block) = add(&g, "Trip", "Book the flights to Lisbon");
    mock(
        &rt,
        &server,
        "/chat/completions",
        chat_reply(r#"{"tasks":[{"text":"Book flights","due":"2026-12-30","priority":"A"}]}"#),
    );
    let found = rt.block_on(ai.extract_tasks(1, block.clone())).unwrap();
    assert_eq!(found.tasks[0].due.as_deref(), Some("2026-12-30"));
    assert_eq!(g.page(page.clone()).unwrap().unwrap().blocks.len(), 1);
    ai.insert_tasks(block.clone(), found.tasks).unwrap();
    let blocks = g.page(page.clone()).unwrap().unwrap().blocks;
    assert!(
        blocks[1]
            .content
            .starts_with("TODO [#A] Book flights\nDEADLINE:")
    );

    ai.apply_link(page.clone(), Some(block.clone()), "Lisbon".into())
        .unwrap();
    ai.apply_link(page.clone(), Some(block.clone()), "Lisbon".into())
        .unwrap();
    let text = g.page(page.clone()).unwrap().unwrap().blocks[0]
        .content
        .clone();
    assert_eq!(text, "Book the flights to [[Lisbon]]");

    assert!(
        ai.apply_rewrite(block.clone(), "old".into(), "new".into())
            .is_err()
    );
    ai.apply_rewrite(block.clone(), text, "new".into()).unwrap();

    let proposal = AiProposal {
        title: "Travel".into(),
        blocks: vec!["Lisbon in winter".into()],
        tags: vec!["travel".into()],
        sources: vec![block],
    };
    let id = ai.apply_proposal(proposal.clone()).unwrap();
    assert_eq!(g.page(id).unwrap().unwrap().page.title, "Travel");
    assert!(ai.apply_proposal(proposal).is_err(), "title taken");
}

#[test]
fn unconfigured_and_broken_providers_are_reported() {
    let (_d, _g, ai) = open();
    let rt = tokio::runtime::Runtime::new().unwrap();
    assert!(rt.block_on(ai.test_chat(1)).is_err());
    let missing_key = AiProvider {
        kind: "anthropic".into(),
        base_url: None,
        model: String::new(),
        key: None,
    };
    let local = AiProvider {
        kind: "openai_compatible".into(),
        base_url: None,
        model: String::new(),
        key: None,
    };
    let e = ai.configure(Some(missing_key), Some(local)).unwrap_err();
    assert!(format!("{e:#}").contains("no API key"), "{e:#}");
    assert!(ai.embed().is_ok(), "embeddings stay usable");
}
