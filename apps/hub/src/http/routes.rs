//! Hub HTTP routes and the exact methods each advertises on a 405.

use axum::http::{header, HeaderValue};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::Router;

use super::{
    auth, capabilities, chat, context, control, documents, downloads, events, inbox, mcp,
    prometheus, reports, roles, schedules, search, settings, spaces, stats, tasks, ui, usage_stats,
    webhooks, workers,
};
use crate::{error::ApiError, state::HubState};

macro_rules! method_name {
    (get) => {
        "GET, HEAD"
    };
    (post) => {
        "POST"
    };
    (put) => {
        "PUT"
    };
    (patch) => {
        "PATCH"
    };
    (delete) => {
        "DELETE"
    };
}

#[cfg(test)]
macro_rules! method_verb {
    (get) => {
        "GET"
    };
    (post) => {
        "POST"
    };
    (put) => {
        "PUT"
    };
    (patch) => {
        "PATCH"
    };
    (delete) => {
        "DELETE"
    };
}

/// One route registered by [`define_routes`], shared by the router and the OpenAPI drift test.
#[cfg(test)]
pub(crate) struct RouteSpec {
    pub path: &'static str,
    pub methods: &'static [(&'static str, &'static str)],
}

fn method_not_allowed(allow: &'static str) -> Response {
    (
        [(header::ALLOW, HeaderValue::from_static(allow))],
        ApiError::method_not_allowed(),
    )
        .into_response()
}

/// Define the route table, the handlers, their 405 response, and the router from one list.
///
/// Axum's `get` also serves HEAD. As before, the cookie-write guard runs only on supported
/// methods. The test-only [`RouteSpec`] table lets the OpenAPI drift test prove the checked-in
/// document covers every registered path and method.
macro_rules! define_routes {
    ($guard:path; $($path:literal => $first:ident($handler:path) $(.$more:ident($next:path))*),+ $(,)?) => {
        #[cfg(test)]
        pub(crate) static ROUTE_SPECS: &[RouteSpec] = &[
            $(RouteSpec {
                path: $path,
                methods: &[
                    (method_verb!($first), stringify!($handler))
                    $(, (method_verb!($more), stringify!($next)))*
                ],
            }),+
        ];

        /// Build the complete V1 Hub router from the shared state.
        pub fn build_router(state: HubState) -> Router {
            let guard = axum::middleware::from_fn_with_state(state.clone(), $guard);
            Router::new()$(.route(
                $path,
                $first($handler)$(.$more($next))*
                    .route_layer(guard.clone())
                    .fallback(|| async {
                        const ALLOW: &str =
                            concat!(method_name!($first) $(, ", ", method_name!($more))*);
                        method_not_allowed(ALLOW)
                    }),
            ))+
            .fallback(ui::serve_ui)
            .with_state(state)
        }
    };
}

define_routes! { auth::same_origin_guard;
        "/v1/health" => get(workers::health),
        "/mcp" => get(mcp::get_mcp).post(mcp::post_mcp).delete(mcp::delete_mcp),
        "/.well-known/oauth-protected-resource" => get(mcp::protected_resource),
        "/v1/worker/pair" => post(workers::pair_worker),
        "/v1/auth/web/login" => post(auth::web_login),
        "/v1/auth/web/logout" => post(auth::web_logout),
        "/v1/admin/credentials" => get(auth::list_credentials).post(auth::issue_credential),
        "/v1/admin/credentials/:credential_id" => delete(auth::revoke_credential),
        "/v1/admin/web-token/rotate" => post(auth::rotate_web_token),
        "/v1/webhook-deliveries" => get(webhooks::list_deliveries),
        "/v1/webhooks/:id/test" => post(webhooks::test_webhook),
        "/v1/snapshot" => get(events::snapshot),
        "/v1/stats" => get(stats::stats),
        "/v1/stats/usage" => get(usage_stats::usage_stats),
        "/v1/search" => get(search::search),
        "/metrics" => get(prometheus::metrics),
        "/v1/events" => get(events::events),
        "/v1/inbox" => get(inbox::list_messages).post(inbox::create_message),
        "/v1/inbox/summary" => get(inbox::summary),
        "/v1/inbox/:id" => get(inbox::get_message).patch(inbox::update_message),
        "/v1/inbox/:id/answer" => post(inbox::answer_message),
        "/v1/tasks" => get(tasks::list_tasks).post(tasks::create_task),
        "/v1/tasks/drafts" => post(tasks::create_draft),
        "/v1/tasks/:id" => get(tasks::get_task).patch(tasks::update_task),
        "/v1/tasks/:id/tree" => get(tasks::get_task_tree),
        "/v1/tasks/:id/trigger" => post(tasks::trigger_task),
        "/v1/tasks/:id/cancel" => post(tasks::cancel_task),
        "/v1/tasks/:id/owner" => post(tasks::take_ownership),
        "/v1/schedules" => get(schedules::list_schedules).post(schedules::create_schedule),
        "/v1/schedules/:id" => get(schedules::get_schedule).patch(schedules::update_schedule).delete(schedules::delete_schedule),
        "/v1/tasks/:id/control" => post(control::task_control),
        "/v1/tasks/:id/eligibility" => get(tasks::task_eligibility),
        "/v1/tasks/:id/activity" => get(tasks::task_activity),
        "/v1/tasks/:id/rounds" => get(tasks::task_rounds),
        "/v1/tasks/:id/rounds/:number" => get(tasks::task_round),
        "/v1/tasks/:id/archive" => get(downloads::task_archive),
        "/v1/tasks/:id/deliverable/artifacts/:artifact_id" => get(downloads::task_artifact),
        "/v1/task-bundles/import" => post(tasks::import_bundle),
        "/v1/capabilities" => get(capabilities::list_capabilities).post(capabilities::add_capability),
        "/v1/capabilities/:name" => delete(capabilities::remove_capability),
        "/v1/prompts" => get(context::list_prompts),
        "/v1/prompts/:id" => get(context::get_prompt).put(context::put_prompt).delete(context::delete_prompt),
        "/v1/documents/:id" => get(documents::get_document).put(documents::put_document),
        "/v1/documents/:id/revisions" => get(documents::list_document_revisions),
        "/v1/roles" => get(roles::list_roles),
        "/v1/roles/:name" => get(roles::get_role).put(roles::put_role).delete(roles::delete_role),
        "/v1/spaces" => get(spaces::list_spaces).post(spaces::create_space),
        "/v1/spaces/:id" => get(spaces::get_space).patch(spaces::update_space).delete(spaces::remove_space),
        "/v1/spaces/:id/messages" => get(chat::list_messages).post(chat::create_message),
        "/v1/spaces/:id/grants" => get(spaces::list_space_grants),
        "/v1/spaces/:id/grants/:worker_id" => put(spaces::put_space_grant).delete(spaces::delete_space_grant),
        "/v1/enrollment-codes" => post(workers::create_enrollment_code),
        "/v1/workers" => get(workers::list_workers),
        "/v1/worker/connect" => get(crate::ws::connect_worker),
        "/v1/worker/claim" => post(workers::claim_task),
        "/v1/worker/claim-next" => post(workers::claim_next_task),
        "/v1/workers/:id" => get(workers::get_worker).patch(workers::update_worker),
        "/v1/workers/:id/rotate" => post(workers::rotate_worker),
        "/v1/workers/:id/revoke" => post(workers::revoke_worker),
        "/v1/workers/:id/approve" => post(workers::approve_worker),
        "/v1/settings/security-trust" => get(settings::read_settings).patch(settings::update_settings),
        "/v1/worker/tasks/:task_id/progress" => post(reports::report_progress),
        "/v1/worker/tasks/:task_id/lifecycle" => post(reports::report_lifecycle),
        "/v1/worker/tasks/:task_id/rounds/:number/result" => post(reports::report_round_result),
        "/v1/worker/tasks/:task_id/result" => get(reports::read_result).post(reports::report_result),
        "/v1/worker/tasks/:task_id/activity" => post(reports::report_activity),
        "/v1/worker/tasks/:task_id/archive" => put(super::uploads::archive),
        "/v1/worker/tasks/:task_id/deliverable/artifacts/:artifact_id" => put(super::uploads::artifact).delete(reports::delete_artifact),
        "/v1/worker/tasks/:task_id/deliverable/links/:link_id" => put(reports::register_link).delete(reports::delete_link),
}
