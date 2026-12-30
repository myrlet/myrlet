//! All-in-one deployment regression over the real `docker/myrlet-start.sh` entrypoint.
//!
//! The modules separate the entrypoint fixture from the startup/recovery scenarios and
//! from the unexpected-exit scenarios, so each file has one topic.

mod entrypoint;
mod environment;
mod exits;
mod health;
mod lifecycle;
