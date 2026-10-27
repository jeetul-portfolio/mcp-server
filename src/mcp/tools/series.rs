//! Series and article-taxonomy tools. Series CRUD reuses the generic content-record ops;
//! membership, part numbers and article categories map to dedicated core routes, where the
//! invariants (unique part numbers, one sequential series per article) are enforced.

use super::{
    list_query, IdInput, IdOrSlugInput, NewSeries, PortfolioServer, PublishInput, PublishStatus,
    ReorderInput, UpdateSeriesInput,
};
use crate::application::AppError;
use crate::domain::{validate_id, validate_ids, validate_part_number, Entity, Op};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SeriesListInput {
    pub page: Option<u32>,
    pub page_size: Option<u32>,
    pub search: Option<String>,
    /// Only series with this status (default: all, including drafts).
    pub status: Option<PublishStatus>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SetSeriesArticleInput {
    /// Series id.
    pub series_id: u64,
    /// Article id.
    pub article_id: u64,
    /// Omit or null for a plain (unnumbered) association; a positive integer makes the article
    /// that sequential part. Must be unique within the series.
    pub part_number: Option<u32>,
    /// When the article is already a numbered part of another series: true moves it here (the
    /// old membership stays as a plain association); false (default) fails with a conflict.
    pub reassign: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SeriesArticleInput {
    pub series_id: u64,
    pub article_id: u64,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReorderPartsInput {
    pub series_id: u64,
    /// Exactly the series' current sequential parts (article ids), in the new order; they become parts 1..n.
    pub article_ids: Vec<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArticleSeriesInput {
    pub article_id: u64,
    /// true = public view (published series/articles only, draft neighbours skipped).
    /// Default false = admin view including drafts.
    pub published_only: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArticleCategoriesInput {
    pub article_id: u64,
    /// Category ids to add (unique, non-empty). Existing links are kept.
    pub category_ids: Vec<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArticleCategoryInput {
    pub article_id: u64,
    pub category_id: u64,
}

fn ids(series_or_article: u64, other: u64) -> Result<(u64, u64), AppError> {
    Ok((
        validate_id(series_or_article).map_err(AppError::Invalid)?,
        validate_id(other).map_err(AppError::Invalid)?,
    ))
}

#[tool_router(router = series_tool_router, vis = "pub(super)")]
impl PortfolioServer {
    // ---- series
    #[tool(
        name = "portfolio_series_list",
        description = "List article series, including drafts, with articleCount and partCount (paginated, optional search/status).",
        annotations(read_only_hint = true)
    )]
    async fn series_list(&self, Parameters(i): Parameters<SeriesListInput>) -> CallToolResult {
        let extra = i
            .status
            .map(|s| ("status", s.as_str().to_owned()))
            .into_iter()
            .collect();
        self.run(
            list_query(i.page, i.page_size, i.search, extra).map(|query| Op::List {
                entity: Entity::Series,
                query,
            }),
        )
        .await
    }
    #[tool(
        name = "portfolio_series_get",
        description = "Get one series by id or slug with its articles (drafts included): `parts` are the numbered \
            parts ordered by partNumber, `relatedArticles` are plain associations.",
        annotations(read_only_hint = true)
    )]
    async fn series_get(&self, Parameters(i): Parameters<IdOrSlugInput>) -> CallToolResult {
        self.run(Self::get_by(Entity::Series, i)).await
    }
    #[tool(
        name = "portfolio_series_create",
        description = "Create a series (draft by default). Requires title. Add articles afterwards with portfolio_series_set_article."
    )]
    async fn series_create(&self, Parameters(i): Parameters<NewSeries>) -> CallToolResult {
        self.run(Self::create(Entity::Series, &i)).await
    }
    #[tool(
        name = "portfolio_series_update",
        description = "Update a series by id. Only supplied fields change.",
        annotations(idempotent_hint = true)
    )]
    async fn series_update(&self, Parameters(i): Parameters<UpdateSeriesInput>) -> CallToolResult {
        self.run(Self::update(Entity::Series, i.id, &i.patch)).await
    }
    #[tool(
        name = "portfolio_series_set_published",
        description = "Publish or unpublish a series by id. Its articles' publication is not changed.",
        annotations(idempotent_hint = true)
    )]
    async fn series_set_published(
        &self,
        Parameters(i): Parameters<PublishInput>,
    ) -> CallToolResult {
        self.run(Self::set_published(Entity::Series, i)).await
    }
    #[tool(
        name = "portfolio_series_reorder",
        description = "Set the display order of series (not the parts inside a series; use portfolio_series_reorder_parts).",
        annotations(idempotent_hint = true)
    )]
    async fn series_reorder(&self, Parameters(i): Parameters<ReorderInput>) -> CallToolResult {
        self.run(Self::reorder(Entity::Series, i)).await
    }
    #[tool(
        name = "portfolio_series_delete",
        description = "Permanently delete a series by id. Its article memberships are removed; the articles are kept.",
        annotations(destructive_hint = true)
    )]
    async fn series_delete(&self, Parameters(i): Parameters<IdInput>) -> CallToolResult {
        self.run(Self::delete(Entity::Series, i.id)).await
    }

    // ---- series membership
    #[tool(
        name = "portfolio_series_set_article",
        description = "Add an article to a series or change its part number. partNumber omitted/null = plain association; \
            a positive integer = sequential part (unique within the series). An article can be a numbered part of at \
            most one series: if it already is elsewhere this fails with a conflict unless reassign=true.",
        annotations(idempotent_hint = true)
    )]
    async fn series_set_article(
        &self,
        Parameters(i): Parameters<SetSeriesArticleInput>,
    ) -> CallToolResult {
        let op = ids(i.series_id, i.article_id).and_then(|(series_id, article_id)| {
            Ok(Op::AssignSeriesArticle {
                series_id,
                article_id,
                part_number: validate_part_number(i.part_number).map_err(AppError::Invalid)?,
                reassign: i.reassign.unwrap_or(false),
            })
        });
        self.run(op).await
    }
    #[tool(
        name = "portfolio_series_remove_article",
        description = "Remove an article from a series (the article itself is not deleted or unpublished).",
        annotations(destructive_hint = true, idempotent_hint = true)
    )]
    async fn series_remove_article(
        &self,
        Parameters(i): Parameters<SeriesArticleInput>,
    ) -> CallToolResult {
        let op =
            ids(i.series_id, i.article_id).map(|(series_id, article_id)| Op::RemoveSeriesArticle {
                series_id,
                article_id,
            });
        self.run(op).await
    }
    #[tool(
        name = "portfolio_series_reorder_parts",
        description = "Reorder a series' sequential parts. articleIds must list exactly the current numbered parts; \
            they are renumbered 1..n in that order. Get the current parts with portfolio_series_get first.",
        annotations(idempotent_hint = true)
    )]
    async fn series_reorder_parts(
        &self,
        Parameters(i): Parameters<ReorderPartsInput>,
    ) -> CallToolResult {
        let op = validate_id(i.series_id).and_then(|series_id| {
            Ok(Op::ReorderSeriesParts {
                series_id,
                article_ids: validate_ids(i.article_ids)?,
            })
        });
        self.run(op.map_err(AppError::Invalid)).await
    }

    // ---- article taxonomy
    #[tool(
        name = "portfolio_articles_get_series",
        description = "Get an article's series memberships: its sequential series and partNumber (if any) with the \
            previous/next parts, plus all plain associations.",
        annotations(read_only_hint = true)
    )]
    async fn articles_get_series(
        &self,
        Parameters(i): Parameters<ArticleSeriesInput>,
    ) -> CallToolResult {
        let op = validate_id(i.article_id)
            .map_err(AppError::Invalid)
            .map(|article_id| Op::GetArticleSeries {
                article_id,
                published_only: i.published_only.unwrap_or(false),
            });
        self.run(op).await
    }
    #[tool(
        name = "portfolio_articles_add_categories",
        description = "Add categories to an article (existing links are kept, duplicates ignored). To replace the \
            whole set use portfolio_articles_update with categoryIds.",
        annotations(idempotent_hint = true)
    )]
    async fn articles_add_categories(
        &self,
        Parameters(i): Parameters<ArticleCategoriesInput>,
    ) -> CallToolResult {
        let op = validate_id(i.article_id).and_then(|article_id| {
            Ok(Op::AddArticleCategories {
                article_id,
                category_ids: validate_ids(i.category_ids)?,
            })
        });
        self.run(op.map_err(AppError::Invalid)).await
    }
    #[tool(
        name = "portfolio_articles_remove_category",
        description = "Remove one category from an article (the category itself is kept).",
        annotations(destructive_hint = true, idempotent_hint = true)
    )]
    async fn articles_remove_category(
        &self,
        Parameters(i): Parameters<ArticleCategoryInput>,
    ) -> CallToolResult {
        let op = ids(i.article_id, i.category_id).map(|(article_id, category_id)| {
            Op::RemoveArticleCategory {
                article_id,
                category_id,
            }
        });
        self.run(op).await
    }
}
