//! Plain data transferred to the UI. Ids are UUID strings and days are `YYYY-MM-DD`, which
//! keeps the generated Dart side free of extra codecs.

use synapse_core::{Block, Page, journal_title};

/// Page header data.
#[derive(Debug, Clone, PartialEq)]
pub struct PageDto {
    pub id: String,
    pub title: String,
    /// Set for journal pages.
    pub journal_date: Option<String>,
    /// Journal day the page was born in.
    pub origin_journal: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    /// The page is a hub (no blocks; members list instead of an outline).
    pub is_hub: bool,
    /// The page is a hub's template: reached only from its hub.
    pub is_template: bool,
    /// Default type of this hub's notes.
    pub default_type: Option<String>,
    /// Hub description (empty for notes).
    pub description: String,
    /// Tag names (no pages) this page lists, sorted by name; its type implies a tag too.
    pub tags: Vec<String>,
    /// The page's single type ("persona", "lugar"...: a name, not a page); it implies a tag of
    /// the same name.
    pub page_type: Option<String>,
    /// Stored page properties as `key:: value` lines, without the app's own.
    pub properties: Vec<String>,
}

/// Properties the app manages itself and shows in other ways.
const INTERNAL_PROPS: [&str; 3] = ["template", "journal-template", "default-type"];

fn property_lines(props: &synapse_core::Properties, hidden: &[&str]) -> Vec<String> {
    props
        .iter()
        .filter(|(k, _)| !hidden.contains(&k.as_str()))
        .map(|(k, v)| match v.as_str() {
            Some(s) => format!("{k}:: {s}"),
            None => format!("{k}:: {v}"),
        })
        .collect()
}

impl From<&Page> for PageDto {
    fn from(p: &Page) -> Self {
        Self {
            id: p.id.to_string(),
            title: p.title.clone(),
            journal_date: p.journal_date.map(journal_title),
            origin_journal: p.origin_journal.map(journal_title),
            created_at: p.created_at,
            updated_at: p.updated_at,
            is_hub: p.is_hub(),
            is_template: p.is_template(),
            default_type: p.default_type().map(String::from),
            description: p.description.clone(),
            tags: if p.is_hub() {
                Vec::new()
            } else {
                p.tags.clone()
            },
            page_type: p.page_type().map(String::from),
            properties: property_lines(&p.properties, &INTERNAL_PROPS),
        }
    }
}

/// A tag or type of the vocabulary.
#[derive(Debug, Clone, PartialEq)]
pub struct TagDto {
    pub name: String,
    /// Pages using it.
    pub count: u32,
    /// One of the seeded suggestions.
    pub suggested: bool,
    /// Emoji of a type (types only).
    pub icon: Option<String>,
    /// Pages listing it as an explicit tag (tags only).
    pub explicit: u32,
    /// Pages having it as their type (tags only).
    pub typed: u32,
    /// Pages carrying it through their hub (tags only; hub tags cannot be renamed or removed).
    pub from_hub: u32,
}

impl From<synapse_core::TagInfo> for TagDto {
    fn from(t: synapse_core::TagInfo) -> Self {
        Self {
            name: t.name,
            count: t.count,
            suggested: t.suggested,
            icon: t.icon,
            explicit: t.explicit,
            typed: t.typed,
            from_hub: t.from_hub,
        }
    }
}

/// One row of the outline, in pre-order.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockDto {
    pub id: String,
    pub parent_id: Option<String>,
    pub depth: u32,
    pub content: String,
    pub collapsed: bool,
    pub has_children: bool,
    /// Stored block properties as `key:: value` lines (not part of `content`).
    pub properties: Vec<String>,
}

impl BlockDto {
    pub(crate) fn new(depth: usize, b: &Block, has_children: bool) -> Self {
        Self {
            id: b.id.to_string(),
            parent_id: b.parent_id.map(|p| p.to_string()),
            depth: depth as u32,
            content: b.content.clone(),
            collapsed: b.collapsed,
            has_children,
            properties: property_lines(&b.properties, &[]),
        }
    }
}

/// Everything the page view needs in one call.
#[derive(Debug, Clone, PartialEq)]
pub struct PageData {
    pub page: PageDto,
    pub blocks: Vec<BlockDto>,
    pub aliases: Vec<String>,
    /// Previous/next existing journal (journal pages only).
    pub prev_journal: Option<String>,
    pub next_journal: Option<String>,
}

/// Where a block goes, relative to `anchor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceKind {
    After,
    Before,
    /// Last child of `anchor`, or last root block when `anchor` is `None`.
    LastChildOf,
    /// First child of `anchor`, or first root block when `anchor` is `None`.
    FirstChildOf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub kind: PlaceKind,
    pub anchor: Option<String>,
}

/// Blocks of one page referencing the queried page.
#[derive(Debug, Clone, PartialEq)]
pub struct BacklinkGroup {
    pub page_id: String,
    pub page_title: String,
    pub is_journal: bool,
    /// Type of the referencing page (for its icon).
    pub page_type: Option<String>,
    pub blocks: Vec<BlockDto>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PageBrief {
    pub id: String,
    pub title: String,
    pub is_journal: bool,
    pub is_hub: bool,
    /// The page's type (the UI shows its icon next to the title).
    pub page_type: Option<String>,
}

impl From<&Page> for PageBrief {
    fn from(p: &Page) -> Self {
        Self {
            id: p.id.to_string(),
            title: p.title.clone(),
            is_journal: p.is_journal(),
            is_hub: p.is_hub(),
            page_type: p.page_type().map(String::from),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RelatedDto {
    pub page: PageBrief,
    pub score: f32,
}

/// Target of a `((block ref))`.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockRefDto {
    pub id: String,
    pub content: String,
    pub page_id: String,
    pub page_title: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EditDto {
    pub page_id: String,
    pub edits: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TimelineDayDto {
    pub date: String,
    pub journal_id: Option<String>,
    /// Pages born on this day.
    pub created: Vec<String>,
    /// Pages edited on this day.
    pub edited: Vec<EditDto>,
}

/// Timeline slice plus the titles of every page it mentions.
#[derive(Debug, Clone, PartialEq)]
pub struct TimelineDto {
    pub days: Vec<TimelineDayDto>,
    pub pages: Vec<PageBrief>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AssetDto {
    pub hash: String,
    pub size: u64,
    pub mime: Option<String>,
    pub original_name: Option<String>,
}

/// Quick switcher / `[[` autocomplete hit.
#[derive(Debug, Clone, PartialEq)]
pub struct TitleHit {
    pub page_id: String,
    /// The matched title or alias.
    pub title: String,
    pub is_alias: bool,
    /// Type of the page (for its icon).
    pub page_type: Option<String>,
}

/// A block matching a search (`((` autocomplete, quick switcher content results).
#[derive(Debug, Clone, PartialEq)]
pub struct BlockHit {
    pub id: String,
    pub content: String,
    pub page_id: String,
    pub page_title: String,
}

/// Kind codes of [`GraphData::kinds`].
pub mod edge_kind {
    pub const LINK: u8 = 0;
    pub const TAG: u8 = 1;
    pub const PROPERTY: u8 = 2;
    pub const BLOCK_REF: u8 = 3;
    pub const EMBED: u8 = 4;
    /// Unlinked reference: the target's title appears in the source's text.
    pub const MENTION: u8 = 5;
    /// Hebbian association (undirected), weight = decayed synapse strength.
    pub const SYNAPSE: u8 = 6;
    /// Hub membership, hub → member (structural, weight 1).
    pub const CONTAINS: u8 = 7;
    /// A page carrying a tag (page → virtual tag node, weight 1; the tag is listed in the
    /// page's `tags` or implied by one of its `types`). Unlike `TAG` (an inline `#tag` in the
    /// text, a link to a page) it comes from the page's own names.
    pub const TAGGED: u8 = 8;
}

#[derive(Debug, Clone, PartialEq)]
pub struct GraphNode {
    pub id: String,
    pub title: String,
    pub journal_date: Option<String>,
    pub origin_journal: Option<String>,
    pub created_at: i64,
    /// Distinct neighbours over structural edges (links, tags, properties, block refs, hub
    /// membership).
    pub degree: u32,
    /// Distinct pages referencing this one.
    pub backlinks: u32,
    /// Community (Louvain), numbered by size: 0 is the largest.
    pub cluster: u32,
    /// Node index of the tag (page or virtual tag node) this page uses most, if any.
    pub primary_tag: Option<u32>,
    /// The page is a hub (`PageKind::Hub`).
    pub is_hub: bool,
    /// Node index of the deepest hub containing this page (a hub: itself).
    pub home_hub: Option<u32>,
    /// Tag names of the page, listed or implied by its types, for grouping by tag.
    pub tags: Vec<String>,
    /// A virtual tag node (not a page, no outline): `id` is `tag:<title_key>`, `title` the
    /// display name, `degree` the number of pages carrying the tag.
    pub is_tag: bool,
    /// The page's type (tree labels show its icon; the network view does not).
    pub page_type: Option<String>,
}

/// The whole page-level graph, edges as parallel arrays (cheap to move across the FFI).
/// Edges are directed source → target, except synapses (stored once, `source < target`).
#[derive(Debug, Clone, PartialEq)]
pub struct GraphData {
    pub nodes: Vec<GraphNode>,
    pub sources: Vec<u32>,
    pub targets: Vec<u32>,
    /// See [`edge_kind`].
    pub kinds: Vec<u8>,
    /// Number of references (structural edges) or synapse strength.
    pub weights: Vec<f32>,
    /// Op-log sequence the data was built at.
    pub seq: i64,
}

/// One batch of layout iterations.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutFrame {
    /// `x0, y0, x1, y1, ...`
    pub positions: Vec<f32>,
    /// Remaining "temperature"; the layout is settled when it reaches 0.
    pub alpha: f32,
}

/// A hub (folder-like page) with its members.
#[derive(Debug, Clone, PartialEq)]
pub struct HubDto {
    pub id: String,
    pub title: String,
    pub description: String,
    /// 0 for root hubs, one more per level of nesting.
    pub depth: u32,
    /// Sub-hubs first, then notes, each by title.
    pub members: Vec<PageBrief>,
    /// Ids of the members that are hubs themselves.
    pub sub_hubs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HubsDto {
    /// Sorted by title.
    pub hubs: Vec<HubDto>,
    /// Ids of the hubs that are not a member of any hub, by title.
    pub roots: Vec<String>,
}

/// A level of a namespace (`A/B` under `A`); `id` is `None` when only deeper pages exist.
#[derive(Debug, Clone, PartialEq)]
pub struct NamespaceEntry {
    pub title: String,
    pub id: Option<String>,
}

/// Hub and namespace context of one page.
#[derive(Debug, Clone, PartialEq)]
pub struct PageStructure {
    pub is_hub: bool,
    /// Hub description (empty for notes).
    pub description: String,
    /// Empty unless the page is a hub; sub-hubs first, then notes.
    pub members: Vec<PageBrief>,
    /// Hubs the page belongs to (its own membership list), by title.
    pub in_hubs: Vec<PageBrief>,
    /// Ancestor namespaces from the root: `A`, `A/B` for `A/B/C` (they may not exist).
    pub ns_path: Vec<NamespaceEntry>,
    pub ns_children: Vec<NamespaceEntry>,
}

/// Defaults for the "convert to hub" dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct HubPreviewDto {
    /// Last namespace segment of the title.
    pub suggested_title: String,
    /// First prose block as plain text (<= 280 chars).
    pub suggested_description: String,
    /// Candidate members: pages the outline links or tags (outline order), then pages
    /// referencing the note from properties or tags.
    pub members: Vec<PageBrief>,
    /// Blocks that are prose rather than links (what "keep the outline" would save).
    pub prose_blocks: u32,
    pub blocks: u32,
    /// `"<suggested_title> (notes)"`, for the note receiving the outline.
    pub suggested_note_title: String,
}

/// A page the legacy purge offers to delete.
#[derive(Debug, Clone, PartialEq)]
pub struct LegacyCandidate {
    pub id: String,
    pub title: String,
    pub reason: String,
    pub blocks: u32,
    pub preselected: bool,
}

/// A view a module adds to the sidebar.
#[derive(Debug, Clone, PartialEq)]
pub struct ModuleViewDto {
    pub id: String,
    pub title: String,
    pub icon: Option<String>,
}

/// An installed (or inspected) module.
#[derive(Debug, Clone, PartialEq)]
pub struct ModuleDto {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
    /// `storage`, `crypto`, `clipboard`, `pages:read`, `pages:write`.
    pub permissions: Vec<String>,
    pub views: Vec<ModuleViewDto>,
    /// Block macros (`{{name args}}`) it renders.
    pub macros: Vec<String>,
    /// How often the app sends it a `tick` request, if at all.
    pub tick_seconds: Option<u32>,
    pub enabled: bool,
    /// Size of the module file in bytes.
    pub size: u64,
}

impl ModuleDto {
    pub(crate) fn new(m: &synapse_modules::Manifest, enabled: bool, size: u64) -> Self {
        Self {
            id: m.id.clone(),
            name: m.name.clone(),
            version: m.version.clone(),
            description: m.description.clone(),
            author: m.author.clone(),
            permissions: m
                .permissions
                .iter()
                .map(|p| p.as_str().to_string())
                .collect(),
            views: m
                .views
                .iter()
                .map(|v| ModuleViewDto {
                    id: v.id.clone(),
                    title: v.title.clone(),
                    icon: v.icon.clone(),
                })
                .collect(),
            macros: m.macros.clone(),
            tick_seconds: m.tick_seconds,
            enabled,
            size,
        }
    }
}
