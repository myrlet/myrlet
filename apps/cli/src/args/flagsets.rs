//! The exact accepted-flag table for every command.
//!
//! Kept in one place so a command's grammar is visible next to its neighbors and cannot
//! silently drift from the parser. Global `--json` and `--help`/`-h` are implicit.

use super::flags::{flag, switch, FlagDef};

pub(super) const TASKS_LIST: &[FlagDef] = &[
    flag("--limit"),
    flag("--status"),
    flag("--parent-task-id"),
    flag("--workspace"),
    flag("--claimed-worker-id"),
    flag("--owner-worker-id"),
    flag("--cursor"),
];

pub(super) const TASKS_TREE: &[FlagDef] =
    &[flag("--direction"), flag("--max-depth"), flag("--limit")];

pub(super) const TASKS_ACTIVITY: &[FlagDef] = &[flag("--after"), flag("--limit")];

pub(super) const TASKS_SUBMIT: &[FlagDef] = &[
    flag("--idempotency-key"),
    flag("--file"),
    flag("--title"),
    flag("--prompt"),
    flag("--parent-task-id"),
    flag("--source-task-id"),
    flag("--depends-on"),
    flag("--workspace"),
    flag("--tag"),
    flag("--input"),
    flag("--expected-output"),
    flag("--ref"),
    flag("--capability"),
    flag("--preferred-worker-id"),
    flag("--preferred-role"),
    flag("--preferred-executor-kind"),
    flag("--preferred-model"),
    flag("--timeout-seconds"),
];

pub(super) const TASKS_RETRY: &[FlagDef] = &[flag("--idempotency-key")];

pub(super) const TASKS_IMPORT: &[FlagDef] = &[flag("--file"), flag("--idempotency-key")];

pub(super) const TASKS_UPDATE: &[FlagDef] = &[
    flag("--idempotency-key"),
    flag("--depends-on"),
    flag("--title"),
    flag("--prompt"),
    flag("--workspace"),
    flag("--file"),
    flag("--capability"),
    switch("--clear-capabilities"),
    flag("--preferred-worker-id"),
    switch("--clear-preferred-worker"),
    flag("--preferred-role"),
    switch("--clear-preferred-role"),
    flag("--preferred-executor-kind"),
    switch("--clear-preferred-executor-kind"),
];

pub(super) const TASKS_CANCEL: &[FlagDef] = &[flag("--idempotency-key"), flag("--reason")];

pub(super) const TASKS_FINISH: &[FlagDef] = &[flag("--idempotency-key")];

pub(super) const TASKS_TAKE: &[FlagDef] = &[flag("--idempotency-key")];

pub(super) const WORKERS_ENROLL: &[FlagDef] =
    &[flag("--ttl-seconds"), flag("--suggested-worker-id")];

pub(super) const WORKERS_UPDATE: &[FlagDef] =
    &[flag("--permission-tier"), flag("--name"), flag("--role")];

pub(super) const WORKSPACES_NAME: &[FlagDef] = &[flag("--name")];

pub(super) const CAPABILITIES_ADD: &[FlagDef] = &[flag("--description")];

pub(super) const POLICY_SET: &[FlagDef] = &[flag("--auto-approve")];

pub(super) const EVENTS_WATCH: &[FlagDef] = &[flag("--cursor"), flag("--limit")];

pub(super) const PROMPTS_PUT: &[FlagDef] = &[flag("--file")];

pub(super) const BINDINGS_SET: &[FlagDef] = &[flag("--prompt"), flag("--skill")];

pub(super) const CONTEXT_READ: &[FlagDef] = &[flag("--cursor")];

pub(super) const DELIVERABLE_LINK_ADD: &[FlagDef] = &[flag("--title")];
