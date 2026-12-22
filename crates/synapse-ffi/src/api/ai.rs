//! AI features on top of `synapse-ai`.
//!
//! API keys arrive from Dart with each [`AiService::configure`] and stay in memory only. The
//! graph lock is never held across a network call: every feature reads the graph, releases it,
//! talks to the provider, and writes only through an explicit `apply_*` / `insert_*` call.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::{Context, Result, anyhow, bail};
use flutter_rust_bridge::frb;
use synapse_ai::features::{self, AskOptions, NoteProposal, TaskSuggestion};
use synapse_ai::{
    AiClient, CancellationToken, ChatRequest, MemoryKeyStore, ProviderConfig, ProviderKind, Usage,
};
use synapse_core::{BlockId, Graph, Placement, journal_title};
use synapse_search::{Filter, HitKind, LinkMatcher};

use super::graph::{SynapseGraph, parse_date, parse_id};
use super::search_service::{NoteSearchOptions, NoteSearchResults, SearchService};
use crate::frb_generated::StreamSink;

/// Chunks embedded per [`AiService::index_batch`] call.
const EMBED_BATCH: usize = 32;
/// Least cosine similarity for a page to count as related to a block.
const RELATED: f32 = 0.35;
/// Upper bound when counting the chunks still to embed.
const PENDING_CAP: usize = 100_000;

/// One provider as configured in the app.
pub struct AiProvider {
    /// `anthropic`, `openai`, `gemini` or `openai_compatible`.
    pub kind: String,
    /// Empty or null uses the provider's default endpoint.
    pub base_url: Option<String>,
    /// Chat model, or embedding model for the embeddings provider. Empty uses the default.
    pub model: String,
    pub key: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AiTokens {
    pub input: u64,
    pub output: u64,
}

impl From<Usage> for AiTokens {
    fn from(u: Usage) -> Self {
        AiTokens {
            input: u.input_tokens,
            output: u.output_tokens,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AiCitation {
    pub block_id: String,
    pub page_id: String,
    pub page_title: String,
    pub excerpt: String,
}

/// One step of a streamed answer: a text delta, or the final event (`done`).
#[derive(Debug, Clone, Default)]
pub struct AiAskEvent {
    pub delta: String,
    pub done: bool,
    pub cancelled: bool,
    pub error: Option<String>,
    /// Cited notes, in order of first citation (final event).
    pub citations: Vec<AiCitation>,
    /// Number of notes sent to the model (final event).
    pub context_notes: u32,
    pub tokens: AiTokens,
    /// Set when semantic retrieval failed and only full-text search was used.
    pub warning: Option<String>,
}

pub struct AiText {
    pub text: String,
    pub tokens: AiTokens,
}

pub struct AiLink {
    pub target: String,
    pub reason: String,
    pub exists: bool,
    pub block_id: Option<String>,
}

pub struct AiTag {
    pub tag: String,
    pub reason: String,
}

pub struct AiSuggestions {
    pub links: Vec<AiLink>,
    pub tags: Vec<AiTag>,
    pub tokens: AiTokens,
}

#[derive(Debug, Clone)]
pub struct AiTask {
    pub text: String,
    /// `YYYY-MM-DD`.
    pub due: Option<String>,
    /// `A`, `B` or `C`.
    pub priority: Option<String>,
}

pub struct AiTasks {
    pub tasks: Vec<AiTask>,
    pub tokens: AiTokens,
}

#[derive(Debug, Clone)]
pub struct AiProposal {
    pub title: String,
    pub blocks: Vec<String>,
    pub tags: Vec<String>,
    /// Journal block ids the note draws on.
    pub sources: Vec<String>,
}

pub struct AiConsolidation {
    /// Null when the week has no notes.
    pub proposal: Option<AiProposal>,
    pub tokens: AiTokens,
}

pub struct AiRewrite {
    pub original: String,
    pub text: String,
    pub tokens: AiTokens,
}

pub struct AiIndexStatus {
    /// `provider/model` the vectors are stored under.
    pub model: String,
    pub pages: u32,
    pub blocks: u32,
    /// Chunks that are new or changed since they were embedded.
    pub pending: u32,
}

#[frb(ignore)]
#[derive(Default)]
struct State {
    chat: Option<AiClient>,
    embed: Option<AiClient>,
    /// Keys of the current providers, only to scrub them from error messages.
    keys: Vec<String>,
}

/// The AI providers of an open graph.
#[frb(opaque)]
pub struct AiService {
    graph: Arc<Mutex<Graph>>,
    /// Network work runs here; `Option` only so that `Drop` can shut it down without blocking.
    runtime: Option<tokio::runtime::Runtime>,
    state: Mutex<State>,
    /// Cancellation tokens of running operations, by the id Dart gave them.
    ops: Arc<Mutex<HashMap<u32, CancellationToken>>>,
}

impl Drop for AiService {
    fn drop(&mut self) {
        for t in locked(&self.ops).values() {
            t.cancel();
        }
        if let Some(rt) = self.runtime.take() {
            rt.shutdown_background();
        }
    }
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn scrub(message: String, keys: &[String]) -> String {
    keys.iter().fold(message, |m, k| m.replace(k, "***"))
}

fn client(p: &AiProvider, embeddings: bool) -> Result<AiClient> {
    let kind = match p.kind.as_str() {
        "anthropic" => ProviderKind::Anthropic,
        "openai" => ProviderKind::OpenAi,
        "gemini" => ProviderKind::Gemini,
        "openai_compatible" => ProviderKind::OpenAiCompatible,
        other => bail!("unknown provider {other:?}"),
    };
    if embeddings && !kind.supports_embeddings() {
        bail!("this provider has no embeddings API");
    }
    let mut cfg = ProviderConfig::new(kind);
    cfg.base_url = p
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(String::from);
    let model = p.model.trim();
    if !model.is_empty() {
        if embeddings {
            cfg.embed_model = Some(model.into());
        } else {
            cfg.model = model.into();
        }
    }
    let keys = MemoryKeyStore::new();
    if let Some(k) = p.key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
        keys.set(cfg.key_name(), k);
    }
    Ok(AiClient::new(&cfg, &keys)?)
}

/// Indexes everything pending, releasing the locks between batches.
fn freshen(search: &SearchService) -> Result<()> {
    while !search.sync_step()?.ready {}
    Ok(())
}

/// Blocks to show the model for `question`, most relevant first.
fn retrieve(
    search: &SearchService,
    question: &str,
    vector: Option<(&str, &[f32])>,
    limit: usize,
) -> Result<Vec<BlockId>> {
    freshen(search)?;
    search.with(|search, graph| {
        let hits = search.hybrid_with_vector(graph, question, vector, &Filter::default(), limit)?;
        let mut out = Vec::new();
        for hit in hits {
            if graph.get_page(hit.page_id)?.is_none_or(|p| p.is_template()) {
                continue;
            }
            match hit.kind {
                HitKind::Block => out.push(hit.id),
                // A matching title stands for the first blocks of its page.
                HitKind::Page => out.extend(
                    graph
                        .page_tree(hit.page_id)?
                        .into_iter()
                        .take(5)
                        .map(|(_, b)| b.id),
                ),
            }
        }
        Ok(out)
    })
}

fn citations(graph: &Graph, ids: &[BlockId]) -> Result<Vec<AiCitation>> {
    let mut out = Vec::new();
    for id in ids {
        let Some(b) = graph.get_block(*id)? else {
            continue;
        };
        let page_title = graph
            .get_page(b.page_id)?
            .map(|p| p.title)
            .unwrap_or_default();
        out.push(AiCitation {
            block_id: id.to_string(),
            page_id: b.page_id.to_string(),
            page_title,
            excerpt: b.content.chars().take(200).collect(),
        });
    }
    Ok(out)
}

impl AiService {
    #[frb(sync)]
    pub fn open(graph: &SynapseGraph) -> Result<AiService> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("synapse-ai")
            .enable_all()
            .build()
            .context("starting the AI runtime")?;
        Ok(AiService {
            graph: graph.shared(),
            runtime: Some(runtime),
            state: Mutex::default(),
            ops: Arc::default(),
        })
    }

    /// Replaces both providers (null removes one). Nothing is sent by this call.
    pub fn configure(
        &self,
        chat: Option<AiProvider>,
        embeddings: Option<AiProvider>,
    ) -> Result<()> {
        let keys = [&chat, &embeddings]
            .into_iter()
            .filter_map(|p| p.as_ref()?.key.as_deref())
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty())
            .collect();
        // Each one on its own: a broken embeddings setup must not disable chat.
        let chat = chat.map(|p| client(&p, false)).transpose();
        let embed = embeddings.map(|p| client(&p, true)).transpose();
        let mut state = locked(&self.state);
        state.keys = keys;
        state.chat = chat.as_ref().ok().cloned().flatten();
        state.embed = embed.as_ref().ok().cloned().flatten();
        chat.context("chat provider")?;
        embed.context("embeddings provider")?;
        Ok(())
    }

    /// Stops the operation `op`, also if it has not started yet.
    #[frb(sync)]
    pub fn cancel(&self, op: u32) {
        locked(&self.ops).entry(op).or_default().cancel();
    }

    /// Sends a minimal request to the chat provider and returns its reply.
    pub async fn test_chat(&self, op: u32) -> Result<String> {
        let ai = self.chat()?;
        let reply = self
            .run(op, move |cancel| async move {
                let mut req = ChatRequest::new("You are a connection test.", "Reply with OK.");
                req.max_tokens = Some(256);
                ai.chat(&req, None, &cancel).await
            })
            .await?;
        Ok(reply.text.trim().to_string())
    }

    /// Embeds one short text and returns the vector size.
    pub async fn test_embeddings(&self, op: u32) -> Result<u32> {
        let ai = self.embed()?;
        let reply = self
            .run(op, move |cancel| async move {
                ai.embed(&["connection test".to_string()], &cancel).await
            })
            .await?;
        let dims = reply.vectors.first().map(Vec::len).unwrap_or(0);
        if dims == 0 {
            bail!("the provider returned no vector");
        }
        Ok(dims as u32)
    }

    /// Answers `question` from the notes, streaming into `sink`. Returns at once.
    pub fn ask(
        &self,
        search: &SearchService,
        op: u32,
        question: String,
        sink: StreamSink<AiAskEvent>,
    ) -> Result<()> {
        let out = sink.clone();
        let started = self.ask_with(search, op, question, move |e| {
            let _ = out.add(e);
        });
        if let Err(e) = started {
            locked(&self.ops).remove(&op);
            let _ = sink.add(AiAskEvent {
                done: true,
                error: Some(format!("{e:#}")),
                ..Default::default()
            });
        }
        Ok(())
    }

    #[frb(ignore)]
    fn ask_with(
        &self,
        search: &SearchService,
        op: u32,
        question: String,
        emit: impl Fn(AiAskEvent) + Send + Sync + 'static,
    ) -> Result<()> {
        let ai = self.chat()?;
        let embed = locked(&self.state).embed.clone();
        let keys = locked(&self.state).keys.clone();
        let cancel = self.begin(op);
        let opts = AskOptions::default();
        let limit = opts.max_blocks;

        // Semantic retrieval only when vectors exist for the configured model.
        let mut warning = None;
        let mut vector = None;
        if let Some(embed) = &embed {
            let model = embed.embed_model_id()?;
            let indexed = search.with(|s, g| {
                let (pages, blocks) = s.vector_counts(g, &model)?;
                Ok(pages + blocks > 0)
            })?;
            if indexed {
                let reply = self
                    .runtime()
                    .block_on(embed.embed(std::slice::from_ref(&question), &cancel));
                match reply.map(|r| r.vectors.into_iter().next()) {
                    Ok(Some(v)) => vector = Some((model, v)),
                    Ok(None) => warning = Some("The embeddings provider returned no vector".into()),
                    Err(synapse_ai::Error::Cancelled) => {}
                    Err(e) => warning = Some(scrub(format!("Semantic search failed: {e}"), &keys)),
                }
            }
        }
        let ids = retrieve(
            search,
            &question,
            vector.as_ref().map(|(m, v)| (m.as_str(), v.as_slice())),
            limit,
        )?;
        let job = features::ask_graph(&locked(&self.graph), &question, &|_| ids.clone(), &opts)?;

        let graph = self.graph.clone();
        let ops = self.ops.clone();
        self.runtime().spawn(async move {
            let mut sink = |t: &str| {
                emit(AiAskEvent {
                    delta: t.to_string(),
                    ..Default::default()
                })
            };
            let out = job.run(&ai, Some(&mut sink), &cancel).await;
            locked(&ops).remove(&op);
            let mut end = AiAskEvent {
                done: true,
                warning,
                ..Default::default()
            };
            match out.map_err(anyhow::Error::from).and_then(|o| {
                let cited = citations(&locked(&graph), &o.value.citations)?;
                Ok((cited, o.value.context.len(), o.usage))
            }) {
                Ok((cited, notes, usage)) => {
                    end.citations = cited;
                    end.context_notes = notes as u32;
                    end.tokens = usage.into();
                }
                Err(_) if cancel.is_cancelled() => end.cancelled = true,
                Err(e) => end.error = Some(scrub(e.to_string(), &keys)),
            }
            emit(end);
        });
        Ok(())
    }

    /// Markdown recap of the journals in `[from, to]`; empty text when they have no notes.
    pub async fn summarize(&self, op: u32, from: String, to: String) -> Result<AiText> {
        let ai = self.chat()?;
        let job = features::summarize_journal(
            &locked(&self.graph),
            parse_date(&from)?,
            parse_date(&to)?,
        )?;
        let out = self
            .run(op, move |cancel| async move {
                job.run(&ai, None, &cancel).await
            })
            .await?;
        Ok(AiText {
            text: out.value,
            tokens: out.usage.into(),
        })
    }

    pub async fn suggest(&self, op: u32, page_id: String) -> Result<AiSuggestions> {
        let ai = self.chat()?;
        let job = features::suggest_links_and_tags(&locked(&self.graph), parse_id(&page_id)?)?;
        let out = self
            .run(op, move |cancel| async move {
                job.run(&ai, None, &cancel).await
            })
            .await?;
        Ok(AiSuggestions {
            links: out
                .value
                .links
                .into_iter()
                .map(|l| AiLink {
                    target: l.target,
                    reason: l.reason,
                    exists: l.exists,
                    block_id: l.block.map(|b| b.to_string()),
                })
                .collect(),
            tags: out
                .value
                .tags
                .into_iter()
                .map(|t| AiTag {
                    tag: t.tag,
                    reason: t.reason,
                })
                .collect(),
            tokens: out.usage.into(),
        })
    }

    /// Adds `[[target]]` to the page: in place of its first plain mention in `block_id`, else
    /// at the end of that block, else (no block) as a new block at the end of the page.
    pub fn apply_link(
        &self,
        page_id: String,
        block_id: Option<String>,
        target: String,
    ) -> Result<()> {
        let g = locked(&self.graph);
        let link = format!("[[{target}]]");
        let Some(id) = block_id else {
            g.insert_block(parse_id(&page_id)?, Placement::LastChildOf(None), &link)?;
            return Ok(());
        };
        let id = parse_id(&id)?;
        let text = g
            .get_block(id)?
            .context("the block no longer exists")?
            .content;
        if text.to_lowercase().contains(&link.to_lowercase()) {
            return Ok(());
        }
        let matcher = LinkMatcher::from_titles(vec![(target.clone(), uuid::Uuid::nil(), false)]);
        let new = match matcher.find(&text).first() {
            Some(m) => format!("{}{link}{}", &text[..m.span.start], &text[m.span.end..]),
            None => format!("{} {link}", text.trim_end()),
        };
        g.update_block(id, &new)?;
        Ok(())
    }

    /// Tasks found in a block and its children; nothing is written.
    pub async fn extract_tasks(&self, op: u32, block_id: String) -> Result<AiTasks> {
        let ai = self.chat()?;
        let job = features::extract_tasks(&locked(&self.graph), parse_id(&block_id)?)?;
        let out = self
            .run(op, move |cancel| async move {
                job.run(&ai, None, &cancel).await
            })
            .await?;
        Ok(AiTasks {
            tasks: out
                .value
                .into_iter()
                .map(|t| AiTask {
                    text: t.text,
                    due: t.due.map(journal_title),
                    priority: t.priority.map(String::from),
                })
                .collect(),
            tokens: out.usage.into(),
        })
    }

    /// Inserts the accepted tasks as `TODO` children of the block.
    pub fn insert_tasks(&self, block_id: String, tasks: Vec<AiTask>) -> Result<()> {
        let tasks = tasks
            .into_iter()
            .map(|t| {
                Ok(TaskSuggestion {
                    due: t.due.as_deref().map(parse_date).transpose()?,
                    priority: t.priority.and_then(|p| p.chars().next()),
                    text: t.text,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        features::insert_tasks(&locked(&self.graph), parse_id(&block_id)?, &tasks)?;
        Ok(())
    }

    /// Proposes a note from the seven journals starting at `week_start`; nothing is written.
    pub async fn consolidate(&self, op: u32, week_start: String) -> Result<AiConsolidation> {
        let ai = self.chat()?;
        let job = features::consolidate_week(&locked(&self.graph), parse_date(&week_start)?)?;
        let out = self
            .run(op, move |cancel| async move {
                job.run(&ai, None, &cancel).await
            })
            .await?;
        Ok(AiConsolidation {
            proposal: out.value.map(|p| AiProposal {
                title: p.title,
                blocks: p.blocks,
                tags: p.tags,
                sources: p.sources.iter().map(ToString::to_string).collect(),
            }),
            tokens: out.usage.into(),
        })
    }

    /// Creates the page of an accepted proposal and returns its id. Fails if a page with that
    /// title exists.
    pub fn apply_proposal(&self, proposal: AiProposal) -> Result<String> {
        let title = proposal.title.trim().to_string();
        if title.is_empty() {
            bail!("the note needs a title");
        }
        let g = locked(&self.graph);
        if g.page_by_title(&title)?.is_some() {
            bail!("a page named {title:?} already exists; change the title");
        }
        let sources = proposal
            .sources
            .iter()
            .map(|s| parse_id(s))
            .collect::<Result<HashSet<_>>>()?;
        let page = features::apply_proposal(
            &g,
            &NoteProposal {
                title,
                blocks: proposal.blocks,
                tags: proposal.tags,
                sources: sources.into_iter().collect(),
            },
        )?;
        Ok(page.to_string())
    }

    /// Proposes a new text for one block; nothing is written.
    pub async fn rewrite(
        &self,
        op: u32,
        block_id: String,
        instruction: String,
    ) -> Result<AiRewrite> {
        let ai = self.chat()?;
        let job =
            features::rewrite_block(&locked(&self.graph), parse_id(&block_id)?, &instruction)?;
        let out = self
            .run(op, move |cancel| async move {
                job.run(&ai, None, &cancel).await
            })
            .await?;
        Ok(AiRewrite {
            original: out.value.original,
            text: out.value.text,
            tokens: out.usage.into(),
        })
    }

    /// Applies an accepted rewrite, unless the block changed since it was proposed.
    pub fn apply_rewrite(&self, block_id: String, original: String, text: String) -> Result<()> {
        let g = locked(&self.graph);
        let id = parse_id(&block_id)?;
        let current = g.get_block(id)?.context("the block no longer exists")?;
        if current.content != original {
            bail!("the block changed since the proposal; ask again");
        }
        g.update_block(id, &text)?;
        Ok(())
    }

    /// State of the semantic index for the configured embeddings model.
    pub fn index_status(&self, search: &SearchService) -> Result<AiIndexStatus> {
        let model = self.embed()?.embed_model_id()?;
        freshen(search)?;
        search.with(|s, g| {
            let (pages, blocks) = s.vector_counts(g, &model)?;
            let pending = s.pending_embeddings(g, &model, PENDING_CAP)?.len();
            Ok(AiIndexStatus {
                pages: pages as u32,
                blocks: blocks as u32,
                pending: pending as u32,
                model,
            })
        })
    }

    /// Embeds and stores the next batch of pending notes, sending their text to the embeddings
    /// provider. Returns how many were stored; 0 means the index is up to date.
    pub async fn index_batch(&self, search: &SearchService, op: u32) -> Result<u32> {
        let ai = self.embed()?;
        let model = ai.embed_model_id()?;
        freshen(search)?;
        let pending = search.with(|s, g| Ok(s.pending_embeddings(g, &model, EMBED_BATCH)?))?;
        if pending.is_empty() {
            return Ok(0);
        }
        let texts: Vec<String> = pending.iter().map(|p| p.text.clone()).collect();
        let reply = self
            .run(
                op,
                move |cancel| async move { ai.embed(&texts, &cancel).await },
            )
            .await?;
        if reply.vectors.len() != pending.len() {
            bail!(
                "the provider returned {} vectors for {} texts",
                reply.vectors.len(),
                pending.len()
            );
        }
        let items: Vec<_> = pending.into_iter().zip(reply.vectors).collect();
        search.with(|s, g| Ok(s.store_embeddings(g, &model, &items)?))?;
        Ok(items.len() as u32)
    }

    /// Whether notes have been embedded with the configured model, so that semantic search
    /// and related pages have something to compare against.
    pub fn has_vectors(&self, search: &SearchService) -> Result<bool> {
        let Some(embed) = locked(&self.state).embed.clone() else {
            return Ok(false);
        };
        let model = embed.embed_model_id()?;
        search.with(|s, g| {
            let (pages, blocks) = s.vector_counts(g, &model)?;
            Ok(pages + blocks > 0)
        })
    }

    /// Full-text and semantic search fused. Sends `query` to the embeddings provider.
    pub async fn semantic_search(
        &self,
        search: &SearchService,
        op: u32,
        query: String,
        options: NoteSearchOptions,
        limit: u32,
    ) -> Result<NoteSearchResults> {
        let ai = self.embed()?;
        let model = ai.embed_model_id()?;
        let text = vec![query.clone()];
        let reply = self
            .run(
                op,
                move |cancel| async move { ai.embed(&text, &cancel).await },
            )
            .await?;
        let vector = reply
            .vectors
            .first()
            .context("the provider returned no vector")?;
        search.search_with_vector(&query, options, limit, Some((&model, vector)))
    }

    /// Pages whose title is close in meaning to an indexed block and are not linked from it.
    /// Uses stored vectors only: nothing is sent.
    pub fn related_pages_for_block(
        &self,
        search: &SearchService,
        block_id: String,
    ) -> Result<Vec<AiLink>> {
        let model = self.embed()?.embed_model_id()?;
        let id = parse_id(&block_id)?;
        search.with(|s, g| {
            let mut out = Vec::new();
            for hit in s.semantic_suggestions(g, &model, id, 8, RELATED)? {
                if let Some(page) = g.get_page(hit.target_page)? {
                    out.push(AiLink {
                        target: page.title,
                        reason: format!("{:.0} % similar", hit.score * 100.0),
                        exists: true,
                        block_id: Some(block_id.clone()),
                    });
                }
            }
            Ok(out)
        })
    }

    fn chat(&self) -> Result<AiClient> {
        locked(&self.state)
            .chat
            .clone()
            .ok_or_else(|| anyhow!("no AI provider is configured"))
    }

    fn embed(&self) -> Result<AiClient> {
        locked(&self.state)
            .embed
            .clone()
            .ok_or_else(|| anyhow!("no embeddings provider is configured"))
    }

    fn runtime(&self) -> &tokio::runtime::Runtime {
        self.runtime.as_ref().expect("runtime alive")
    }

    fn begin(&self, op: u32) -> CancellationToken {
        locked(&self.ops).entry(op).or_default().clone()
    }

    /// Runs a network call on the service runtime under the cancellation token of `op`.
    async fn run<T, F>(&self, op: u32, call: impl FnOnce(CancellationToken) -> F) -> Result<T>
    where
        T: Send + 'static,
        F: Future<Output = synapse_ai::Result<T>> + Send + 'static,
    {
        let task = self.runtime().spawn(call(self.begin(op)));
        let out = task.await;
        locked(&self.ops).remove(&op);
        out.context("the AI task stopped")?
            .map_err(|e| anyhow!(scrub(e.to_string(), &locked(&self.state).keys)))
    }
}

#[cfg(test)]
mod tests;
