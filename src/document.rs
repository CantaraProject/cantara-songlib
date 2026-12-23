//! A song file as a program for presenting songs needs it.
//!
//! [`SongDocument`] answers the questions such a program has about a file —
//! what are its tags, what is sung, what do the slides look like — without the
//! caller having to know which format it is dealing with. The
//! [C interface](crate::ffi) is a thin layer on top of it.
//!
//! ```
//! use cantara_songlib::document::SongDocument;
//!
//! let song = SongDocument::open("tests/data/ExampleCCLISong1.ccli")?;
//!
//! assert_eq!(song.title(), "Example Song");
//! assert_eq!(song.lyrics()[0], "Lorem ipsum dolor sit amet,");
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use std::collections::BTreeMap;
use std::error::Error;
use std::path::Path;

use handlebars::TemplateError;

use crate::exporter::classic_song::write_song;
use crate::exporter::slides::{blocks_from_song, slides_from_song};
use crate::filetypes::FileType;
use crate::importer::classic_song::{import_song, read_blocks, slides_from_classic_song};
use crate::importer::errors::CantaraImportUnknownFileExtensionError;
use crate::importer::{import_song_from_content, read_text_file};
use crate::slides::{Slide, SlideSettings};
use crate::song::Song;
use crate::templating::{variables_for_song, MetaTemplate};

/// A song file that has been read.
pub struct SongDocument {
    file_type: FileType,
    title: String,
    tags: BTreeMap<String, String>,
    lyrics: Vec<String>,
    import_error: Option<String>,
    source: Source,
}

/// What the slides are made from.
enum Source {
    /// A classic `.song` file states its presentation itself, so the slides
    /// come from the text and not from a [`Song`].
    Classic(String),
    Song(Box<Song>),
}

impl SongDocument {
    /// Read a song file.
    ///
    /// The format is told by the file name, except for `.txt` files, which are
    /// either a CCLI export or in the classic format; see
    /// [`FileType::from_name_and_content`].
    ///
    /// # Errors
    /// If the file cannot be read or its extension is unknown. A file that
    /// *can* be read but makes no sense is not an error: it yields a document
    /// without lyrics, whose [`SongDocument::import_error`] tells what is
    /// wrong. An editor has to be able to open such a file, after all.
    pub fn open(path: impl AsRef<Path>) -> Result<SongDocument, Box<dyn Error>> {
        let path = path.as_ref();
        let content = read_text_file(path)?;
        let file_name = path
            .file_name()
            .map(|name| name.to_string_lossy())
            .unwrap_or_default();
        SongDocument::from_content(&content, &file_name)
    }

    /// Read a song from the content of a file called `file_name`.
    ///
    /// The file need not exist. Its name tells the format, and the title in
    /// case the content does not state one.
    ///
    /// # Errors
    /// If the extension of the file name is unknown.
    pub fn from_content(content: &str, file_name: &str) -> Result<SongDocument, Box<dyn Error>> {
        let name = Path::new(file_name);
        let file_type = FileType::from_name_and_content(name, content).ok_or_else(|| {
            CantaraImportUnknownFileExtensionError {
                file_extension: name
                    .extension()
                    .map(|extension| extension.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            }
        })?;
        let backup_title = title_from_file_name(file_name);

        Ok(match file_type {
            FileType::ClassicSongFile => SongDocument::from_classic(content, backup_title),
            _ => SongDocument::from_structured(content, file_type, file_name, backup_title),
        })
    }

    fn from_classic(content: &str, backup_title: String) -> SongDocument {
        let song = read_blocks(content);
        let mut tags: BTreeMap<String, String> = song.metadata.into_iter().collect();
        let title = tags.entry("title".to_string()).or_insert(backup_title);

        SongDocument {
            file_type: FileType::ClassicSongFile,
            title: title.clone(),
            tags,
            lyrics: join_blocks(&song.blocks, &song.secondary_blocks),
            import_error: None,
            source: Source::Classic(content.to_string()),
        }
    }

    fn from_structured(
        content: &str,
        file_type: FileType,
        file_name: &str,
        backup_title: String,
    ) -> SongDocument {
        let (mut song, import_error) =
            match import_song_from_content(content, file_type, file_name) {
                Ok(song) => (song, None),
                Err(error) => (Song::new(""), Some(error.to_string())),
            };
        if song.title.trim().is_empty() {
            song.title = backup_title;
        }

        SongDocument {
            file_type,
            title: song.title.clone(),
            tags: variables_for_song(&song),
            lyrics: join_blocks(&blocks_from_song(&song, None), &[]),
            import_error,
            source: Source::Song(Box::new(song)),
        }
    }

    /// The format the song was read from.
    pub fn file_type(&self) -> FileType {
        self.file_type
    }

    /// The title, taken from the file name if the file does not state one.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// All tags including the title, with lower-case keys.
    pub fn tags(&self) -> &BTreeMap<String, String> {
        &self.tags
    }

    /// Everything that is sung, line by line and in singing order.
    ///
    /// A blank line separates two blocks, a line `---` the two languages of
    /// one block. Refrains are written out every time.
    pub fn lyrics(&self) -> &[String] {
        &self.lyrics
    }

    /// Why the content could not be understood, if that is the case.
    pub fn import_error(&self) -> Option<&str> {
        self.import_error.as_deref()
    }

    /// The presentation of this song.
    pub fn slides(&self, settings: &SlideSettings) -> Vec<Slide> {
        match &self.source {
            Source::Classic(content) => {
                slides_from_classic_song(content, settings, self.title.clone())
            }
            Source::Song(song) => slides_from_song(song, settings),
        }
    }

    /// Render a meta information template for this song. The result is empty
    /// if there is nothing to show.
    ///
    /// # Errors
    /// If the template is malformed.
    pub fn render_meta(&self, template: &str) -> Result<String, TemplateError> {
        Ok(MetaTemplate::parse(template)?
            .render(&self.tags)
            .unwrap_or_default())
    }

    /// The song itself, for the [exporters](crate::exporter).
    ///
    /// # Errors
    /// [`SongDocument::import_error`] if the content could not be understood:
    /// an export of it would be an empty file that looks like a song.
    pub fn song(&self) -> Result<Song, String> {
        if let Some(error) = &self.import_error {
            return Err(error.clone());
        }
        match &self.source {
            Source::Classic(content) => {
                let mut song = import_song(content).map_err(|error| error.to_string())?;
                song.title = self.title.clone();
                Ok(song)
            }
            Source::Song(song) => Ok(song.as_ref().clone()),
        }
    }

    /// This song as the content of a classic `.song` file.
    pub fn to_classic_song(&self) -> String {
        write_song(&self.tags, &self.lyrics)
    }
}

/// The file name without its extension, which for `.song.yml` files consists
/// of two.
fn title_from_file_name(file_name: &str) -> String {
    let stem = match file_name.rsplit_once('.') {
        Some((stem, _)) => stem,
        None => file_name,
    };
    stem.strip_suffix(".song").unwrap_or(stem).to_string()
}

/// Write blocks one below the other, see [`SongDocument::lyrics`].
fn join_blocks(blocks: &[Vec<String>], secondary_blocks: &[Vec<String>]) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for (index, block) in blocks.iter().enumerate() {
        if index > 0 {
            lines.push(String::new());
        }
        lines.extend_from_slice(block);
        if let Some(secondary) = secondary_blocks.get(index)
            && !secondary.is_empty()
        {
            lines.push("---".to_string());
            lines.extend_from_slice(secondary);
        }
    }
    lines
}
