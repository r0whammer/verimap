//! Turns a phone video or a folder of pictures into a 3D scan.
//!
//! The work is done by outside tools at pinned versions (docs/scan-tools.md).
//! This crate fetches them, runs them within limits, checks what they write
//! and explains what went wrong. The README lists the files of a build.

mod cameras;
pub mod cli;
mod files;
mod model;
mod path;
mod picture;
mod pictures;
mod pipeline;
mod problem;
mod report;
mod run;
mod scan;
mod space;
mod stage;
mod tools;

#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod support;
