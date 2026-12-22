//! File Renamer core.
//!
//! The flow is always the same: collect files, build a preview
//! ([`engine::preview`]), then apply it ([`history::apply`]). Every applied
//! change is recorded and can be taken back ([`history::undo`]).

pub mod archive;
pub mod checksum;
pub mod crash;
pub mod engine;
pub mod episodes;
pub mod history;
pub mod identify;
pub mod media;
pub mod music;
pub mod parse;
pub mod provider;
pub mod releases;
pub mod rules;
pub mod settings;
pub mod subtitle_times;
pub mod subtitles;
pub mod template;
pub mod track_presets;
pub mod tracks;
pub mod video;
pub mod watch;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("template: {0}")]
    Template(String),
    #[error("rule: {0}")]
    Rule(String),
    #[error("{0}")]
    Http(String),
    #[error("missing_api_key")]
    MissingApiKey,
    #[error("{0}")]
    Unsupported(String),
    #[error("{0}")]
    Other(String),
}
