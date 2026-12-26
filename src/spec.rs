use std::collections::HashMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// A host-renderable variable declaration from a native JavaScript source.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct SourceVariable {
    pub name: String,
    pub label: String,
    pub description: String,
    pub required: bool,
    pub secret: bool,
    pub default_value: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct BookSource {
    pub book_source_name: String,
    pub book_source_group: Option<String>,
    pub book_source_url: String,
    #[serde(default, deserialize_with = "de_opt_i32")]
    pub book_source_type: Option<i32>,
    #[serde(default, deserialize_with = "de_opt_bool")]
    pub enabled: Option<bool>,
    #[serde(default, deserialize_with = "de_opt_bool")]
    pub enabled_explore: Option<bool>,
    #[serde(default, deserialize_with = "de_opt_bool")]
    pub enabled_cookie_jar: Option<bool>,
    pub header: Option<String>,
    pub js_lib: Option<String>,
    pub concurrent_rate: Option<String>,
    pub login_url: Option<String>,
    pub login_ui: Option<String>,
    pub login_check_js: Option<String>,
    pub cover_decode_js: Option<String>,
    pub explore_url: Option<String>,
    pub explore_screen: Option<String>,
    pub search_url: Option<String>,
    #[serde(deserialize_with = "deserialize_rule_option")]
    pub rule_search: Option<SearchRule>,
    #[serde(deserialize_with = "deserialize_rule_option")]
    pub rule_book_info: Option<BookInfoRule>,
    #[serde(deserialize_with = "deserialize_rule_option")]
    pub rule_toc: Option<TocRule>,
    #[serde(deserialize_with = "deserialize_rule_option")]
    pub rule_content: Option<ContentRule>,
    #[serde(deserialize_with = "deserialize_rule_option")]
    pub rule_explore: Option<SearchRule>,
    #[serde(deserialize_with = "deserialize_rule_option")]
    pub rule_review: Option<Value>,
    #[serde(default, deserialize_with = "de_opt_bool")]
    pub load_with_base_url: Option<bool>,
    #[serde(default, deserialize_with = "de_opt_bool")]
    pub single_url: Option<bool>,
    pub book_url_pattern: Option<String>,
    #[serde(default, deserialize_with = "de_opt_i32")]
    pub custom_order: Option<i32>,
    #[serde(default, deserialize_with = "de_opt_i32")]
    pub weight: Option<i32>,
    #[serde(default, deserialize_with = "de_opt_i64")]
    pub last_update_time: Option<i64>,
    #[serde(default, deserialize_with = "de_opt_i64")]
    pub respond_time: Option<i64>,
    pub book_source_comment: Option<String>,
    pub variable_comment: Option<String>,
    /// Native JavaScript source script (non-Legado input format).
    #[serde(skip)]
    pub native_js: Option<String>,
}

impl BookSource {
    pub fn source_type(&self) -> i32 {
        self.book_source_type.unwrap_or(0)
    }

    pub fn base_url(&self) -> Result<url::Url, url::ParseError> {
        url::Url::parse(self.book_source_url.trim())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct SearchRule {
    pub check_key_word: Option<String>,
    pub book_list: Option<String>,
    pub name: Option<String>,
    pub author: Option<String>,
    pub intro: Option<String>,
    pub kind: Option<String>,
    pub last_chapter: Option<String>,
    pub update_time: Option<String>,
    pub book_url: Option<String>,
    pub cover_url: Option<String>,
    pub word_count: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct BookInfoRule {
    pub init: Option<String>,
    pub name: Option<String>,
    pub author: Option<String>,
    pub intro: Option<String>,
    pub kind: Option<String>,
    pub last_chapter: Option<String>,
    pub update_time: Option<String>,
    pub cover_url: Option<String>,
    pub word_count: Option<String>,
    pub toc_url: Option<String>,
    pub can_re_name: Option<String>,
    pub download_urls: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct TocRule {
    pub pre_update_js: Option<String>,
    pub init: Option<String>,
    pub chapter_list: Option<String>,
    pub chapter_name: Option<String>,
    pub chapter_url: Option<String>,
    pub format_js: Option<String>,
    pub is_volume: Option<String>,
    pub is_vip: Option<String>,
    pub is_pay: Option<String>,
    pub update_time: Option<String>,
    pub next_toc_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct ContentRule {
    pub content: Option<String>,
    pub sub_content: Option<String>,
    pub title: Option<String>,
    pub next_content_url: Option<String>,
    pub web_js: Option<String>,
    pub source_regex: Option<String>,
    pub replace_regex: Option<String>,
    pub image_style: Option<String>,
    pub image_decode: Option<String>,
    pub pay_action: Option<String>,
}

fn default_rss_group() -> String {
    "默认分组".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct RssSource {
    pub source_url: String,
    pub source_name: String,
    pub source_icon: String,
    pub source_group: Option<String>,
    pub source_comment: Option<String>,
    #[serde(default, deserialize_with = "de_opt_bool")]
    pub enabled: Option<bool>,
    #[serde(default, deserialize_with = "de_opt_bool")]
    pub enable_read_record: Option<bool>,
    pub variable_comment: Option<String>,
    pub js_lib: Option<String>,
    #[serde(default, deserialize_with = "de_opt_bool")]
    pub enabled_cookie_jar: Option<bool>,
    pub concurrent_rate: Option<String>,
    pub header: Option<String>,
    pub login_url: Option<String>,
    pub login_ui: Option<String>,
    pub login_check_js: Option<String>,
    pub cover_decode_js: Option<String>,
    pub sort_url: Option<String>,
    #[serde(default, deserialize_with = "de_opt_bool")]
    pub single_url: Option<bool>,
    #[serde(default, deserialize_with = "de_opt_i32")]
    pub article_style: Option<i32>,
    pub rule_articles: Option<String>,
    pub rule_next_page: Option<String>,
    pub rule_title: Option<String>,
    pub rule_pub_date: Option<String>,
    pub rule_description: Option<String>,
    pub rule_image: Option<String>,
    pub rule_link: Option<String>,
    pub rule_content: Option<String>,
    pub next_content_url: Option<String>,
    pub content_whitelist: Option<String>,
    pub content_blacklist: Option<String>,
    pub should_override_url_loading: Option<String>,
    pub style: Option<String>,
    #[serde(default, deserialize_with = "de_opt_bool")]
    pub enable_js: Option<bool>,
    #[serde(default, deserialize_with = "de_opt_bool")]
    pub load_with_base_url: Option<bool>,
    pub inject_js: Option<String>,
    pub preload_js: Option<String>,
    pub start_html: Option<String>,
    pub start_style: Option<String>,
    pub start_js: Option<String>,
    #[serde(default, deserialize_with = "de_opt_bool")]
    pub show_web_log: Option<bool>,
    #[serde(default, deserialize_with = "de_opt_i64")]
    pub last_update_time: Option<i64>,
    #[serde(default, deserialize_with = "de_opt_i32")]
    pub custom_order: Option<i32>,
    #[serde(rename = "type", default, deserialize_with = "de_opt_i32")]
    pub rss_type: Option<i32>,
    #[serde(default, deserialize_with = "de_opt_bool")]
    pub preload: Option<bool>,
    #[serde(default, deserialize_with = "de_opt_bool")]
    pub cache_first: Option<bool>,
    pub search_url: Option<String>,
}

impl RssSource {
    pub fn rss_type(&self) -> i32 {
        self.rss_type.unwrap_or(0)
    }

    pub fn base_url(&self) -> Result<url::Url, url::ParseError> {
        url::Url::parse(self.source_url.trim())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct RssArticle {
    pub origin: String,
    pub sort: String,
    pub title: String,
    pub order: i64,
    pub link: String,
    pub pub_date: Option<String>,
    pub description: Option<String>,
    pub content: Option<String>,
    pub image: Option<String>,
    #[serde(default = "default_rss_group")]
    pub group: String,
    pub read: bool,
    pub variable: Option<String>,
    #[serde(rename = "type")]
    pub article_type: i32,
    pub dur_pos: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct RssFeed {
    pub articles: Vec<RssArticle>,
    pub next_url: Option<String>,
    pub truncated: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct ReviewRule {
    pub review_url: Option<String>,
    pub avatar_rule: Option<String>,
    pub content_rule: Option<String>,
    pub post_time_rule: Option<String>,
    pub review_quote_url: Option<String>,
    pub vote_up_url: Option<String>,
    pub vote_down_url: Option<String>,
    pub post_review_url: Option<String>,
    pub post_quote_url: Option<String>,
    pub delete_url: Option<String>,
    #[serde(default, deserialize_with = "de_opt_bool")]
    pub enabled: Option<bool>,
    pub review_summary_url: Option<String>,
    pub summary_list_rule: Option<String>,
    pub summary_paragraph_index_rule: Option<String>,
    pub summary_paragraph_data_rule: Option<String>,
    pub summary_count_rule: Option<String>,
    pub review_detail_url: Option<String>,
    pub review_detail_next_page_url: Option<String>,
    pub detail_list_rule: Option<String>,
    pub detail_id_rule: Option<String>,
    pub detail_avatar_rule: Option<String>,
    pub detail_name_rule: Option<String>,
    pub detail_badge_rule: Option<String>,
    pub detail_content_rule: Option<String>,
    pub reply_list_rule: Option<String>,
    pub reply_id_rule: Option<String>,
    pub reply_avatar_rule: Option<String>,
    pub reply_name_rule: Option<String>,
    pub reply_badge_rule: Option<String>,
    pub reply_content_rule: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct ReviewPageLocals {
    pub para_index: String,
    pub para_data: String,
    pub page: String,
}

impl ReviewPageLocals {
    pub fn new(
        para_index: impl Into<String>,
        para_data: impl Into<String>,
        page: impl Into<String>,
    ) -> Self {
        Self {
            para_index: para_index.into(),
            para_data: para_data.into(),
            page: page.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct ReviewSummary {
    pub counts: std::collections::BTreeMap<i32, i32>,
    pub keys: std::collections::BTreeMap<i32, String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct ReviewItem {
    pub id: Option<String>,
    pub avatar: Option<String>,
    pub name: Option<String>,
    pub reply_to_name: Option<String>,
    pub badges: Vec<String>,
    pub content: Option<String>,
    pub image_url: Option<String>,
    pub audio_url: Option<String>,
    pub time: Option<String>,
    pub like_count: Option<i32>,
    pub reply_count: Option<i32>,
    pub replies: Vec<ReviewItem>,
    pub reply_to_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct ReviewDetailPage {
    pub items: Vec<ReviewItem>,
    pub next_url: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct SearchBook {
    pub name: String,
    pub author: String,
    pub book_url: String,
    pub cover_url: String,
    pub intro: String,
    pub kind: String,
    pub last_chapter: String,
    pub update_time: String,
    pub word_count: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Book {
    pub name: String,
    pub author: String,
    pub book_url: String,
    pub toc_url: String,
    pub intro: String,
    pub kind: String,
    pub last_chapter: String,
    pub update_time: String,
    pub cover_url: String,
    pub word_count: String,
    pub download_urls: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Chapter {
    pub title: String,
    pub url: String,
    pub update_time: String,
    pub is_volume: bool,
    pub is_vip: bool,
    pub is_pay: bool,
    #[serde(default)]
    pub index: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct TocOutcome {
    pub chapters: Vec<Chapter>,
    pub truncated: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct ContentOutcome {
    pub text: String,
    /// Secondary content extracted by `ruleContent.subContent` for non-text
    /// sources (for example lyrics for audio or danmaku for video).
    pub sub_content: Option<String>,
    pub title: Option<String>,
    pub next_url: String,
    pub truncated: bool,
    pub warnings: Vec<String>,
    /// Media resources extracted for audio/image/video sources.
    pub media: Vec<MediaResource>,
    /// Raw ruleContent.imageStyle hint for the host renderer.
    pub image_style: Option<String>,
    /// Raw ruleContent.imageDecode script/rule (evaluated by the engine when content is parsed).
    pub image_decode_js: Option<String>,
    /// Host-owned pay action hint (ruleContent.payAction).
    pub pay_action: Option<String>,
}

/// A parsed explore category entry from exploreUrl.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct ExploreEntry {
    pub title: String,
    pub url: Option<String>,
    #[serde(rename = "type")]
    pub entry_type: Option<String>,
    pub action: Option<String>,
    pub chars: Option<Vec<Option<String>>>,
    pub default: Option<String>,
    pub view_name: Option<String>,
    pub style: Option<Value>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Image,
    Audio,
    Video,
    File,
    #[default]
    Other,
}

impl MediaKind {
    pub fn from_source_type(source_type: i32) -> Self {
        match source_type {
            1 => Self::Audio,
            2 => Self::Image,
            3 => Self::File,
            4 => Self::Video,
            _ => Self::Other,
        }
    }
}

/// Transport-neutral media descriptor for hosts to fetch/render/play.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct MediaResource {
    pub url: String,
    pub kind: MediaKind,
    pub title: Option<String>,
    pub mime_type: Option<String>,
    /// Request headers needed by the host to fetch the resource.
    pub headers: HashMap<String, String>,
    pub referer: Option<String>,
}

/// Source-level media configuration exposed to the host.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct MediaConfig {
    pub source_type: i32,
    pub image_style: Option<String>,
    pub image_decode_js: Option<String>,
    pub pay_action: Option<String>,
    pub cover_decode_js: Option<String>,
}

fn de_opt_bool<'de, D>(deserializer: D) -> std::result::Result<Option<bool>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(match value {
        None | Some(Value::Null) => None,
        Some(Value::Bool(flag)) => Some(flag),
        Some(Value::Number(number)) => Some(number.as_i64().unwrap_or(0) != 0),
        Some(Value::String(text)) => match text.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" => Some(true),
            "false" | "0" | "no" => Some(false),
            _ => None,
        },
        _ => None,
    })
}

fn de_opt_i64<'de, D>(deserializer: D) -> std::result::Result<Option<i64>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(match value {
        None | Some(Value::Null) => None,
        Some(Value::Bool(flag)) => Some(if flag { 1 } else { 0 }),
        Some(Value::Number(number)) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|value| value as i64)),
        Some(Value::String(text)) => text.trim().parse::<i64>().ok().or_else(|| {
            text.trim()
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
                .map(|value| value as i64)
        }),
        _ => None,
    })
}

fn de_opt_i32<'de, D>(deserializer: D) -> std::result::Result<Option<i32>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(de_opt_i64(deserializer)?.and_then(|value| i32::try_from(value).ok()))
}

fn deserialize_rule_option<'de, D, T>(deserializer: D) -> std::result::Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    let Some(value) = value else {
        return Ok(None);
    };
    match value {
        Value::Null => Ok(None),
        Value::String(raw) => {
            let raw = raw.trim();
            if raw.is_empty() || raw.eq_ignore_ascii_case("null") {
                Ok(None)
            } else {
                serde_json::from_str(raw)
                    .map(Some)
                    .map_err(serde::de::Error::custom)
            }
        }
        other => serde_json::from_value(other)
            .map(Some)
            .map_err(serde::de::Error::custom),
    }
}
