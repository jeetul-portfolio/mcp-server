//! MCP tool surface. Handlers only parse input, call the [`PortfolioApi`] port and map
//! the result; all business rules live in portfolio core.

use crate::application::{AppError, PortfolioApi};
use crate::domain::{id_or_slug, validate_id, validate_ids, validate_page, Entity, Op, Slug};
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ServerCapabilities, ServerConfig};
use rmcp::{tool, tool_handler, tool_router, ServerHandler};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;

mod series;

// ---- input schemas -------------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
pub struct IdInput {
    /// Record id (positive integer).
    pub id: u64,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ListInput {
    /// 1-based page number (default 1).
    pub page: Option<u32>,
    /// Page size, 1-500 (core applies a per-entity default).
    pub page_size: Option<u32>,
    /// Free-text filter.
    pub search: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CategoryListInput {
    pub page: Option<u32>,
    pub page_size: Option<u32>,
    pub search: Option<String>,
    /// Include each category's skills (only categories that have skills).
    pub include_skills: Option<bool>,
    /// Only categories with published articles, each with `articleCount`.
    pub has_articles: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArticleListInput {
    pub page: Option<u32>,
    pub page_size: Option<u32>,
    pub search: Option<String>,
    /// Filter by a single tag name.
    pub tag: Option<String>,
    /// Only articles in this category (category slug).
    pub category: Option<String>,
    /// Only articles in this series (series slug; drafts' series only with includeDrafts=true).
    pub series: Option<String>,
    /// Include draft articles (default false).
    pub include_drafts: Option<bool>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ReferenceType {
    Article,
    Experience,
    Project,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SkillReference {
    #[serde(rename = "type")]
    pub kind: ReferenceType,
    /// Id of the referenced article/experience/project.
    pub reference_id: u64,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NewSkill {
    /// Skill name (1-255 chars).
    pub name: String,
    pub category_ids: Option<Vec<u64>>,
    /// e.g. Beginner, Intermediate, Expert (max 50 chars; default Beginner).
    pub level: Option<String>,
    pub notes: Option<String>,
    pub sort_order: Option<u32>,
    pub references: Option<Vec<SkillReference>>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SkillPatch {
    pub name: Option<String>,
    pub category_ids: Option<Vec<u64>>,
    pub level: Option<String>,
    pub notes: Option<String>,
    pub sort_order: Option<u32>,
    pub references: Option<Vec<SkillReference>>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NewCategory {
    /// Category name (1-100 chars, unique).
    pub name: String,
    /// Unique URL slug (lowercase-hyphenated, max 120). Generated from the name when omitted.
    pub slug: Option<String>,
    pub description: Option<String>,
    pub sort_order: Option<u32>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CategoryPatch {
    pub name: Option<String>,
    /// New unique slug. Renaming does not change the slug; only this field does.
    pub slug: Option<String>,
    pub description: Option<String>,
    pub sort_order: Option<u32>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NewArticle {
    /// Title (1-255 chars).
    pub title: String,
    /// Article body (markdown/HTML as used by the site). `##tag` mentions also become tags.
    pub content: String,
    /// Author display name (1-120 chars). Required by core.
    pub author_name: String,
    /// Up to 50 tag names (1-80 chars each); names differing only in case/spacing are merged.
    pub tags: Option<Vec<String>>,
    /// Category ids (unique, up to 50); all must exist.
    pub category_ids: Option<Vec<u64>>,
    pub excerpt: Option<String>,
    /// Absolute URL.
    pub cover_image: Option<String>,
    /// Absolute URL.
    pub author_avatar: Option<String>,
    /// `draft` (default) or `published`.
    pub status: Option<PublishStatus>,
    /// ISO-8601 timestamp.
    pub published_at: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArticlePatch {
    pub title: Option<String>,
    pub content: Option<String>,
    /// Replaces the whole tag list (up to 50 names, 1-80 chars each).
    pub tags: Option<Vec<String>>,
    /// Replaces the whole category set (ids, up to 50). Use [] to clear.
    pub category_ids: Option<Vec<u64>>,
    pub excerpt: Option<String>,
    pub cover_image: Option<String>,
    /// Author display name (1-120 chars); cannot be cleared.
    pub author_name: Option<String>,
    pub author_avatar: Option<String>,
    pub status: Option<PublishStatus>,
    pub published_at: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PublishStatus {
    Draft,
    Published,
}

impl PublishStatus {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            PublishStatus::Draft => "draft",
            PublishStatus::Published => "published",
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct IdOrSlugInput {
    /// Record id. Provide exactly one of id or slug.
    pub id: Option<u64>,
    /// Record slug (lowercase letters/digits separated by hyphens).
    pub slug: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ReorderInput {
    /// Record ids in the desired order (unique); each gets sortOrder = its position.
    pub ids: Vec<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExperienceListInput {
    pub page: Option<u32>,
    pub page_size: Option<u32>,
    pub search: Option<String>,
    /// Only records with this status (default: all, including drafts).
    pub status: Option<PublishStatus>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectListInput {
    pub page: Option<u32>,
    pub page_size: Option<u32>,
    pub search: Option<String>,
    /// Only records with this status (default: all, including drafts).
    pub status: Option<PublishStatus>,
    pub featured: Option<bool>,
    /// Filter by a single tag name.
    pub tag: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ExperienceLink {
    pub label: String,
    /// Absolute http(s) URL.
    pub url: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ProjectLinkType {
    Repository,
    Demo,
    Documentation,
    Other,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ProjectLink {
    /// repository = source code, demo = live site/app, documentation = docs, other = anything else.
    #[serde(rename = "type")]
    pub kind: ProjectLinkType,
    /// Specific name shown on the page, e.g. "Backend (Go)" or "Staging".
    pub label: String,
    /// Absolute http(s) URL.
    pub url: String,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ProjectImage {
    /// Absolute http(s) URL.
    pub url: String,
    pub alt: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NewExperience {
    /// Job title.
    pub role: String,
    /// Organization name.
    pub company: String,
    /// Generated from role + company when omitted; must be unique.
    pub slug: Option<String>,
    /// Absolute http(s) URL.
    pub company_url: Option<String>,
    /// Absolute http(s) URL.
    pub logo_url: Option<String>,
    pub location: Option<String>,
    /// Free text, max 50 chars (default Full-time).
    pub employment_type: Option<String>,
    /// YYYY-MM-DD.
    pub start_date: Option<String>,
    /// YYYY-MM-DD, on or after startDate; ignored when isCurrent is true.
    pub end_date: Option<String>,
    pub is_current: Option<bool>,
    /// 1-2 sentence plain-text overview of the role.
    pub summary: Option<String>,
    /// Full markdown write-up of the role: scope, team, systems owned, impact (GitHub-flavoured,
    /// ```mermaid supported). Max 100,000 chars.
    pub description: Option<String>,
    pub responsibilities: Option<Vec<String>>,
    pub achievements: Option<Vec<String>>,
    pub technologies: Option<Vec<String>>,
    pub tags: Option<Vec<String>>,
    /// Ids of existing skills.
    pub skill_ids: Option<Vec<u64>>,
    pub links: Option<Vec<ExperienceLink>>,
    pub sort_order: Option<u32>,
    /// `draft` (default) or `published`.
    pub status: Option<PublishStatus>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExperiencePatch {
    pub role: Option<String>,
    pub company: Option<String>,
    pub slug: Option<String>,
    /// Absolute http(s) URL.
    pub company_url: Option<String>,
    /// Absolute http(s) URL.
    pub logo_url: Option<String>,
    pub location: Option<String>,
    pub employment_type: Option<String>,
    /// YYYY-MM-DD.
    pub start_date: Option<String>,
    /// YYYY-MM-DD.
    pub end_date: Option<String>,
    /// true clears endDate.
    pub is_current: Option<bool>,
    pub summary: Option<String>,
    /// Full markdown write-up of the role: scope, team, systems owned, impact (GitHub-flavoured,
    /// ```mermaid supported). Max 100,000 chars.
    pub description: Option<String>,
    pub responsibilities: Option<Vec<String>>,
    pub achievements: Option<Vec<String>>,
    pub technologies: Option<Vec<String>>,
    pub tags: Option<Vec<String>>,
    /// Replaces the whole skill set.
    pub skill_ids: Option<Vec<u64>>,
    pub links: Option<Vec<ExperienceLink>>,
    pub sort_order: Option<u32>,
    pub status: Option<PublishStatus>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NewProject {
    pub title: String,
    /// Generated from title when omitted; must be unique.
    pub slug: Option<String>,
    /// 1-2 sentence plain-text hook for project cards and the page meta description.
    pub summary: Option<String>,
    /// The complete case study as ONE full markdown document (GitHub-flavoured: headings, tables,
    /// task lists, code blocks, ```mermaid diagrams, images). Rendered as the project page body with an
    /// automatic table of contents. Max 100,000 chars.
    pub description: Option<String>,
    /// Optional extra markdown section shown after the case study; omit when `description` covers it.
    pub problem: Option<String>,
    /// Optional extra markdown section shown after the case study; omit when `description` covers it.
    pub solution: Option<String>,
    /// Optional extra markdown section shown after the case study; omit when `description` covers it.
    pub technical_decisions: Option<String>,
    /// Optional extra markdown section shown after the case study; omit when `description` covers it.
    pub outcomes: Option<String>,
    pub technologies: Option<Vec<String>>,
    pub tags: Option<Vec<String>>,
    /// Ids of existing skills.
    pub skill_ids: Option<Vec<u64>>,
    /// All external links, up to 20; any number per type (e.g. separate backend and frontend repos,
    /// production and staging demos). Shown on the project page grouped by type. Replaces the whole list.
    pub links: Option<Vec<ProjectLink>>,
    /// Absolute http(s) URL.
    pub cover_image: Option<String>,
    pub images: Option<Vec<ProjectImage>>,
    pub is_featured: Option<bool>,
    pub sort_order: Option<u32>,
    /// `draft` (default) or `published`.
    pub status: Option<PublishStatus>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectPatch {
    pub title: Option<String>,
    pub slug: Option<String>,
    /// 1-2 sentence plain-text hook for project cards and the page meta description.
    pub summary: Option<String>,
    /// The complete case study as ONE full markdown document (GitHub-flavoured: headings, tables,
    /// task lists, code blocks, ```mermaid diagrams, images). Rendered as the project page body with an
    /// automatic table of contents. Max 100,000 chars.
    pub description: Option<String>,
    /// Optional extra markdown section shown after the case study; omit when `description` covers it.
    pub problem: Option<String>,
    /// Optional extra markdown section shown after the case study; omit when `description` covers it.
    pub solution: Option<String>,
    /// Optional extra markdown section shown after the case study; omit when `description` covers it.
    pub technical_decisions: Option<String>,
    /// Optional extra markdown section shown after the case study; omit when `description` covers it.
    pub outcomes: Option<String>,
    pub technologies: Option<Vec<String>>,
    pub tags: Option<Vec<String>>,
    /// Replaces the whole skill set.
    pub skill_ids: Option<Vec<u64>>,
    /// All external links, up to 20; any number per type (e.g. separate backend and frontend repos,
    /// production and staging demos). Shown on the project page grouped by type. Replaces the whole list.
    pub links: Option<Vec<ProjectLink>>,
    /// Absolute http(s) URL.
    pub cover_image: Option<String>,
    pub images: Option<Vec<ProjectImage>>,
    pub is_featured: Option<bool>,
    pub sort_order: Option<u32>,
    pub status: Option<PublishStatus>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NewTag {
    /// Tag name (1-100 chars).
    pub name: String,
    pub group: Option<String>,
    pub color: Option<String>,
    pub description: Option<String>,
    pub is_seo_enabled: Option<bool>,
    pub is_internal: Option<bool>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TagPatch {
    pub name: Option<String>,
    pub group: Option<String>,
    pub color: Option<String>,
    pub description: Option<String>,
    pub is_seo_enabled: Option<bool>,
    pub is_internal: Option<bool>,
}

macro_rules! update_input {
    ($name:ident, $patch:ty) => {
        #[derive(Debug, Deserialize, JsonSchema)]
        pub struct $name {
            /// Id of the record to update.
            pub id: u64,
            /// Only the supplied fields are changed.
            #[serde(flatten)]
            pub patch: $patch,
        }
    };
}
update_input!(UpdateSkillInput, SkillPatch);
update_input!(UpdateCategoryInput, CategoryPatch);
update_input!(UpdateArticleInput, ArticlePatch);
update_input!(UpdateTagInput, TagPatch);
update_input!(UpdateExperienceInput, ExperiencePatch);
update_input!(UpdateProjectInput, ProjectPatch);
update_input!(UpdateSeriesInput, SeriesPatch);

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NewSeries {
    /// Title (1-255 chars).
    pub title: String,
    /// Unique URL slug (lowercase-hyphenated, max 160). Generated from the title when omitted.
    pub slug: Option<String>,
    /// Plain-text/markdown description (max 5000 chars).
    pub description: Option<String>,
    /// Absolute URL.
    pub cover_image: Option<String>,
    pub sort_order: Option<u32>,
    /// `draft` (default) or `published`. Does not affect the series' articles.
    pub status: Option<PublishStatus>,
    pub published_at: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SeriesPatch {
    pub title: Option<String>,
    pub slug: Option<String>,
    pub description: Option<String>,
    pub cover_image: Option<String>,
    pub sort_order: Option<u32>,
    pub status: Option<PublishStatus>,
    pub published_at: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PublishInput {
    pub id: u64,
    /// true to publish, false to move back to draft.
    pub publish: bool,
}

// ---- server --------------------------------------------------------------------

#[derive(Clone)]
pub struct PortfolioServer {
    api: Arc<dyn PortfolioApi>,
    tool_router: ToolRouter<Self>,
}

/// Serializes input, dropping unset (null) top-level fields so core only sees what was supplied.
fn to_body<T: Serialize>(v: &T) -> Result<Value, AppError> {
    match serde_json::to_value(v).map_err(|_| AppError::Internal)? {
        Value::Object(map) => Ok(Value::Object(
            map.into_iter().filter(|(_, v)| !v.is_null()).collect(),
        )),
        other => Ok(other),
    }
}

fn list_query(
    page: Option<u32>,
    page_size: Option<u32>,
    search: Option<String>,
    mut extra: Vec<(&'static str, String)>,
) -> Result<Vec<(&'static str, String)>, AppError> {
    validate_page(page, page_size).map_err(AppError::Invalid)?;
    if let Some(p) = page {
        extra.push(("page", p.to_string()));
    }
    if let Some(s) = page_size {
        extra.push(("pageSize", s.to_string()));
    }
    if let Some(s) = search {
        extra.push(("search", s));
    }
    Ok(extra)
}

impl PortfolioServer {
    pub fn new(api: Arc<dyn PortfolioApi>) -> Self {
        Self {
            api,
            tool_router: Self::tool_router() + Self::series_tool_router(),
        }
    }

    async fn run(&self, op: Result<Op, AppError>) -> CallToolResult {
        let result = match op {
            Ok(op) => self.api.execute(op).await,
            Err(e) => Err(e),
        };
        match result {
            Ok(data) => CallToolResult::structured(json!({ "data": data })),
            Err(e) => CallToolResult::structured_error(json!({
                "error": e.code(),
                "message": e.to_string(),
            })),
        }
    }

    fn get(entity: Entity, id: u64) -> Result<Op, AppError> {
        Ok(Op::Get {
            entity,
            id: validate_id(id).map_err(AppError::Invalid)?,
        })
    }
    fn delete(entity: Entity, id: u64) -> Result<Op, AppError> {
        Ok(Op::Delete {
            entity,
            id: validate_id(id).map_err(AppError::Invalid)?,
        })
    }
    fn create<T: Serialize>(entity: Entity, body: &T) -> Result<Op, AppError> {
        Ok(Op::Create {
            entity,
            body: to_body(body)?,
        })
    }
    fn update<T: Serialize>(entity: Entity, id: u64, patch: &T) -> Result<Op, AppError> {
        let id = validate_id(id).map_err(AppError::Invalid)?;
        let body = to_body(patch)?;
        if body.as_object().is_some_and(|o| o.is_empty()) {
            return Err(AppError::Invalid(
                "provide at least one field to update".into(),
            ));
        }
        Ok(Op::Update { entity, id, body })
    }
    fn get_by(entity: Entity, i: IdOrSlugInput) -> Result<Op, AppError> {
        id_or_slug(entity, i.id, i.slug.as_deref()).map_err(AppError::Invalid)
    }
    fn set_published(entity: Entity, i: PublishInput) -> Result<Op, AppError> {
        Ok(Op::SetPublished {
            entity,
            id: validate_id(i.id).map_err(AppError::Invalid)?,
            publish: i.publish,
        })
    }
    fn reorder(entity: Entity, i: ReorderInput) -> Result<Op, AppError> {
        Ok(Op::Reorder {
            entity,
            ids: validate_ids(i.ids).map_err(AppError::Invalid)?,
        })
    }
}

#[tool_router]
impl PortfolioServer {
    // ---- skills
    #[tool(
        name = "portfolio_skills_list",
        description = "List skills (paginated, optional search).",
        annotations(read_only_hint = true)
    )]
    async fn skills_list(&self, Parameters(i): Parameters<ListInput>) -> CallToolResult {
        self.run(
            list_query(i.page, i.page_size, i.search, vec![]).map(|query| Op::List {
                entity: Entity::Skill,
                query,
            }),
        )
        .await
    }
    #[tool(
        name = "portfolio_skills_get",
        description = "Get one skill by id, including categories and references.",
        annotations(read_only_hint = true)
    )]
    async fn skills_get(&self, Parameters(i): Parameters<IdInput>) -> CallToolResult {
        self.run(Self::get(Entity::Skill, i.id)).await
    }
    #[tool(
        name = "portfolio_skills_create",
        description = "Create a skill. Core validates the fields and links categories/references."
    )]
    async fn skills_create(&self, Parameters(i): Parameters<NewSkill>) -> CallToolResult {
        self.run(Self::create(Entity::Skill, &i)).await
    }
    #[tool(
        name = "portfolio_skills_update",
        description = "Update a skill by id. Only supplied fields change; supplying categoryIds/references replaces the whole set.",
        annotations(idempotent_hint = true)
    )]
    async fn skills_update(&self, Parameters(i): Parameters<UpdateSkillInput>) -> CallToolResult {
        self.run(Self::update(Entity::Skill, i.id, &i.patch)).await
    }
    #[tool(
        name = "portfolio_skills_delete",
        description = "Permanently delete a skill by id.",
        annotations(destructive_hint = true)
    )]
    async fn skills_delete(&self, Parameters(i): Parameters<IdInput>) -> CallToolResult {
        self.run(Self::delete(Entity::Skill, i.id)).await
    }

    // ---- categories
    #[tool(
        name = "portfolio_categories_list",
        description = "List categories (paginated, optional search). Categories group skills and classify articles; \
            use hasArticles=true for article categories with published-article counts.",
        annotations(read_only_hint = true)
    )]
    async fn categories_list(
        &self,
        Parameters(i): Parameters<CategoryListInput>,
    ) -> CallToolResult {
        let extra = [
            i.include_skills.map(|b| ("includeSkills", b.to_string())),
            i.has_articles.map(|b| ("hasArticles", b.to_string())),
        ]
        .into_iter()
        .flatten()
        .collect();
        self.run(
            list_query(i.page, i.page_size, i.search, extra).map(|query| Op::List {
                entity: Entity::Category,
                query,
            }),
        )
        .await
    }
    #[tool(
        name = "portfolio_categories_get",
        description = "Get one category by id or slug.",
        annotations(read_only_hint = true)
    )]
    async fn categories_get(&self, Parameters(i): Parameters<IdOrSlugInput>) -> CallToolResult {
        self.run(Self::get_by(Entity::Category, i)).await
    }
    #[tool(
        name = "portfolio_categories_create",
        description = "Create a category (shared by skills and articles). The slug is generated from the name unless given."
    )]
    async fn categories_create(&self, Parameters(i): Parameters<NewCategory>) -> CallToolResult {
        self.run(Self::create(Entity::Category, &i)).await
    }
    #[tool(
        name = "portfolio_categories_update",
        description = "Update a category by id. Only supplied fields change.",
        annotations(idempotent_hint = true)
    )]
    async fn categories_update(
        &self,
        Parameters(i): Parameters<UpdateCategoryInput>,
    ) -> CallToolResult {
        self.run(Self::update(Entity::Category, i.id, &i.patch))
            .await
    }
    #[tool(
        name = "portfolio_categories_delete",
        description = "Permanently delete a category by id. Its skill and article links are removed; the skills and articles are kept.",
        annotations(destructive_hint = true)
    )]
    async fn categories_delete(&self, Parameters(i): Parameters<IdInput>) -> CallToolResult {
        self.run(Self::delete(Entity::Category, i.id)).await
    }

    // ---- articles
    #[tool(
        name = "portfolio_articles_list",
        description = "List articles (paginated; drafts excluded unless includeDrafts=true). Filter by tag, \
            category slug or series slug. For a series in reading order use portfolio_series_get.",
        annotations(read_only_hint = true)
    )]
    async fn articles_list(&self, Parameters(i): Parameters<ArticleListInput>) -> CallToolResult {
        let mut extra = Vec::new();
        if let Some(t) = i.tag {
            extra.push(("tag", t));
        }
        if let Some(d) = i.include_drafts {
            extra.push(("includeDrafts", d.to_string()));
        }
        let slugs = [("category", i.category), ("series", i.series)]
            .into_iter()
            .filter_map(|(key, value)| {
                value.map(|v| Slug::parse(&v).map(|s| (key, s.as_str().to_owned())))
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(AppError::Invalid);
        let op = slugs.and_then(|slugs| {
            extra.extend(slugs);
            list_query(i.page, i.page_size, i.search, extra)
        });
        self.run(op.map(|query| Op::List {
            entity: Entity::Article,
            query,
        }))
        .await
    }
    #[tool(
        name = "portfolio_articles_get",
        description = "Get one article by id.",
        annotations(read_only_hint = true)
    )]
    async fn articles_get(&self, Parameters(i): Parameters<IdInput>) -> CallToolResult {
        self.run(Self::get(Entity::Article, i.id)).await
    }
    #[tool(
        name = "portfolio_articles_create",
        description = "Create an article (draft by default). Requires title, content and authorName."
    )]
    async fn articles_create(&self, Parameters(i): Parameters<NewArticle>) -> CallToolResult {
        self.run(Self::create(Entity::Article, &i)).await
    }
    #[tool(
        name = "portfolio_articles_update",
        description = "Update an article by id. Only supplied fields change.",
        annotations(idempotent_hint = true)
    )]
    async fn articles_update(
        &self,
        Parameters(i): Parameters<UpdateArticleInput>,
    ) -> CallToolResult {
        self.run(Self::update(Entity::Article, i.id, &i.patch))
            .await
    }
    #[tool(
        name = "portfolio_articles_set_published",
        description = "Publish or unpublish an article by id.",
        annotations(idempotent_hint = true)
    )]
    async fn articles_set_published(
        &self,
        Parameters(i): Parameters<PublishInput>,
    ) -> CallToolResult {
        self.run(Self::set_published(Entity::Article, i)).await
    }
    #[tool(
        name = "portfolio_articles_delete",
        description = "Permanently delete an article by id.",
        annotations(destructive_hint = true)
    )]
    async fn articles_delete(&self, Parameters(i): Parameters<IdInput>) -> CallToolResult {
        self.run(Self::delete(Entity::Article, i.id)).await
    }

    // ---- tags
    #[tool(
        name = "portfolio_tags_list",
        description = "List tags (paginated, optional search).",
        annotations(read_only_hint = true)
    )]
    async fn tags_list(&self, Parameters(i): Parameters<ListInput>) -> CallToolResult {
        self.run(
            list_query(i.page, i.page_size, i.search, vec![]).map(|query| Op::List {
                entity: Entity::Tag,
                query,
            }),
        )
        .await
    }
    #[tool(
        name = "portfolio_tags_get",
        description = "Get one tag by id.",
        annotations(read_only_hint = true)
    )]
    async fn tags_get(&self, Parameters(i): Parameters<IdInput>) -> CallToolResult {
        self.run(Self::get(Entity::Tag, i.id)).await
    }
    #[tool(name = "portfolio_tags_create", description = "Create a tag.")]
    async fn tags_create(&self, Parameters(i): Parameters<NewTag>) -> CallToolResult {
        self.run(Self::create(Entity::Tag, &i)).await
    }
    #[tool(
        name = "portfolio_tags_update",
        description = "Update a tag by id. Only supplied fields change.",
        annotations(idempotent_hint = true)
    )]
    async fn tags_update(&self, Parameters(i): Parameters<UpdateTagInput>) -> CallToolResult {
        self.run(Self::update(Entity::Tag, i.id, &i.patch)).await
    }
    #[tool(
        name = "portfolio_tags_delete",
        description = "Permanently delete a tag by id.",
        annotations(destructive_hint = true)
    )]
    async fn tags_delete(&self, Parameters(i): Parameters<IdInput>) -> CallToolResult {
        self.run(Self::delete(Entity::Tag, i.id)).await
    }

    // ---- experiences
    #[tool(
        name = "portfolio_experiences_list",
        description = "List work experiences, including drafts (paginated, optional search/status).",
        annotations(read_only_hint = true)
    )]
    async fn experiences_list(
        &self,
        Parameters(i): Parameters<ExperienceListInput>,
    ) -> CallToolResult {
        let extra = i
            .status
            .map(|s| ("status", s.as_str().to_owned()))
            .into_iter()
            .collect();
        self.run(
            list_query(i.page, i.page_size, i.search, extra).map(|query| Op::List {
                entity: Entity::Experience,
                query,
            }),
        )
        .await
    }
    #[tool(
        name = "portfolio_experiences_get",
        description = "Get one experience by id or slug (drafts included).",
        annotations(read_only_hint = true)
    )]
    async fn experiences_get(&self, Parameters(i): Parameters<IdOrSlugInput>) -> CallToolResult {
        self.run(Self::get_by(Entity::Experience, i)).await
    }
    #[tool(
        name = "portfolio_experiences_create",
        description = "Create a work experience (draft by default). Requires role and company. \
            Fill it in full detail, not a stub: dates, employmentType, location, a 1-2 sentence summary, \
            a complete markdown description, concrete responsibilities and achievements (with real \
            metrics), technologies, tags and skillIds. Use only facts the user gave; ask for missing \
            details instead of inventing them."
    )]
    async fn experiences_create(&self, Parameters(i): Parameters<NewExperience>) -> CallToolResult {
        self.run(Self::create(Entity::Experience, &i)).await
    }
    #[tool(
        name = "portfolio_experiences_update",
        description = "Update an experience by id. Only supplied fields change; supplied arrays replace the whole list, \
            so send the complete updated list. To revise the description, send the full rewritten \
            markdown (it replaces the whole text), never a fragment. Keep the same level of detail.",
        annotations(idempotent_hint = true)
    )]
    async fn experiences_update(
        &self,
        Parameters(i): Parameters<UpdateExperienceInput>,
    ) -> CallToolResult {
        self.run(Self::update(Entity::Experience, i.id, &i.patch))
            .await
    }
    #[tool(
        name = "portfolio_experiences_set_published",
        description = "Publish or unpublish an experience by id.",
        annotations(idempotent_hint = true)
    )]
    async fn experiences_set_published(
        &self,
        Parameters(i): Parameters<PublishInput>,
    ) -> CallToolResult {
        self.run(Self::set_published(Entity::Experience, i)).await
    }
    #[tool(
        name = "portfolio_experiences_reorder",
        description = "Set the display order of experiences.",
        annotations(idempotent_hint = true)
    )]
    async fn experiences_reorder(&self, Parameters(i): Parameters<ReorderInput>) -> CallToolResult {
        self.run(Self::reorder(Entity::Experience, i)).await
    }
    #[tool(
        name = "portfolio_experiences_delete",
        description = "Permanently delete an experience by id.",
        annotations(destructive_hint = true)
    )]
    async fn experiences_delete(&self, Parameters(i): Parameters<IdInput>) -> CallToolResult {
        self.run(Self::delete(Entity::Experience, i.id)).await
    }

    // ---- projects
    #[tool(
        name = "portfolio_projects_list",
        description = "List projects, including drafts (paginated, optional search/status/featured/tag).",
        annotations(read_only_hint = true)
    )]
    async fn projects_list(&self, Parameters(i): Parameters<ProjectListInput>) -> CallToolResult {
        let mut extra = Vec::new();
        if let Some(s) = i.status {
            extra.push(("status", s.as_str().to_owned()));
        }
        if let Some(f) = i.featured {
            extra.push(("featured", f.to_string()));
        }
        if let Some(t) = i.tag {
            extra.push(("tag", t));
        }
        self.run(
            list_query(i.page, i.page_size, i.search, extra).map(|query| Op::List {
                entity: Entity::Project,
                query,
            }),
        )
        .await
    }
    #[tool(
        name = "portfolio_projects_get",
        description = "Get one project by id or slug (drafts included).",
        annotations(read_only_hint = true)
    )]
    async fn projects_get(&self, Parameters(i): Parameters<IdOrSlugInput>) -> CallToolResult {
        self.run(Self::get_by(Entity::Project, i)).await
    }
    #[tool(
        name = "portfolio_projects_create",
        description = "Create a project (draft by default). Requires title. Write a fully detailed case study, not an \
            outline: put the complete markdown document in `description` (context, problem, architecture \
            with a ```mermaid diagram, key technical decisions and trade-offs, results with real metrics, \
            lessons learned), plus a 1-2 sentence summary, technologies, tags, skillIds and links. Use \
            only facts the user gave; ask for missing details instead of inventing them."
    )]
    async fn projects_create(&self, Parameters(i): Parameters<NewProject>) -> CallToolResult {
        self.run(Self::create(Entity::Project, &i)).await
    }
    #[tool(
        name = "portfolio_projects_update",
        description = "Update a project by id. Only supplied fields change; supplied arrays replace the whole list, \
            so send the complete updated list. To revise the case study, fetch it first and send the \
            full rewritten markdown `description` (it replaces the whole document), never a fragment or \
            diff. Keep the same level of detail.",
        annotations(idempotent_hint = true)
    )]
    async fn projects_update(
        &self,
        Parameters(i): Parameters<UpdateProjectInput>,
    ) -> CallToolResult {
        self.run(Self::update(Entity::Project, i.id, &i.patch))
            .await
    }
    #[tool(
        name = "portfolio_projects_set_published",
        description = "Publish or unpublish a project by id.",
        annotations(idempotent_hint = true)
    )]
    async fn projects_set_published(
        &self,
        Parameters(i): Parameters<PublishInput>,
    ) -> CallToolResult {
        self.run(Self::set_published(Entity::Project, i)).await
    }
    #[tool(
        name = "portfolio_projects_reorder",
        description = "Set the display order of projects.",
        annotations(idempotent_hint = true)
    )]
    async fn projects_reorder(&self, Parameters(i): Parameters<ReorderInput>) -> CallToolResult {
        self.run(Self::reorder(Entity::Project, i)).await
    }
    #[tool(
        name = "portfolio_projects_delete",
        description = "Permanently delete a project by id.",
        annotations(destructive_hint = true)
    )]
    async fn projects_delete(&self, Parameters(i): Parameters<IdInput>) -> CallToolResult {
        self.run(Self::delete(Entity::Project, i.id)).await
    }

    // ---- resumes (upload of new PDFs is intentionally not exposed: no filesystem access)
    #[tool(
        name = "portfolio_resumes_list",
        description = "List uploaded resumes.",
        annotations(read_only_hint = true)
    )]
    async fn resumes_list(&self) -> CallToolResult {
        self.run(Ok(Op::List {
            entity: Entity::Resume,
            query: vec![],
        }))
        .await
    }
    #[tool(
        name = "portfolio_resumes_get_active",
        description = "Get the currently active resume.",
        annotations(read_only_hint = true)
    )]
    async fn resumes_get_active(&self) -> CallToolResult {
        self.run(Ok(Op::GetActiveResume)).await
    }
    #[tool(
        name = "portfolio_resumes_activate",
        description = "Make a resume the active one by id.",
        annotations(idempotent_hint = true)
    )]
    async fn resumes_activate(&self, Parameters(i): Parameters<IdInput>) -> CallToolResult {
        self.run(
            validate_id(i.id)
                .map_err(AppError::Invalid)
                .map(|id| Op::ActivateResume { id }),
        )
        .await
    }
    #[tool(
        name = "portfolio_resumes_delete",
        description = "Permanently delete a resume by id.",
        annotations(destructive_hint = true)
    )]
    async fn resumes_delete(&self, Parameters(i): Parameters<IdInput>) -> CallToolResult {
        self.run(Self::delete(Entity::Resume, i.id)).await
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for PortfolioServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_instructions(
                "Admin tools for managing portfolio content (skills, categories, articles, series, tags, \
                 experiences, projects, resumes). Article series: an article may belong to several series but \
                 be a numbered part (partNumber) of at most one; other memberships are plain associations. \
                 Publishing a series never publishes its articles, and vice versa. Everything written here is published to a public portfolio: create and \
                 update experiences and projects with full, specific detail (a project's `description` is its \
                 complete markdown case study), use only facts the user supplied, and ask when information \
                 is missing rather than inventing it.",
            )
    }
}
