//! The Stremio add-on protocol: manifests, catalogs, titles, streams and subtitles.

pub mod client;
mod lenient;
pub mod manifest;
pub mod meta;
pub mod release;
pub mod stream;

pub use client::Client;
pub use manifest::{Catalog, Manifest};
pub use meta::{Meta, PosterShape, Video};
pub use stream::{Source, Stream, Subtitle, Torrent};
