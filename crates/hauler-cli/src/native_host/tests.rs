use super::*;

#[test]
fn messages_round_trip_with_a_native_endian_length() {
    let mut buf = Vec::new();
    write(&mut buf, &json!({ "type": "hello" })).unwrap();
    assert_eq!(&buf[..4], &(16u32).to_ne_bytes());
    let mut input = &buf[..];
    assert_eq!(read(&mut input).unwrap(), Some(json!({ "type": "hello" })));
    assert_eq!(read(&mut input).unwrap(), None, "a closed pipe ends the host");
}

#[test]
fn refuses_an_oversized_message() {
    let mut input = &((MAX_IN as u32 + 1).to_ne_bytes())[..];
    assert!(read(&mut input).is_err());
}

#[test]
fn params_carry_the_browsers_request() {
    let take = Take {
        url: "https://example.org/a.iso".into(),
        referrer: "https://example.org/".into(),
        cookies: "s=1; t=2".into(),
        user_agent: "Mozilla/5.0".into(),
        filename: "/home/me/Downloads/a.iso".into(),
        force: false,
    };
    let p = params(&take);
    assert_eq!(p.source.as_deref(), Some("browser"));
    assert_eq!(p.filename.as_deref(), Some("a.iso"), "only the name, never the browser's folder");
    assert_eq!(
        p.headers,
        [
            ("Cookie".to_owned(), "s=1; t=2".to_owned()),
            ("Referer".to_owned(), "https://example.org/".to_owned()),
            ("User-Agent".to_owned(), "Mozilla/5.0".to_owned()),
        ]
    );
}

#[test]
fn params_drop_line_breaks_and_hidden_names() {
    let take = Take {
        url: "https://example.org/a".into(),
        cookies: "a=b\r\nX-Evil: 1".into(),
        filename: ".bashrc".into(),
        ..Default::default()
    };
    let p = params(&take);
    assert!(p.headers.is_empty());
    assert_eq!(p.filename, None);
}

#[tokio::test]
async fn unknown_messages_and_bad_urls_are_refused() {
    assert_eq!(answer(&json!({ "type": "nope" })).await, json!({ "error": "unknown message" }));
    let reply = answer(&json!({ "type": "take", "url": "file:///etc/passwd" })).await;
    assert_eq!(reply["taken"], false);
}
