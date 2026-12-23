use rule_rt::{Book, Chapter, Config, Engine, ReviewDetailPage, ReviewPageLocals, ReviewSummary};

fn compile_review(rule_review: &str) -> rule_rt::CompiledSource {
    let raw = format!(
        r##"{{
            "bookSourceName": "review-source",
            "bookSourceUrl": "https://example.com",
            "ruleReview": {rule_review}
        }}"##
    );
    Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap()
}

fn sample_book() -> Book {
    Book {
        name: "Book".to_string(),
        book_url: "https://example.com/book".to_string(),
        ..Default::default()
    }
}

fn sample_chapter() -> Chapter {
    Chapter {
        title: "Chapter 1".to_string(),
        url: "https://example.com/chapter/1".to_string(),
        ..Default::default()
    }
}

#[test]
fn review_summary_parses_json_and_javascript_native_arrays() {
    let source = compile_review(
        r#"{
            "enabled": true,
            "reviewSummaryUrl": "https://example.com/reviews",
            "summaryListRule": "@js:JSON.parse(src).items",
            "summaryParagraphIndexRule": "index",
            "summaryParagraphDataRule": "data",
            "summaryCountRule": "count"
        }"#,
    );
    let result = source
        .review_summary_from_body(
            r#"{
                "items": [
                    {"index": 2, "data": "p2", "count": 3},
                    {"index": "4", "count": "5.0"},
                    {"index": 5, "count": 0}
                ]
            }"#,
            "https://example.com/chapter/1",
            &sample_book(),
            &sample_chapter(),
        )
        .unwrap();
    assert_eq!(result.counts, [(2, 3), (4, 5)].into_iter().collect());
    assert_eq!(
        result.keys,
        [(2, "p2".to_string()), (4, "4".to_string())]
            .into_iter()
            .collect()
    );
    assert!(result.warnings.is_empty(), "{:?}", result.warnings);
}

#[test]
fn review_detail_parses_protocol_fields_replies_and_media_urls() {
    let source = compile_review(
        r#"{
            "reviewDetailUrl": "/comments/{{paraIndex}}/{{paraData}}/{{page}}",
            "reviewDetailNextPageUrl": "@js:'/comments/' + paraIndex + '/' + paraData + '/' + page",
            "detailListRule": "$.items",
            "detailIdRule": "$.id",
            "detailAvatarRule": "$.avatar",
            "detailNameRule": "$.name",
            "detailBadgeRule": "$.badges",
            "detailContentRule": "$.content",
            "replyListRule": "$.replies",
            "replyIdRule": "$.id",
            "replyAvatarRule": "$.avatar",
            "replyNameRule": "$.name",
            "replyBadgeRule": "$.badges",
            "replyContentRule": "$.content"
        }"#,
    );
    let body = r#"{
        "items": [
            {
                "id": "m1",
                "avatar": "/avatar.png",
                "name": "Alice",
                "badges": ["author", "vip"],
                "content": "{\"text\":\"Hello\",\"img\":\"/media.jpg\",\"audio\":\"/audio.mp3\",\"time\":\"now\",\"likeCount\":\"7.0\",\"replyCount\":1}",
                "replies": [
                    {
                        "id": "r1",
                        "avatar": "/reply.png",
                        "name": "Bob",
                        "badges": "reader|top",
                        "content": "{\"text\":\"Reply\",\"replyToId\":\" m1 \",\"replyToName\":\"Alice\",\"likeCount\":3}"
                    }
                ]
            },
            {
                "id": "m2",
                "content": "{\"other\":\"kept\"}"
            }
        ]
    }"#;
    let page: ReviewDetailPage = source
        .review_detail_from_body(
            body,
            "https://example.com/chapter/1",
            &sample_book(),
            &sample_chapter(),
            &ReviewPageLocals::new("8", "key", "2"),
        )
        .unwrap();
    assert_eq!(
        page.next_url.as_deref(),
        Some("https://example.com/comments/8/key/2")
    );
    assert_eq!(page.items.len(), 2);
    let first = &page.items[0];
    assert_eq!(first.id.as_deref(), Some("m1"));
    assert_eq!(
        first.avatar.as_deref(),
        Some("https://example.com/avatar.png")
    );
    assert_eq!(first.name.as_deref(), Some("Alice"));
    assert_eq!(first.badges, vec!["author", "vip"]);
    assert_eq!(first.content.as_deref(), Some("Hello"));
    assert_eq!(
        first.image_url.as_deref(),
        Some("https://example.com/media.jpg")
    );
    assert_eq!(
        first.audio_url.as_deref(),
        Some("https://example.com/audio.mp3")
    );
    assert_eq!(first.time.as_deref(), Some("now"));
    assert_eq!(first.like_count, Some(7));
    assert_eq!(first.reply_count, Some(1));
    let reply = &first.replies[0];
    assert_eq!(reply.id.as_deref(), Some("r1"));
    assert_eq!(reply.reply_to_id.as_deref(), Some("m1"));
    assert_eq!(reply.reply_to_name.as_deref(), Some("Alice"));
    assert_eq!(reply.badges, vec!["reader", "top"]);
    assert_eq!(reply.like_count, Some(3));
    assert_eq!(reply.reply_count, None);
    assert_eq!(
        page.items[1].content.as_deref(),
        Some("{\"other\":\"kept\"}")
    );
}

#[test]
fn review_ids_preserve_64_bit_numbers_and_blanks_are_ignored() {
    let source = compile_review(
        r#"{
            "detailListRule": "$.items",
            "detailIdRule": "$.id",
            "detailContentRule": "$.content"
        }"#,
    );
    let page = source
        .review_detail_from_body(
            r#"{"items":[{"id":1051979893439332353,"content":"评论"}]}"#,
            "https://example.com/chapter/1",
            &sample_book(),
            &sample_chapter(),
            &ReviewPageLocals::new("1", "", "1"),
        )
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].id.as_deref(), Some("1051979893439332353"));

    let blank = source
        .review_detail_from_body(
            r#"{"items":[{"content":"{\"text\":\"Hello\",\"replyToId\":\"  \"}"}]}"#,
            "https://example.com/chapter/1",
            &sample_book(),
            &sample_chapter(),
            &ReviewPageLocals::new("1", "", "1"),
        )
        .unwrap();
    assert_eq!(blank.items[0].content.as_deref(), Some("Hello"));
    assert_eq!(blank.items[0].reply_to_id, None);
}

#[test]
fn review_reply_page_and_failure_warnings() {
    let source = compile_review(
        r#"{
            "replyListRule": "$.data.reply_list",
            "replyIdRule": "$.id",
            "replyAvatarRule": "$.avatar",
            "replyNameRule": "$.name",
            "replyBadgeRule": "$.badges",
            "replyContentRule": "$.content",
            "summaryListRule": "@js:missingReviewFunction()",
            "summaryParagraphIndexRule": "index"
        }"#,
    );
    let replies = source
        .review_replies_from_body(
            r#"{
                "data": {
                    "reply_list": [
                        {"id": "r1", "avatar": "/reply.png", "name": "Bob", "badges": ["reader"], "content": "{\"text\":\"Reply\"}"}
                    ]
                }
            }"#,
            "https://example.com/chapter/1",
            &sample_book(),
            &sample_chapter(),
            &ReviewPageLocals::new("8", "7", "1"),
        )
        .unwrap();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].name.as_deref(), Some("Bob"));
    assert_eq!(
        replies[0].avatar.as_deref(),
        Some("https://example.com/reply.png")
    );

    let summary: ReviewSummary = source
        .review_summary_from_body(
            "{}",
            "https://example.com/chapter/1",
            &sample_book(),
            &sample_chapter(),
        )
        .unwrap();
    assert!(summary.counts.is_empty());
    assert!(summary
        .warnings
        .iter()
        .any(|warning| warning.contains("missingReviewFunction")));
}

#[test]
fn review_detail_fetch_renders_url_templates_through_source_transport() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        for stream in listener.incoming().take(8) {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0u8; 4096];
            let read = stream.read(&mut buf).unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..read]);
            let path = request
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");
            let body = if path == "/comments/8/key/2" {
                r#"{"items":[{"id":"m1","name":"Fetched"}]}"#.to_string()
            } else {
                format!("{{\"items\":[{{\"id\":\"wrong\",\"name\":\"{path}\"}}]}}")
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    let raw = format!(
        r#"{{
            "bookSourceName": "review-fetch",
            "bookSourceUrl": "http://127.0.0.1:{port}",
            "ruleReview": {{
                "reviewDetailUrl": "/comments/{{{{paraIndex}}}}/{{{{paraData}}}}/{{{{page}}}}",
                "detailListRule": "$.items",
                "detailIdRule": "$.id",
                "detailNameRule": "$.name"
            }}
        }}"#
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    let chapter = Chapter {
        title: "Chapter".to_string(),
        url: format!("http://127.0.0.1:{port}/chapter/1"),
        ..Default::default()
    };
    let page = source
        .review_detail(&sample_book(), &chapter, "8", "key", "2")
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].name.as_deref(), Some("Fetched"));
    drop(handle);
}
