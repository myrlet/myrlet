//! Shared CLI harness and fixtures.
#![allow(unused_imports)]

mod events;
mod fixtures;
mod harness;
mod local;

pub(crate) use events::*;
pub(crate) use fixtures::*;
pub(crate) use harness::*;
pub(crate) use local::*;

pub(crate) use std::collections::HashMap;
pub(crate) use std::path::{Path, PathBuf};
pub(crate) use std::process::ExitCode;
pub(crate) use std::sync::{Arc, Mutex};

pub(crate) use axum::body::Body;
pub(crate) use axum::extract::State;
pub(crate) use axum::http::StatusCode;
pub(crate) use axum::response::{IntoResponse, Response};
pub(crate) use axum::routing::{delete, get, post};
pub(crate) use axum::{Json, Router};
pub(crate) use myrlet_protocol::{ExecutorKind, TaskDefinition, WorkerCredentials, WorkerId};
pub(crate) use myrlet_worker::{build_startup_prompt, SubmitRequest};
pub(crate) use serde_json::{json, Value};
