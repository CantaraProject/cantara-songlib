/*!
This library contains functions to import, parse and export song files of different formats.
It is used in the Cantara project for song import and generation of song slides and music sheets.

# Overview

Churches and other groups who want to sing together as a group often need to export songs to different formats.
While the musicians need the songs in a music-sheet like format, the audience most often is interested in the lyrics only.
The Cantara project tries to unify these requirements by providing a simple text format for songs which can be used to generate different output formats.
The song format is a simple and easy to read text format which can be used to write songs in plain text files.
The crate handles the import of these song files and provides a [`song::Song`] struct which can be used to generate different output formats.

# The pipeline

Everything goes through one type. An importer reads a file into a [`song::Song`],
and an exporter turns that song into an output format:

```text
.song     ─┐                          ┌─► slides   (JSON for the presentation)
.song.yml  ├─► importer ─► Song ─► exporter ─► LilyPond (.ly, SVG, PDF)
.ccli      │                          ├─► ABC      (.abc)
.cssf     ─┘                          └─► text     (plain, Markdown, Telegram, …)
```

Because the model sits in the middle, every input format gains every output
format. See the [`song`] module for how a song is represented — parts, singing
orders, several voices, multiple languages and metadata.

# Import formats

- The Cantara classic song format (lyrics only), see [`importer::classic_song`].
- The YAML song format (lyrics and scores), see [`importer::song_yml`].
- CCLI SongSelect exports (lyrics only), see [`importer::ccli`].
- SongBeamer song files (`.sng`, lyrics only), see [`importer::songbeamer`].
- The cssf song format (lyrics and scores), see [`importer::cssf`]. (under construction)

# Export formats

- Presentation slides, see [`exporter::slides`].
- Lyrics with the chords over the syllables, see [`chord_text`].
- LilyPond sheet music, see [`exporter::lilypond`].
- ABC notation, see [`exporter::abc`].
- Plain text and templated markup, see [`exporter::text`].
- SongBeamer song files (`.sng`), see [`exporter::songbeamer`].

# Example

```
use cantara_songlib::importer::song_yml;
use cantara_songlib::exporter::lilypond::{lilypond_from_song, LilypondSettings};

let yml = r#"
version: 0.1
title: Example
score:
  key: c major
  time: 4/4
parts:
  - type: stanza
    contents:
    - type: voice
      number: 1
      content: c4 d e f
    - type: lyrics
      number: 1
      content: one two three four
"#;

let song = song_yml::import_from_yml_string(yml).unwrap();
assert_eq!(song.title, "Example");

let sheet = lilypond_from_song(&song, &LilypondSettings::default()).unwrap();
assert!(sheet.contains("\\score"));
```
*/

use importer::classic_song::slides_from_classic_song;
use importer::errors::*;
use slides::{Slide, SlideSettings};
use std::error::Error;
use std::path::{Path, PathBuf};


pub mod song;

/// Compiles the Rust examples in `docs/` as doc tests so that the prose
/// documentation cannot drift away from the API without the build noticing.
///
/// This type exists only while running doc tests and is not part of the API.
#[cfg(doctest)]
#[doc = include_str!("../docs/data-model.md")]
#[doc = include_str!("../docs/abc-export.md")]
#[doc = include_str!("../docs/ccli-import.md")]
#[doc = include_str!("../docs/songbeamer.md")]
#[doc = include_str!("../docs/meta-information.md")]
#[doc = include_str!("../docs/complex-slides.md")]
#[doc = include_str!("../docs/text-export.md")]
#[doc = include_str!("../docs/transposing.md")]
#[doc = include_str!("../docs/chords.md")]
#[doc = include_str!("../docs/c-interface.md")]
pub struct DocumentationExamples;

pub mod importer;

/// A minimal base64 codec, used by the SongBeamer formats
pub mod base64;

/// The filetypes which are supported as input/output
pub mod filetypes;

/// The handling of song presentation slides
pub mod slides;

pub mod templating;

/// Metadata templates in the syntax of Cantara 2
pub mod legacy_template;

/// A song file of any format, ready to be presented
pub mod document;

/// The C interface
pub mod ffi;

/// Music theory primitives shared by the notation exporters: pitches, keys and
/// intervals
pub mod music;

/// Chord symbols: reading the LilyPond `\chordmode` notation songs are
/// written in
pub(crate) mod chords;

/// Transposing a song into another key
pub mod transpose;

/// This module writes the chords of a song over its words.
pub mod chord_text;

pub mod exporter;

/// Create presentation slides from a song file, whatever format it is in.
///
/// The format is detected from the file name — see
/// [`importer::import_song_from_file`] for the list. Classic `.song` files take
/// a dedicated path because that format encodes the presentation order in the
/// file itself, including the spoiler blocks that the generic converter cannot
/// reconstruct from a [`song::Song`].
///
/// # Errors
/// [`importer::errors::CantaraFileDoesNotExistError`] if the path does not
/// exist, or whatever the importer reports.
pub fn slides_from_file(
    file_path: impl AsRef<Path>,
    slide_settings: &SlideSettings,
) -> Result<Vec<Slide>, Box<dyn Error>> {
    let file_path = file_path.as_ref();

    if !file_path.exists() {
        return Err(Box::new(CantaraFileDoesNotExistError));
    }

    let file_type = filetypes::FileType::from_path(file_path).ok_or_else(|| {
        Box::new(CantaraImportUnknownFileExtensionError {
            file_extension: file_path
                .extension()
                .and_then(|extension| extension.to_str())
                .unwrap_or("")
                .to_string(),
        })
    })?;

    if file_type == filetypes::FileType::ClassicSongFile {
        let content = importer::read_text_file(file_path)?;
        let backup_title = file_path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default()
            .to_string();
        return Ok(slides_from_classic_song(&content, slide_settings, backup_title));
    }

    let song = importer::import_song_from_file(file_path)?;
    Ok(exporter::slides::slides_from_song(&song, slide_settings))
}

/// Create a presentation from a file and return the slides or an error if something went wrong.
///
/// Prefer [`slides_from_file`], which
/// accepts any `AsRef<Path>`.
pub fn create_presentation_from_file(
    file_path: PathBuf,
    slide_settings: SlideSettings,
) -> Result<Vec<Slide>, Box<dyn Error>> {
    slides_from_file(file_path, &slide_settings)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::{create_presentation_from_file, slides::SlideSettings};

    use super::song::Song;

    #[test]
    fn create_example_song() {
        let song: Song = Song::new("Test Song");
        assert_eq!(song.title, "Test Song");
        assert_eq!(song.part_count(), 0);
        assert_eq!(song.parts().len(), 0)
    }

    #[test]
    fn test_file_does_not_exist_error() {
        let file_path: PathBuf = "Ich existiere nicht.song".into();
        let slide_settings: SlideSettings = SlideSettings::default();
        
        assert!(
            create_presentation_from_file(file_path, slide_settings)
            .is_err()
        )
    }
}
