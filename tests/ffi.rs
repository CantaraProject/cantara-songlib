//! The C interface, used the way a C program uses it.

use std::ffi::{c_char, CStr, CString};
use std::ptr::{null, null_mut};

use cantara_songlib::document::SongDocument;
use cantara_songlib::ffi::*;
use cantara_songlib::slides::Slide;
use serde_json::Value;

/// Take over a string from the library, freeing the original.
fn take(text: *mut c_char) -> String {
    assert!(!text.is_null(), "a string was expected");
    let copy = unsafe { CStr::from_ptr(text) }.to_str().unwrap().to_string();
    unsafe { cantara_string_free(text) };
    copy
}

fn c(text: &str) -> CString {
    CString::new(text).unwrap()
}

#[test]
fn version_is_the_one_of_the_crate() {
    let version = unsafe { CStr::from_ptr(cantara_songlib_version()) };
    assert_eq!(version.to_str().unwrap(), env!("CARGO_PKG_VERSION"));
}

#[test]
fn a_ccli_file_is_read_presented_and_converted() {
    unsafe {
        let mut error = null_mut();
        let path = c("tests/data/Weiß ich den Weg auch nicht.ccli");
        let song = cantara_song_open_file(path.as_ptr(), &mut error);
        assert!(error.is_null());

        let info: Value = serde_json::from_str(&take(cantara_song_info(song))).unwrap();
        assert_eq!(info["format"], "ccli");
        assert_eq!(info["title"], "Weiß ich den Weg auch nicht (Pax Dei)");
        assert_eq!(info["tags"]["ccli_song_number"], "5973691");
        assert_eq!(info["lyrics"].as_array().unwrap().len(), 3 * 4 + 2);
        assert_eq!(info["error"], Value::Null);

        let settings = c(r#"{"title_slide": false, "empty_last_slide": false, "max_lines": 2}"#);
        let slides = take(cantara_song_slides(song, settings.as_ptr(), &mut error));
        let slides: Vec<Slide> = serde_json::from_str(&slides).unwrap();
        assert_eq!(slides.len(), 6);

        // Cantara 2 knew this tag by another name.
        let template = c("{{#if [ccli-songnumber]}}No. {{[ccli-songnumber]}}{{/if}}");
        let meta = take(cantara_song_render_meta(song, template.as_ptr(), &mut error));
        assert_eq!(meta, "No. 5973691");

        // Written out and read again it is still the same song.
        let classic = c(&take(cantara_song_to_classic(song)));
        let name = c("x.song");
        let again = cantara_song_open_text(classic.as_ptr(), name.as_ptr(), &mut error);
        let info_again: Value = serde_json::from_str(&take(cantara_song_info(again))).unwrap();
        assert_eq!(info_again["lyrics"], info["lyrics"]);
        assert_eq!(info_again["title"], info["title"]);

        cantara_song_free(again);
        cantara_song_free(song);
    }
}

#[test]
fn failures_come_with_a_message() {
    unsafe {
        let mut error = null_mut();

        let path = c("tests/data/does not exist.song");
        assert!(cantara_song_open_file(path.as_ptr(), &mut error).is_null());
        assert!(!take(error).is_empty());

        // The message is optional.
        assert!(cantara_song_open_file(path.as_ptr(), null_mut()).is_null());

        let (content, name) = (c("text"), c("picture.png"));
        assert!(cantara_song_open_text(content.as_ptr(), name.as_ptr(), &mut error).is_null());
        assert!(take(error).contains("png"));

        let name = c("a.song");
        let song = cantara_song_open_text(content.as_ptr(), name.as_ptr(), &mut error);
        assert!(error.is_null(), "success has to reset the error");

        let template = c("{{#if author}}never closed");
        assert!(cantara_song_render_meta(song, template.as_ptr(), &mut error).is_null());
        take(error);

        let settings = c("no json");
        assert!(cantara_song_slides(song, settings.as_ptr(), &mut error).is_null());
        assert!(take(error).starts_with("settings:"));

        cantara_song_free(song);
    }
}

type Export = unsafe extern "C" fn(*const SongDocument, *const c_char, *mut *mut c_char) -> *mut c_char;

/// Exports a song that has to be exportable.
fn export(song: *const SongDocument, export: Export, settings: &str) -> String {
    let mut error = null_mut();
    let settings = c(settings);
    let result = unsafe { export(song, settings.as_ptr(), &mut error) };
    if !error.is_null() {
        panic!("{}", take(error));
    }
    take(result)
}

#[test]
fn a_song_is_exported_to_every_format() {
    unsafe {
        let mut error = null_mut();
        let path = c("tests/data/Amazing Grace.song.yml");
        let song = cantara_song_open_file(path.as_ptr(), &mut error);

        let plain = export(song, cantara_song_to_text, "{}");
        assert!(plain.starts_with("Amazing Grace"), "{plain}");
        let markdown = export(song, cantara_song_to_text, r#"{"format": "markdown"}"#);
        assert!(markdown.starts_with("# Amazing Grace"), "{markdown}");
        let own = export(song, cantara_song_to_text, r#"{"format": {"custom": "<{{title}}>"}}"#);
        assert_eq!(own.trim(), "<Amazing Grace>");

        let lilypond = export(song, cantara_song_to_lilypond, r#"{"paper_size": "a5"}"#);
        assert!(lilypond.contains("\\score") && lilypond.contains("a5"), "{lilypond}");
        let font = r#"{"font": {"specific": {"family": "Arial"}}}"#;
        assert!(export(song, cantara_song_to_lilypond, font).contains("Arial"));

        let abc = export(song, cantara_song_to_abc, r#"{"unit_note_length": "1/8"}"#);
        assert!(abc.contains("\nL:1/8") && abc.contains("\nK:"), "{abc}");

        let sng = export(song, cantara_song_to_songbeamer, r#"{"editor": "Test"}"#);
        assert!(sng.contains("#Editor=Test\r\n"), "{sng}");

        let json: Value =
            serde_json::from_str(&take(cantara_song_to_json(song, &mut error))).unwrap();
        assert_eq!(json["title"], "Amazing Grace");

        // The YAML is the same song again.
        let yaml = c(&take(cantara_song_to_yaml(song, &mut error)));
        let name = c("x.song.yml");
        let again = cantara_song_open_text(yaml.as_ptr(), name.as_ptr(), &mut error);
        assert_eq!(export(again, cantara_song_to_abc, "{}"), export(song, cantara_song_to_abc, "{}"));

        cantara_song_free(again);
        cantara_song_free(song);
    }
}

#[test]
fn a_classic_song_is_exported_under_the_name_of_its_file() {
    unsafe {
        let mut error = null_mut();
        let (content, name) = (c("La la la"), c("My Song.song"));
        let song = cantara_song_open_text(content.as_ptr(), name.as_ptr(), &mut error);

        let text = export(song, cantara_song_to_text, "{}");
        assert!(text.starts_with("My Song") && text.contains("La la la"), "{text}");

        cantara_song_free(song);
    }
}

#[test]
fn an_export_that_is_not_possible_says_why() {
    unsafe {
        let mut error = null_mut();
        let settings = c("{}");
        for (content, name) in [("", "a.song"), ("title: [", "a.song.yml")] {
            let (content, name) = (c(content), c(name));
            let song = cantara_song_open_text(content.as_ptr(), name.as_ptr(), &mut error);
            assert!(!song.is_null());
            assert!(cantara_song_to_text(song, settings.as_ptr(), &mut error).is_null());
            assert!(!take(error).is_empty());
            assert!(cantara_song_to_yaml(song, &mut error).is_null());
            assert!(!take(error).is_empty());
            cantara_song_free(song);
        }

        let (content, name) = (c("La la"), c("a.song"));
        let song = cantara_song_open_text(content.as_ptr(), name.as_ptr(), &mut error);
        let unknown = c(r#"{"format": "word"}"#);
        assert!(cantara_song_to_text(song, unknown.as_ptr(), &mut error).is_null());
        assert!(take(error).starts_with("settings:"));
        assert!(cantara_song_to_abc(null(), settings.as_ptr(), &mut error).is_null());
        assert_eq!(take(error), "song is null");
        cantara_song_free(song);
    }
}

#[test]
fn null_and_broken_text_are_failures_and_no_crash() {
    unsafe {
        let mut error = null_mut();
        assert!(cantara_song_open_file(null(), &mut error).is_null());
        assert_eq!(take(error), "path is null");

        let latin1 = CString::new(b"f\xfcr".to_vec()).unwrap();
        assert!(cantara_song_open_file(latin1.as_ptr(), &mut error).is_null());
        assert_eq!(take(error), "path is not valid UTF-8");

        assert!(cantara_song_info(null()).is_null());
        assert!(cantara_song_to_classic(null()).is_null());
        assert!(cantara_convert_meta_syntax(null()).is_null());
        cantara_song_free(null_mut());
        cantara_string_free(null_mut());
    }
}

#[test]
fn old_templates_are_converted() {
    let source = c("{%author%}Autor: {author}");
    let converted = take(unsafe { cantara_convert_meta_syntax(source.as_ptr()) });
    assert_eq!(converted, "{{#if author}}Autor: {{author}}{{/if}}");
}
