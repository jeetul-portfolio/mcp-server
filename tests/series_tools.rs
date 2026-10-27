mod common;
use axum::http::StatusCode;
use common::*;
use portfolio_mcp::domain::{Entity, Op};
use serde_json::{json, Value};

async fn call_tool(h: &Harness, name: &str, args: Value) -> Value {
    if h.session.lock().unwrap().is_none() {
        h.start_session().await;
    }
    let t = token(&h.keys, KID, json!({}));
    let (s, _, body) = h.rpc(Some(&t), call(name, args)).await;
    assert!(s.is_success(), "{s} {body}");
    parse(&body)
}

fn last_op(h: &Harness) -> Op {
    h.api
        .ops
        .lock()
        .unwrap()
        .last()
        .cloned()
        .expect("an op reached core")
}

fn assert_rejected_locally(h: &Harness, r: &Value) {
    assert_eq!(r["result"]["isError"], true, "{r}");
    assert_eq!(
        r["result"]["structuredContent"]["error"],
        "validation_failed"
    );
    assert!(
        h.api.ops.lock().unwrap().is_empty(),
        "nothing may reach core"
    );
}

const NEW_TOOLS: [&str; 13] = [
    "portfolio_series_list",
    "portfolio_series_get",
    "portfolio_series_create",
    "portfolio_series_update",
    "portfolio_series_set_published",
    "portfolio_series_reorder",
    "portfolio_series_delete",
    "portfolio_series_set_article",
    "portfolio_series_remove_article",
    "portfolio_series_reorder_parts",
    "portfolio_articles_get_series",
    "portfolio_articles_add_categories",
    "portfolio_articles_remove_category",
];

#[tokio::test]
async fn discovery_lists_series_and_taxonomy_tools_alongside_existing_ones() {
    let h = harness().await;
    h.start_session().await;
    let t = token(&h.keys, KID, json!({}));
    let (_, _, body) = h.rpc(Some(&t), list()).await;
    let tools = parse(&body)["result"]["tools"].as_array().unwrap().clone();
    let find = |n: &str| {
        tools
            .iter()
            .find(|t| t["name"] == n)
            .unwrap_or_else(|| panic!("missing {n}"))
            .clone()
    };

    for name in NEW_TOOLS {
        find(name);
    }
    // Existing tools are still registered.
    for name in [
        "portfolio_articles_create",
        "portfolio_categories_get",
        "portfolio_projects_reorder",
    ] {
        find(name);
    }

    let set_article = find("portfolio_series_set_article");
    let mut required: Vec<String> =
        serde_json::from_value(set_article["inputSchema"]["required"].clone()).unwrap();
    required.sort();
    assert_eq!(
        required,
        ["articleId", "seriesId"],
        "partNumber/reassign are optional"
    );
    assert_eq!(
        find("portfolio_series_create")["inputSchema"]["required"],
        json!(["title"])
    );
    assert_eq!(
        find("portfolio_series_delete")["annotations"]["destructiveHint"],
        true
    );
    assert_eq!(
        find("portfolio_articles_get_series")["annotations"]["readOnlyHint"],
        true
    );

    // categories_get now accepts id or slug; neither is required by the schema.
    assert!(find("portfolio_categories_get")["inputSchema"]["required"].is_null());
    assert!(
        find("portfolio_articles_update")["inputSchema"]["properties"]["categoryIds"].is_object()
    );
}

#[tokio::test]
async fn series_crud_uses_the_series_entity() {
    let h = harness().await;
    call_tool(&h, "portfolio_series_get", json!({"slug": "internals"})).await;
    assert!(
        matches!(last_op(&h), Op::GetBySlug { entity: Entity::Series, slug } if slug.as_str() == "internals")
    );

    call_tool(
        &h,
        "portfolio_series_update",
        json!({"id": 4, "description": "x"}),
    )
    .await;
    match last_op(&h) {
        Op::Update {
            entity: Entity::Series,
            id: 4,
            body,
        } => assert_eq!(body, json!({"description": "x"})),
        other => panic!("{other:?}"),
    }

    call_tool(
        &h,
        "portfolio_series_set_published",
        json!({"id": 4, "publish": true}),
    )
    .await;
    assert!(matches!(
        last_op(&h),
        Op::SetPublished {
            entity: Entity::Series,
            id: 4,
            publish: true
        }
    ));

    call_tool(&h, "portfolio_series_list", json!({"status": "draft"})).await;
    match last_op(&h) {
        Op::List {
            entity: Entity::Series,
            query,
        } => assert!(query.contains(&("status", "draft".into()))),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn set_article_maps_plain_and_sequential_membership() {
    let h = harness().await;
    call_tool(
        &h,
        "portfolio_series_set_article",
        json!({"seriesId": 1, "articleId": 2}),
    )
    .await;
    assert!(matches!(
        last_op(&h),
        Op::AssignSeriesArticle {
            series_id: 1,
            article_id: 2,
            part_number: None,
            reassign: false
        }
    ));

    call_tool(
        &h,
        "portfolio_series_set_article",
        json!({"seriesId": 1, "articleId": 2, "partNumber": 3, "reassign": true}),
    )
    .await;
    assert!(matches!(
        last_op(&h),
        Op::AssignSeriesArticle {
            series_id: 1,
            article_id: 2,
            part_number: Some(3),
            reassign: true
        }
    ));

    call_tool(
        &h,
        "portfolio_series_set_article",
        json!({"seriesId": 1, "articleId": 2, "partNumber": null}),
    )
    .await;
    assert!(matches!(
        last_op(&h),
        Op::AssignSeriesArticle {
            part_number: None,
            ..
        }
    ));
}

#[tokio::test]
async fn invalid_part_numbers_and_ids_never_reach_core() {
    for args in [
        json!({"seriesId": 1, "articleId": 2, "partNumber": 0}),
        json!({"seriesId": 0, "articleId": 2}),
        json!({"seriesId": 1, "articleId": 0, "partNumber": 1}),
        json!({"seriesId": 1, "articleId": 2, "partNumber": 100001}),
    ] {
        let h = harness().await;
        let r = call_tool(&h, "portfolio_series_set_article", args.clone()).await;
        assert_rejected_locally(&h, &r);
    }

    let h = harness().await;
    let r = call_tool(
        &h,
        "portfolio_series_set_article",
        json!({"seriesId": 1, "articleId": 2, "partNumber": -1}),
    )
    .await;
    assert_eq!(
        r["result"]["isError"], true,
        "negative numbers fail schema deserialisation: {r}"
    );
    assert!(h.api.ops.lock().unwrap().is_empty());

    for (tool, args) in [
        (
            "portfolio_series_reorder_parts",
            json!({"seriesId": 1, "articleIds": []}),
        ),
        (
            "portfolio_series_reorder_parts",
            json!({"seriesId": 1, "articleIds": [3, 3]}),
        ),
        (
            "portfolio_series_remove_article",
            json!({"seriesId": 1, "articleId": 0}),
        ),
        (
            "portfolio_articles_add_categories",
            json!({"articleId": 1, "categoryIds": []}),
        ),
        (
            "portfolio_articles_remove_category",
            json!({"articleId": 0, "categoryId": 1}),
        ),
        ("portfolio_articles_get_series", json!({"articleId": 0})),
        ("portfolio_articles_list", json!({"category": "Not A Slug"})),
        ("portfolio_series_get", json!({"id": 1, "slug": "both"})),
    ] {
        let h = harness().await;
        let r = call_tool(&h, tool, args).await;
        assert_rejected_locally(&h, &r);
    }
}

#[tokio::test]
async fn membership_reorder_navigation_and_category_tools_map_to_ops() {
    let h = harness().await;
    call_tool(
        &h,
        "portfolio_series_reorder_parts",
        json!({"seriesId": 5, "articleIds": [9, 7]}),
    )
    .await;
    assert!(
        matches!(last_op(&h), Op::ReorderSeriesParts { series_id: 5, ref article_ids } if article_ids == &[9, 7])
    );

    call_tool(
        &h,
        "portfolio_series_remove_article",
        json!({"seriesId": 5, "articleId": 9}),
    )
    .await;
    assert!(matches!(
        last_op(&h),
        Op::RemoveSeriesArticle {
            series_id: 5,
            article_id: 9
        }
    ));

    call_tool(&h, "portfolio_articles_get_series", json!({"articleId": 9})).await;
    assert!(matches!(
        last_op(&h),
        Op::GetArticleSeries {
            article_id: 9,
            published_only: false
        }
    ));
    call_tool(
        &h,
        "portfolio_articles_get_series",
        json!({"articleId": 9, "publishedOnly": true}),
    )
    .await;
    assert!(matches!(
        last_op(&h),
        Op::GetArticleSeries {
            published_only: true,
            ..
        }
    ));

    call_tool(
        &h,
        "portfolio_articles_add_categories",
        json!({"articleId": 9, "categoryIds": [1, 2]}),
    )
    .await;
    assert!(
        matches!(last_op(&h), Op::AddArticleCategories { article_id: 9, ref category_ids } if category_ids == &[1, 2])
    );

    call_tool(
        &h,
        "portfolio_articles_remove_category",
        json!({"articleId": 9, "categoryId": 2}),
    )
    .await;
    assert!(matches!(
        last_op(&h),
        Op::RemoveArticleCategory {
            article_id: 9,
            category_id: 2
        }
    ));
}

#[tokio::test]
async fn existing_tools_gain_category_fields_without_breaking_old_calls() {
    let h = harness().await;
    // Old call shape for categories_get still works.
    call_tool(&h, "portfolio_categories_get", json!({"id": 3})).await;
    assert!(matches!(
        last_op(&h),
        Op::Get {
            entity: Entity::Category,
            id: 3
        }
    ));
    call_tool(
        &h,
        "portfolio_categories_get",
        json!({"slug": "distributed-systems"}),
    )
    .await;
    assert!(matches!(
        last_op(&h),
        Op::GetBySlug {
            entity: Entity::Category,
            ..
        }
    ));

    call_tool(
        &h,
        "portfolio_categories_list",
        json!({"hasArticles": true}),
    )
    .await;
    match last_op(&h) {
        Op::List {
            entity: Entity::Category,
            query,
        } => assert!(query.contains(&("hasArticles", "true".into()))),
        other => panic!("{other:?}"),
    }

    call_tool(
        &h,
        "portfolio_articles_update",
        json!({"id": 7, "categoryIds": [1, 4]}),
    )
    .await;
    match last_op(&h) {
        Op::Update {
            entity: Entity::Article,
            id: 7,
            body,
        } => assert_eq!(body, json!({"categoryIds": [1, 4]})),
        other => panic!("{other:?}"),
    }

    call_tool(
        &h,
        "portfolio_articles_list",
        json!({"category": "messaging", "series": "internals", "tag": "go"}),
    )
    .await;
    match last_op(&h) {
        Op::List {
            entity: Entity::Article,
            query,
        } => {
            assert!(query.contains(&("category", "messaging".into())));
            assert!(query.contains(&("series", "internals".into())));
            assert!(query.contains(&("tag", "go".into())));
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn new_tools_require_a_valid_token() {
    let h = harness().await;
    for name in NEW_TOOLS {
        let (s, ..) = h
            .rpc(None, call(name, json!({"seriesId": 1, "articleId": 1})))
            .await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{name}");
    }
    assert!(h.api.ops.lock().unwrap().is_empty());
}
