//! A computer-generated furnished room and a phone-like walk through it.
//!
//! The output has the form that 3D reconstruction tools read, plus the exact
//! answers: camera positions, depth, motion, shape and known distances. The
//! crate's `README.md` describes the files, axes and units.

pub mod cli;
pub mod lens;
pub mod math;
pub mod options;
pub mod output;
pub mod render;
pub mod room;
mod texture;
pub mod walk;
