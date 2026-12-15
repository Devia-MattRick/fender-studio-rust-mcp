#![forbid(unsafe_code)]
//! Plane 2: Offline `.song` Copy-on-Write ZIP/XML/UBJSON parser, patcher, shapes, chords, and diff.

pub mod archive;
pub mod chords;
pub mod diff;
pub mod midi_events;
pub mod parser;
pub mod presets;
pub mod shapes;
pub mod ubjson;
pub mod xml_splice;

/// Returns the canonical crate name.
pub fn crate_name() -> &'static str {
    "fsp-song"
}
