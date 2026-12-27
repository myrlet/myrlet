use super::*;

#[test]
fn parses_only_supported_targeted_mentions() {
    let task = "ABCDEFGHJKMNPQRS";
    let mentions = parse_mentions(&format!(
        "handoff @task:{task} e-mail a@b.com @owner, @admin and @review-a."
    ))
    .unwrap();
    assert_eq!(
        mentions,
        vec![
            MentionTarget::Task(TaskId::new(task).unwrap()),
            MentionTarget::Owner,
            MentionTarget::Admin,
            MentionTarget::Handle("review-a".into()),
        ]
    );
}

#[test]
fn colon_punctuation_after_a_mention_still_routes_or_rejects_it() {
    let task = "ABCDEFGHJKMNPQRS";
    let mentions = parse_mentions(&format!(
        "@owner: blocked on credentials @admin: please approve @review-a: please review @task:{task}: please rebase"
    ))
    .unwrap();
    assert_eq!(
        mentions,
        vec![
            MentionTarget::Owner,
            MentionTarget::Admin,
            MentionTarget::Handle("review-a".into()),
            MentionTarget::Task(TaskId::new(task).unwrap()),
        ]
    );
    assert_eq!(
        parse_mentions("@all: status update"),
        Err(SpaceMessageValidationError::BroadcastNotAllowed)
    );
    assert_eq!(
        parse_mentions("@task:"),
        Err(SpaceMessageValidationError::InvalidTaskMention)
    );
}

#[test]
fn rejects_broadcast_oversize_and_invalid_task_mentions() {
    assert_eq!(
        parse_mentions("hello @all"),
        Err(SpaceMessageValidationError::BroadcastNotAllowed)
    );
    assert_eq!(
        parse_mentions("hello @task:short"),
        Err(SpaceMessageValidationError::InvalidTaskMention)
    );
    let too_many = "one @owner @admin @a @b @c @d";
    assert_eq!(
        parse_mentions(too_many),
        Err(SpaceMessageValidationError::TooManyMentions)
    );
}

#[test]
fn deduplicates_repeated_targets_and_ignores_email() {
    let mentions = parse_mentions("a@review-a.com @owner @owner").unwrap();
    assert_eq!(mentions, vec![MentionTarget::Owner]);
    let mentions = parse_mentions("@review-a @review-a").unwrap();
    assert_eq!(mentions, vec![MentionTarget::Handle("review-a".into())]);
}

#[test]
fn ignores_mentions_inside_fenced_code_blocks_and_inline_code_spans() {
    let task = "ABCDEFGHJKMNPQRS";
    let markdown = format!(
        "`@all` and ``@owner`` and ```@admin``` stay literal.\n\
```rust\n@task:{task}\n@role:reviewer\n```\n\
~~~\n@all\n~~~\n\
   ```\n@admin\n   ```\n\
Real: @review-a and @role:reviewer."
    );
    let mentions = parse_mentions(&markdown).unwrap();
    assert_eq!(
        mentions,
        vec![
            MentionTarget::Handle("review-a".into()),
            MentionTarget::Role(RoleName::new("reviewer").unwrap()),
        ]
    );

    // An unclosed fence hides the rest of the document; an unmatched backtick is literal.
    assert_eq!(parse_mentions("```\n@owner @all").unwrap(), vec![]);
    assert_eq!(
        parse_mentions("` unmatched @owner").unwrap(),
        vec![MentionTarget::Owner]
    );
    assert_eq!(
        parse_mentions("`` unmatched ` @owner").unwrap(),
        vec![MentionTarget::Owner]
    );
    assert_eq!(
        parse_mentions("`code` then @role:pr-review-chatgpt.").unwrap(),
        vec![MentionTarget::Role(
            RoleName::new("pr-review-chatgpt").unwrap()
        )]
    );
}

#[test]
fn parses_canonical_role_mentions_and_rejects_invalid_names() {
    let mentions = parse_mentions(
        "@role:pr-review-chatgpt @role:pr-review-chatgpt @role:team.review_1-2: ping",
    )
    .unwrap();
    assert_eq!(
        mentions,
        vec![
            MentionTarget::Role(RoleName::new("pr-review-chatgpt").unwrap()),
            MentionTarget::Role(RoleName::new("team.review_1-2").unwrap()),
        ]
    );
    assert_eq!(mentions[0].target(), "role:pr-review-chatgpt".to_owned());
    for invalid in [
        "@role:",
        "@role:Reviewer",
        "@role:pr-Reviewer",
        "@role:-bad",
        "@role:.bad",
    ] {
        assert_eq!(
            parse_mentions(invalid),
            Err(SpaceMessageValidationError::InvalidRoleMention),
            "{invalid}"
        );
    }
}

#[test]
fn request_round_trips_camel_case_and_rejects_unknown_fields() {
    let request: CreateSpaceMessageRequest =
        serde_json::from_str(r#"{"markdown":"hi @owner","fromTaskId":"ABCDEFGHJKMNPQRS"}"#)
            .unwrap();
    assert_eq!(request.validate(), Ok(()));
    assert_eq!(request.mentions().unwrap(), vec![MentionTarget::Owner]);
    assert!(serde_json::from_str::<CreateSpaceMessageRequest>(
        r#"{"markdown":"hi","fromTaskId":"ABCDEFGHJKMNPQRS","senderKind":"admin"}"#
    )
    .is_err());
}

#[test]
fn cursors_round_trip_only_for_message_ids() {
    let cursor = SpaceMessageCursor {
        created_at_ms: 123,
        id: crate::inbox::generate_message_id(),
    };
    assert_eq!(SpaceMessageCursor::decode(&cursor.encode()), Some(cursor));
    assert_eq!(SpaceMessageCursor::decode("123:task_1"), None);
}

#[test]
fn ignores_blockquote_and_list_nested_fences() {
    let task = "ABCDEFGHJKMNPQRS";
    let markdown = format!(
        "> ```\n> @owner\n> ```\n\
         - ```\n  @task:{task}\n  ```\n\
         1. ```\n   @admin\n   ```\n\
         visible: @review-a"
    );
    assert_eq!(
        parse_mentions(&markdown).unwrap(),
        vec![MentionTarget::Handle("review-a".into())]
    );
}

#[test]
fn ignores_link_destinations_autolinks_urls_and_escaped_mentions() {
    let mentions = parse_mentions(
        "[docs](https://example.test/@owner) <https://example.test/@admin> \
         https://example.test/@role:reviewer \\@owner real @review-a",
    )
    .unwrap();
    assert_eq!(mentions, vec![MentionTarget::Handle("review-a".into())]);
}

#[test]
fn fenced_code_inside_a_link_label_is_still_code_but_label_text_is_prose() {
    let mentions = parse_mentions("[`@owner` and @admin](https://example.test/@owner)").unwrap();
    assert_eq!(mentions, vec![MentionTarget::Admin]);
}

#[test]
fn malformed_link_runs_keep_prose_and_balanced_inner_destinations_distinct() {
    let markdown = format!(
        "{}{} @owner [visible](outer(@all)end) @admin",
        "<".repeat(20_000),
        "](".repeat(20_000)
    );
    assert_eq!(
        parse_mentions(&markdown).unwrap(),
        vec![MentionTarget::Owner, MentionTarget::Admin]
    );
    for literal in [
        "[label](x\\) @all)",
        "[label](x\\\n @all)",
        "<<mailto:user@example.test/@all>",
        "[broken](\n[inner](@all)",
    ] {
        assert!(parse_mentions(literal).unwrap().is_empty(), "{literal:?}");
    }
    for prose in [
        "[label](x\n @all)",
        "<prefix @all>",
        "[label](\\(x) @all",
        "[bad]( [label](@owner) @all",
    ] {
        assert_eq!(
            parse_mentions(prose),
            Err(SpaceMessageValidationError::BroadcastNotAllowed),
            "{prose:?}"
        );
    }
}
