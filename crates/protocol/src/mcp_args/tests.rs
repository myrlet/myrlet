use super::*;
use crate::{InboxChoice, InboxDecision, MAX_TASK_LIST_LIMIT};

#[test]
fn list_task_limit_uses_the_shared_http_bound() {
    let args = |limit| ListTasksArgs {
        limit,
        status: None,
        parent_task_id: None,
        space_id: None,
        claimed_worker_id: None,
        owner_worker_id: None,
        archived: None,
        cursor: None,
    };
    assert_eq!(
        args(Some(MAX_TASK_LIST_LIMIT))
            .into_query(None)
            .unwrap()
            .limit,
        Some(MAX_TASK_LIST_LIMIT)
    );
    assert_eq!(
        args(Some(MAX_TASK_LIST_LIMIT + 1))
            .into_query(None)
            .unwrap_err(),
        format!("limit must be between 1 and {MAX_TASK_LIST_LIMIT}, got 2001")
    );
    assert_eq!(
        args(Some(10))
            .into_query(Some(crate::DEFAULT_TASK_LIST_LIMIT))
            .unwrap()
            .limit,
        Some(10)
    );
    assert_eq!(
        args(None)
            .into_query(Some(crate::DEFAULT_TASK_LIST_LIMIT))
            .unwrap()
            .limit,
        Some(crate::DEFAULT_TASK_LIST_LIMIT)
    );
}

#[test]
fn chat_decision_choices_use_the_shared_inbox_choice_shape() {
    let (_, request, _) = ChatPostArgs {
        space_id: "general".into(),
        message: "pick one".into(),
        from_task_id: None,
        intent: Some("decision".into()),
        choices: vec![InboxChoice {
            id: "a".into(),
            label: "Option A".into(),
        }],
        idempotency_key: None,
    }
    .into_request()
    .unwrap();
    assert_eq!(
        request.decision,
        Some(InboxDecision {
            choices: vec![InboxChoice {
                id: "a".into(),
                label: "Option A".into(),
            }],
        })
    );
    let rejected = serde_json::from_str::<ChatPostArgs>(
        r#"{"space_id":"general","message":"m","intent":"decision","choices":[{"id":"a","label":"A","extra":1}]}"#,
    );
    assert!(rejected.is_err(), "choices reject unknown fields");
    let notice = ChatPostArgs {
        space_id: "general".into(),
        message: "m".into(),
        from_task_id: None,
        intent: Some("notice".into()),
        choices: vec![InboxChoice {
            id: "a".into(),
            label: "A".into(),
        }],
        idempotency_key: None,
    };
    assert_eq!(
        notice.into_request().unwrap_err(),
        "choices requires intent decision"
    );
}

#[test]
fn logging_set_level_validates_params_and_levels() {
    for level in [
        "debug",
        "info",
        "notice",
        "warning",
        "error",
        "critical",
        "alert",
        "emergency",
    ] {
        assert!(logging_set_level(Some(&serde_json::json!({"level": level}))).is_ok());
    }
    assert_eq!(logging_set_level(None).unwrap_err().0, -32602);
    assert_eq!(
        logging_set_level(Some(&serde_json::json!({"level": 1})))
            .unwrap_err()
            .0,
        -32602
    );
    assert_eq!(
        logging_set_level(Some(&serde_json::json!({"level": "verbose"})))
            .unwrap_err()
            .0,
        -32602
    );
}
