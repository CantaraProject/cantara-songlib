//! The C interface.
//!
//! It lets programs in other languages use this library — first of all
//! Cantara 2, which is written in Free Pascal. `docs/c-interface.md` describes
//! it from the caller's side, `target/cantarasonglib.h` is the header.
//!
//! The rules are the same for every function:
//!
//! * Strings are UTF-8 and end with a NUL.
//! * A returned `char *` belongs to the caller and has to be given back to
//!   [`cantara_string_free`]; only [`cantara_songlib_version`] is an exception.
//! * A null pointer as the result means failure. Functions with an `error`
//!   parameter then store a message there, which has to be freed as well.
//!   `error` may be null if the message is of no interest.
//! * A null pointer as an argument is a failure, not a crash.
//! * A panic never crosses the border; it is reported as a failure.

use std::ffi::{c_char, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};

use serde::de::DeserializeOwned;
use serde_json::json;

use crate::document::SongDocument;
use crate::exporter::abc::abc_from_song;
use crate::exporter::lilypond::lilypond_from_song;
use crate::exporter::song_yml::song_yml_from_song;
use crate::exporter::songbeamer::sng_from_song;
use crate::exporter::text::text_from_song;
use crate::filetypes::FileType;
use crate::slides::SlideSettings;

/// Runs the body of an interface function and hands its error to the caller.
///
/// # Safety
/// `error` is null or valid for writing a pointer.
unsafe fn guard<T>(
    error: *mut *mut c_char,
    body: impl FnOnce() -> Result<*mut T, String>,
) -> *mut T {
    let message = match catch_unwind(AssertUnwindSafe(body)) {
        Ok(Ok(result)) => {
            if !error.is_null() {
                unsafe { *error = std::ptr::null_mut() };
            }
            return result;
        }
        Ok(Err(message)) => message,
        Err(_) => "internal error in cantara-songlib".to_string(),
    };
    if !error.is_null() {
        unsafe { *error = into_c_string(message) };
    }
    std::ptr::null_mut()
}

/// Hands a string over to the caller. A NUL inside of it, which C could not
/// represent, is left out.
fn into_c_string(mut text: String) -> *mut c_char {
    text.retain(|character| character != '\0');
    CString::new(text).unwrap_or_default().into_raw()
}

/// # Safety
/// `text` is null or points to a NUL-terminated string.
unsafe fn read_c_string<'a>(text: *const c_char, name: &str) -> Result<&'a str, String> {
    if text.is_null() {
        return Err(format!("{name} is null"));
    }
    unsafe { CStr::from_ptr(text) }
        .to_str()
        .map_err(|_| format!("{name} is not valid UTF-8"))
}

/// # Safety
/// `song` is null or a song that has not been freed yet.
unsafe fn read_song<'a>(song: *const SongDocument) -> Result<&'a SongDocument, String> {
    unsafe { song.as_ref() }.ok_or_else(|| "song is null".to_string())
}

/// # Safety
/// `settings` is null or points to a NUL-terminated string.
unsafe fn read_settings<T: DeserializeOwned>(settings: *const c_char) -> Result<T, String> {
    serde_json::from_str(unsafe { read_c_string(settings, "settings") }?)
        .map_err(|error| format!("settings: {error}"))
}

/// The version of this library, e.g. `0.8.0`. Must not be freed.
#[unsafe(no_mangle)]
pub extern "C" fn cantara_songlib_version() -> *const c_char {
    concat!(env!("CARGO_PKG_VERSION"), "\0").as_ptr().cast()
}

/// Free a string returned by this library. Null is ignored.
///
/// # Safety
/// `text` is null or was returned by this library and not freed yet.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cantara_string_free(text: *mut c_char) {
    if !text.is_null() {
        drop(unsafe { CString::from_raw(text) });
    }
}

/// Read a song file. Free the result with [`cantara_song_free`].
///
/// Fails if the file cannot be read or has an unknown extension. A file whose
/// content makes no sense yields a song without lyrics, see
/// [`cantara_song_info`].
///
/// # Safety
/// `path` is null or a NUL-terminated string, `error` is null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cantara_song_open_file(
    path: *const c_char,
    error: *mut *mut c_char,
) -> *mut SongDocument {
    unsafe {
        guard(error, || {
            let path = read_c_string(path, "path")?;
            let song = SongDocument::open(path).map_err(|error| error.to_string())?;
            Ok(Box::into_raw(Box::new(song)))
        })
    }
}

/// Read a song from a text. Free the result with [`cantara_song_free`].
///
/// `file_name` tells the format, and the title if the text does not state one.
///
/// # Safety
/// `content` and `file_name` are null or NUL-terminated strings, `error` is
/// null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cantara_song_open_text(
    content: *const c_char,
    file_name: *const c_char,
    error: *mut *mut c_char,
) -> *mut SongDocument {
    unsafe {
        guard(error, || {
            let content = read_c_string(content, "content")?;
            let file_name = read_c_string(file_name, "file_name")?;
            let song = SongDocument::from_content(content, file_name)
                .map_err(|error| error.to_string())?;
            Ok(Box::into_raw(Box::new(song)))
        })
    }
}

/// Free a song. Null is ignored.
///
/// # Safety
/// `song` is null or was returned by this library and not freed yet.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cantara_song_free(song: *mut SongDocument) {
    if !song.is_null() {
        drop(unsafe { Box::from_raw(song) });
    }
}

/// Everything there is to know about a song, as a JSON object:
///
/// * `format`: `"song"`, `"ccli"`, `"yaml"`, `"cssf"` or `"songbeamer"`
/// * `title`: the title
/// * `tags`: an object with all tags, including the title
/// * `lyrics`: an array with the lines in singing order; `""` separates two
///   blocks, `"---"` the two languages of a block
/// * `error`: why the content could not be understood, or `null`
///
/// # Safety
/// `song` is null or a song that has not been freed yet.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cantara_song_info(song: *const SongDocument) -> *mut c_char {
    unsafe {
        guard(std::ptr::null_mut(), || {
            let song = read_song(song)?;
            let info = json!({
                "format": format_name(song.file_type()),
                "title": song.title(),
                "tags": song.tags(),
                "lyrics": song.lyrics(),
                "error": song.import_error(),
            });
            Ok(into_c_string(info.to_string()))
        })
    }
}

/// The slides of a song, as a JSON array of [`crate::slides::Slide`].
///
/// `settings` is a JSON object with the fields of
/// [`crate::slides::SlideSettings`]; those left out have their default value.
///
/// # Safety
/// `song` is null or a song that has not been freed yet, `settings` is null or
/// a NUL-terminated string, `error` is null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cantara_song_slides(
    song: *const SongDocument,
    settings: *const c_char,
    error: *mut *mut c_char,
) -> *mut c_char {
    unsafe {
        guard(error, || {
            let song = read_song(song)?;
            let settings: SlideSettings = read_settings(settings)?;
            serde_json::to_string(&song.slides(&settings))
                .map(into_c_string)
                .map_err(|error| error.to_string())
        })
    }
}

/// Render a Handlebars template with the tags of a song.
///
/// Fails if the template is malformed.
///
/// # Safety
/// `song` is null or a song that has not been freed yet, `meta_template` is
/// null or a NUL-terminated string, `error` is null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cantara_song_render_meta(
    song: *const SongDocument,
    meta_template: *const c_char,
    error: *mut *mut c_char,
) -> *mut c_char {
    unsafe {
        guard(error, || {
            read_song(song)?
                .render_meta(read_c_string(meta_template, "meta_template")?)
                .map(into_c_string)
                .map_err(|error| error.to_string())
        })
    }
}

/// A song as the content of a classic `.song` file.
///
/// # Safety
/// `song` is null or a song that has not been freed yet.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cantara_song_to_classic(song: *const SongDocument) -> *mut c_char {
    unsafe {
        guard(std::ptr::null_mut(), || {
            Ok(into_c_string(read_song(song)?.to_classic_song()))
        })
    }
}

/// The lyrics as plain text, Markdown, Telegram markup or in a template of your
/// own.
///
/// `settings` is a JSON object with the fields of
/// [`crate::exporter::text::TextSettings`]; those left out have their default
/// value.
///
/// # Safety
/// `song` is null or a song that has not been freed yet, `settings` is null or
/// a NUL-terminated string, `error` is null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cantara_song_to_text(
    song: *const SongDocument,
    settings: *const c_char,
    error: *mut *mut c_char,
) -> *mut c_char {
    unsafe {
        guard(error, || {
            let song = read_song(song)?.song()?;
            let settings = read_settings(settings)?;
            text_from_song(&song, &settings)
                .map(into_c_string)
                .map_err(|error| error.to_string())
        })
    }
}

/// The song as a LilyPond score. Fails if it has neither notes nor lyrics.
///
/// `settings` is a JSON object with the fields of
/// [`crate::exporter::lilypond::LilypondSettings`]; those left out have their default
/// value.
///
/// # Safety
/// `song` is null or a song that has not been freed yet, `settings` is null or
/// a NUL-terminated string, `error` is null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cantara_song_to_lilypond(
    song: *const SongDocument,
    settings: *const c_char,
    error: *mut *mut c_char,
) -> *mut c_char {
    unsafe {
        guard(error, || {
            let song = read_song(song)?.song()?;
            let settings = read_settings(settings)?;
            lilypond_from_song(&song, &settings).map(into_c_string)
        })
    }
}

/// The song in ABC notation. Fails if it has neither notes nor lyrics.
///
/// `settings` is a JSON object with the fields of
/// [`crate::exporter::abc::AbcSettings`]; those left out have their default
/// value.
///
/// # Safety
/// `song` is null or a song that has not been freed yet, `settings` is null or
/// a NUL-terminated string, `error` is null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cantara_song_to_abc(
    song: *const SongDocument,
    settings: *const c_char,
    error: *mut *mut c_char,
) -> *mut c_char {
    unsafe {
        guard(error, || {
            let song = read_song(song)?.song()?;
            let settings = read_settings(settings)?;
            abc_from_song(&song, &settings).map(into_c_string)
        })
    }
}

/// The song as the text of a SongBeamer file (`.sng`).
///
/// SongBeamer needs a UTF-8 byte order mark in front of it, which the caller
/// has to write.
///
/// `settings` is a JSON object with the fields of
/// [`crate::exporter::songbeamer::SngExportSettings`]; those left out have their default
/// value.
///
/// # Safety
/// `song` is null or a song that has not been freed yet, `settings` is null or
/// a NUL-terminated string, `error` is null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cantara_song_to_songbeamer(
    song: *const SongDocument,
    settings: *const c_char,
    error: *mut *mut c_char,
) -> *mut c_char {
    unsafe {
        guard(error, || {
            let song = read_song(song)?.song()?;
            let settings = read_settings(settings)?;
            Ok(into_c_string(sng_from_song(&song, &settings)))
        })
    }
}

/// The song as the content of a `.song.yml` file.
///
/// # Safety
/// `song` is null or a song that has not been freed yet, `error` is null or
/// writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cantara_song_to_yaml(
    song: *const SongDocument,
    error: *mut *mut c_char,
) -> *mut c_char {
    unsafe {
        guard(error, || {
            let song = read_song(song)?.song()?;
            song_yml_from_song(&song).map(into_c_string)
        })
    }
}

/// Everything the library knows about a song, as JSON: a [`crate::song::Song`].
///
/// # Safety
/// `song` is null or a song that has not been freed yet, `error` is null or
/// writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cantara_song_to_json(
    song: *const SongDocument,
    error: *mut *mut c_char,
) -> *mut c_char {
    unsafe {
        guard(error, || {
            let song = read_song(song)?.song()?;
            serde_json::to_string(&song)
                .map(into_c_string)
                .map_err(|error| error.to_string())
        })
    }
}

/// Turn a metadata template of Cantara 2 (`{%author%}{author}`) into a
/// Handlebars template. One that is Handlebars already is not changed.
///
/// # Safety
/// `source` is null or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cantara_convert_meta_syntax(source: *const c_char) -> *mut c_char {
    unsafe {
        guard(std::ptr::null_mut(), || {
            let source = read_c_string(source, "source")?;
            Ok(into_c_string(crate::legacy_template::convert_meta_syntax(source)))
        })
    }
}

fn format_name(file_type: FileType) -> &'static str {
    match file_type {
        FileType::ClassicSongFile => "song",
        FileType::CCLISongselectFile => "ccli",
        FileType::SongYaml => "yaml",
        FileType::CSSF => "cssf",
        FileType::SongBeamer => "songbeamer",
    }
}
