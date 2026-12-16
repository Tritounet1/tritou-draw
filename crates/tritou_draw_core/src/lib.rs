//! Core of tritou-draw: animated 2D vector illustrations, designed to be written and edited
//! by an AI agent (JSON scene, hierarchical pieces with pivots, keyframed clips).

pub mod anim;
pub mod check;
pub mod color;
mod error;
pub mod eval;
pub mod export;
pub mod geom;
pub mod inspect;
pub mod ops;
pub mod path;
pub mod pretty;
pub mod scene;

pub use error::{Error, Result};
pub use scene::Scene;
pub mod font;
pub mod render;
pub mod svg;
pub mod validate;
