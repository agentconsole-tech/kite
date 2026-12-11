//! Kite's system-design icon kit for generated diagrams: 151 icons in
//! Excalidraw's library format (`library/assets/excalidraw-libraries/
//! kite-cloud-icons.excalidrawlib`, built by `icons/build-icon-kit.mjs`),
//! embedded at compile time so agent diagrams and the Map draw real kit icons
//! without reading a file.
//!
//! [`pick`](crate::icons::pick) chooses an icon from a box's words ("Postgres", "Stripe",
//! "Next.js web") with a fallback per kind; [`elements`](crate::icons::elements) returns
//! that icon's tile as Excalidraw elements, scaled and moved, grouped, with
//! stable ids so the same diagram always compiles to the same bytes. No I/O.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::OnceLock;

/// The kit file, embedded. `crate::svg` draws its elements.
const KIT: &str = include_str!("../../../library/assets/excalidraw-libraries/kite-cloud-icons.excalidrawlib");
/// The kit's tile size; a tile's label sits below it.
const TILE: f64 = 64.0;
/// Element timestamps, fixed so compiled scenes are deterministic.
const ELEMENT_TIME: i64 = 1_700_000_000_000;

/// Words → icon slug. A keyword of four letters or more matches a word that
/// starts with it ("mongo" → "mongoose"); a shorter one must be the whole word
/// ("ses" isn't "session"). First match wins, so specific products come first.
const KEYWORDS: &[(&[&str], &str)] = &[
    (&["postgres", "supabase", "neon", "pgsql"], "postgresql"),
    (&["mysql", "mariadb", "planetscale"], "mysql"),
    (&["mongo"], "mongodb"),
    (&["redis", "valkey", "upstash"], "redis"),
    (&["memcache"], "memcached"),
    (&["sqlite", "libsql", "turso"], "sqlite"),
    (&["dynamo"], "dynamodb"),
    (&["cassandra", "scylla"], "cassandra"),
    (&["elastic", "opensearch", "meilisearch", "algolia", "typesense"], "elasticsearch"),
    (&["pinecone", "qdrant", "weaviate", "pgvector", "chroma", "vector"], "vector-database"),
    (&["clickhouse", "snowflake", "bigquery", "redshift", "warehouse"], "data-warehouse"),
    (&["neo4j", "graphdb"], "graph-database"),
    (&["influx", "timescale"], "time-series-db"),
    (&["kafka", "redpanda"], "kafka"),
    (&["rabbit", "amqp"], "rabbitmq"),
    (&["sqs"], "sqs"),
    (&["sns"], "sns-topic"),
    (&["kinesis"], "kinesis-stream"),
    (&["eventbridge"], "eventbridge"),
    (&["pubsub", "nats"], "pub-sub"),
    (&["queue", "bullmq", "bull", "celery", "sidekiq"], "message-queue"),
    (&["stripe", "paddle", "braintree", "paypal", "payment", "checkout"], "payments"),
    (&["billing", "invoice", "subscription"], "billing"),
    (&["twilio", "sms"], "sms"),
    (&["sendgrid", "resend", "mailgun", "postmark", "ses", "email", "mail", "smtp"], "email"),
    (&["openai", "anthropic", "claude", "gpt", "gemini", "llm", "mistral", "ollama"], "llm"),
    (&["mcp"], "mcp-server"),
    (&["embedding"], "embeddings"),
    (&["rag"], "rag-pipeline"),
    (&["agent"], "ai-agent"),
    (&["oauth", "sso", "saml"], "sso-oauth"),
    (&["auth", "clerk", "okta", "cognito", "login", "session", "identity"], "auth-identity"),
    (&["secret", "vault"], "secrets-manager"),
    (&["github", "gitlab", "bitbucket", "git"], "git-repository"),
    (&["sentry", "bugsnag", "rollbar"], "error-tracking"),
    (&["datadog", "grafana", "prometheus", "monitor", "newrelic"], "monitoring"),
    (&["otel", "opentelemetry", "trace", "tracing", "jaeger"], "tracing"),
    (&["log", "logging", "logtail"], "logs"),
    (&["cloudflare", "cloudfront", "cdn", "fastly"], "cdn"),
    (&["gateway"], "api-gateway"),
    (&["nginx", "caddy", "traefik", "proxy"], "reverse-proxy"),
    (&["balancer", "elb", "alb"], "load-balancer"),
    (&["dns", "route53"], "dns"),
    (&["websocket", "socket", "realtime", "sse"], "websocket"),
    (&["graphql", "apollo"], "graphql-api"),
    (&["grpc", "protobuf"], "grpc"),
    (&["webhook"], "webhook"),
    (&["lambda"], "lambda"),
    (&["serverless", "function", "edge"], "serverless-function"),
    (&["cron", "schedule", "scheduler"], "cron-job"),
    (&["worker", "job", "jobs", "consumer"], "worker"),
    (&["kubernetes", "k8s", "helm"], "kubernetes"),
    (&["docker", "container"], "docker"),
    (&["s3", "bucket", "storage", "blob", "upload", "files"], "object-storage"),
    (&["cache"], "cache"),
    (&["analytics", "posthog", "mixpanel", "segment", "amplitude"], "analytics"),
    (&["notification", "push"], "notification"),
    (&["search"], "search"),
    (&["ios", "android", "mobile", "expo", "flutter", "swift", "kotlin"], "mobile-app"),
    (&["desktop", "tauri", "electron"], "desktop-app"),
    (&["cli", "terminal", "shell"], "cli-terminal"),
    (&["next", "react", "vue", "svelte", "vite", "astro", "nuxt", "remix", "web", "frontend", "site", "landing", "browser", "ui"], "web-browser"),
    (&["admin"], "admin"),
    (&["users", "customers", "team"], "users"),
    (&["user", "customer", "visitor"], "user"),
    (&["rest", "api", "endpoint", "route", "routes"], "rest-api"),
];

/// Each icon's tile elements (its label text left out), by slug.
fn kit() -> &'static HashMap<String, Vec<Value>> {
    static KIT_ITEMS: OnceLock<HashMap<String, Vec<Value>>> = OnceLock::new();
    KIT_ITEMS.get_or_init(|| {
        let parsed: Value = serde_json::from_str(KIT).unwrap_or(Value::Null);
        let mut out = HashMap::new();
        for item in parsed["libraryItems"].as_array().into_iter().flatten() {
            let Some(slug) = item["id"].as_str().and_then(|id| id.strip_prefix("kite-icon-")) else {
                continue;
            };
            let tile: Vec<Value> = item["elements"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|el| el["type"] != "text" || el["y"].as_f64().unwrap_or(0.0) < TILE)
                .cloned()
                .collect();
            out.insert(slug.to_string(), tile);
        }
        out
    })
}

/// Whether the kit has an icon with this slug.
pub fn exists(slug: &str) -> bool {
    kit().contains_key(slug)
}

/// The icon for a box: the first keyword found among its words (see
/// `KEYWORDS` for the matching rule), else `fallback`. A fallback that isn't in
/// the kit gives `None`.
pub fn pick(text: &str, fallback: &str) -> Option<&'static str> {
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    for (keys, slug) in KEYWORDS {
        if keys.iter().any(|k| words.iter().any(|w| if k.len() <= 3 { w == k } else { w.starts_with(k) })) {
            return Some(slug);
        }
    }
    kit().get_key_value(fallback).map(|(k, _)| k.as_str())
}

/// Same deterministic hash as the diagram compiler's, for seeds and nonces.
fn stable_seed(id: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in id.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash & 0x7fff_ffff
}

fn scaled(v: &Value, s: f64) -> Value {
    json!(v.as_f64().unwrap_or(0.0) * s)
}

/// The icon `slug` as Excalidraw elements: its tile scaled to `size` px with
/// its top-left corner at (`x`, `y`). Ids are `{id_prefix}-{n}`, every element
/// is in one group (`id_prefix`) so it moves as one and carries
/// `customData.kiteIcon = slug`, `index` is left null for
/// the caller to set, and nothing is bound. An unknown slug gives no elements.
pub fn elements(slug: &str, x: f64, y: f64, size: f64, id_prefix: &str) -> Vec<Value> {
    let Some(tile) = kit().get(slug) else {
        return Vec::new();
    };
    let s = size / TILE;
    tile.iter()
        .enumerate()
        .map(|(i, src)| {
            let mut el = src.clone();
            let id = format!("{id_prefix}-{i}");
            let seed = stable_seed(&id);
            el["id"] = json!(id);
            el["x"] = json!(x + src["x"].as_f64().unwrap_or(0.0) * s);
            el["y"] = json!(y + src["y"].as_f64().unwrap_or(0.0) * s);
            el["width"] = scaled(&src["width"], s);
            el["height"] = scaled(&src["height"], s);
            if let Some(points) = src["points"].as_array() {
                el["points"] = json!(points
                    .iter()
                    .map(|p| json!([
                        p[0].as_f64().unwrap_or(0.0) * s,
                        p[1].as_f64().unwrap_or(0.0) * s
                    ]))
                    .collect::<Vec<_>>());
            }
            if src.get("fontSize").is_some() {
                el["fontSize"] = scaled(&src["fontSize"], s);
            }
            el["strokeWidth"] = json!((src["strokeWidth"].as_f64().unwrap_or(1.0) * s).max(1.0));
            el["groupIds"] = json!([id_prefix]);
            // Every part is tagged, so readers (search, outlines) can skip the icon whole.
            el["customData"] = json!({ "kiteIcon": slug });
            el["seed"] = json!(seed);
            el["versionNonce"] = json!(seed);
            el["version"] = json!(1);
            el["index"] = Value::Null;
            el["boundElements"] = Value::Null;
            if el.get("startBinding").is_some() {
                el["startBinding"] = Value::Null;
                el["endBinding"] = Value::Null;
            }
            el["updated"] = json!(ELEMENT_TIME);
            el["created"] = json!(ELEMENT_TIME);
            el
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kit_is_embedded_whole() {
        assert_eq!(kit().len(), 151);
        assert!(exists("postgresql") && exists("payments") && exists("server"));
        // Every keyword target is a real icon.
        for (_, slug) in KEYWORDS {
            assert!(exists(slug), "{slug} is not in the kit");
        }
    }

    #[test]
    fn pick_reads_product_words_before_the_fallback() {
        assert_eq!(pick("Postgres", "sql-database"), Some("postgresql"));
        assert_eq!(pick("Supabase\nSupabase", "sql-database"), Some("postgresql"));
        assert_eq!(pick("MongoDB", "sql-database"), Some("mongodb"));
        assert_eq!(pick("Stripe", "third-party-api"), Some("payments"));
        assert_eq!(pick("apps/web Next.js", "server"), Some("web-browser"));
        assert_eq!(pick("Orders API axum", "server"), Some("rest-api"));
        assert_eq!(pick("Zero260 rust", "server"), Some("server"));
        assert_eq!(pick("Session store", "server"), Some("auth-identity"), "ses is a whole word only");
        assert_eq!(pick("Amazon SES", "server"), Some("email"));
        assert_eq!(pick("Thing", "no-such-icon"), None);
    }

    #[test]
    fn elements_are_scaled_grouped_and_stable() {
        let els = elements("postgresql", 100.0, 50.0, 32.0, "n-db-icon");
        assert!(!els.is_empty());
        assert_eq!(els, elements("postgresql", 100.0, 50.0, 32.0, "n-db-icon"));
        let tile = &els[0];
        assert_eq!((tile["x"].as_f64(), tile["y"].as_f64()), (Some(100.0), Some(50.0)));
        assert_eq!(tile["width"].as_f64(), Some(32.0));
        assert!(els.iter().all(|e| e["groupIds"] == json!(["n-db-icon"])));
        assert!(els.iter().all(|e| e["index"].is_null() && e["created"].is_number()));
        // The kit tile's label is left out: everything sits inside the tile.
        assert!(els.iter().all(|e| e["y"].as_f64().unwrap() < 50.0 + 32.0));
        assert!(elements("nope", 0.0, 0.0, 32.0, "x").is_empty());
    }
}
