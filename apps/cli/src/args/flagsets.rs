//! The exact accepted-flag table for every command.
//!
//! Kept in one place so a command's grammar is visible next to its neighbors and cannot
//! silently drift from the parser. Global `--json` and `--help`/`-h` are implicit.

use super::flags::{flag, switch, FlagDef};

pub(super) const LIST_TASKS: &[FlagDef] = &[
    flag("--limit"),
    flag("--status"),
    flag("--parent-task-id"),
    flag("--space"),
    flag("--claimed-worker-id"),
    flag("--owner-worker-id"),
    flag("--cursor"),
];

pub(super) const TREE: &[FlagDef] = &[flag("--direction"), flag("--max-depth"), flag("--limit")];

pub(super) const ACTIVITY: &[FlagDef] = &[flag("--after"), flag("--limit")];

pub(super) const SUBMIT: &[FlagDef] = &[
    flag("--idempotency-key"),
    flag("--file"),
    flag("--title"),
    flag("--prompt"),
    flag("--parent-task-id"),
    flag("--source-task-id"),
    flag("--depends-on"),
    flag("--space"),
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

pub(super) const RETRY: &[FlagDef] = &[flag("--idempotency-key")];

pub(super) const CREATE_TASK: &[FlagDef] = &[
    flag("--idempotency-key"),
    flag("--title"),
    flag("--prompt"),
    flag("--space"),
    switch("--repeat"),
];

pub(super) const TRIGGER: &[FlagDef] = &[flag("--idempotency-key")];

pub(super) const IMPORT: &[FlagDef] = &[flag("--file"), flag("--idempotency-key")];

pub(super) const UPDATE_TASK: &[FlagDef] = &[
    flag("--idempotency-key"),
    flag("--depends-on"),
    flag("--title"),
    flag("--prompt"),
    flag("--space"),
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

pub(super) const CANCEL: &[FlagDef] = &[flag("--idempotency-key"), flag("--reason")];

pub(super) const FINISH: &[FlagDef] = &[flag("--idempotency-key")];

pub(super) const TAKE: &[FlagDef] = &[flag("--idempotency-key")];

pub(super) const DOWNLOAD: &[FlagDef] = &[flag("--output")];

pub(super) const ENROLL: &[FlagDef] = &[flag("--ttl-seconds"), flag("--suggested-worker-id")];

pub(super) const UPDATE_WORKER: &[FlagDef] =
    &[flag("--permission-tier"), flag("--name"), flag("--role")];

pub(super) const SPACE_NAME: &[FlagDef] = &[flag("--name")];

pub(super) const CAPABILITY_ADD: &[FlagDef] = &[flag("--description")];

pub(super) const UPDATE_POLICY: &[FlagDef] = &[flag("--auto-approve")];

pub(super) const WATCH: &[FlagDef] = &[flag("--cursor"), flag("--limit"), flag("--timeout")];

pub(super) const UPDATE_PROMPT: &[FlagDef] = &[flag("--file")];

pub(super) const LINK: &[FlagDef] = &[flag("--title")];

pub(super) const RESULT: &[FlagDef] = &[switch("--check"), switch("--status")];

pub(super) const LOCAL_SWITCH: &[FlagDef] = &[switch("--local")];

pub(super) const REVOKE: &[FlagDef] = &[switch("--all"), switch("--local")];

pub(super) const PAUSE: &[FlagDef] = &[flag("--request-id")];

pub(super) const RESUME: &[FlagDef] = &[flag("--request-id"), flag("--message")];

pub(super) const APPEND: &[FlagDef] = &[flag("--request-id"), flag("--message"), switch("--steer")];
