//! Reading files the way they turn up in real libraries.

use cantara_songlib::document::SongDocument;
use cantara_songlib::filetypes::FileType;
use cantara_songlib::importer::import_song_from_file;
use cantara_songlib::slides::SlideSettings;
use cantara_songlib::slides_from_file;

/// Write a file to a temporary folder and read it.
fn open_bytes(name: &str, bytes: &[u8]) -> SongDocument {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join(name);
    std::fs::write(&path, bytes).unwrap();
    SongDocument::open(&path).unwrap()
}

/// The document and the functions Cantara 3 uses have to agree on every file.
#[test]
fn the_slides_are_the_ones_of_slides_from_file() {
    let settings = SlideSettings {
        max_lines: Some(3),
        meta_syntax: "{{title}} {{author}}".to_string(),
        ..SlideSettings::default()
    };

    let mut compared = 0;
    for entry in std::fs::read_dir("tests/data").unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|extension| extension == "cssf") {
            continue; // the importer is not finished
        }
        let Ok(expected) = slides_from_file(&path, &settings) else {
            continue; // .txt
        };
        let document = SongDocument::open(&path).unwrap();
        assert_eq!(document.slides(&settings), expected, "for {path:?}");
        assert!(!document.lyrics().is_empty(), "for {path:?}");
        compared += 1;
    }
    assert!(compared >= 8, "only {compared} files were compared");
}

/// A byte order mark is invisible in an editor, but it used to hide the first
/// tag of the file. Cantara 2 writes one.
#[test]
fn a_byte_order_mark_does_not_hide_the_first_tag() {
    let song = open_bytes("a.song", "\u{feff}#title: Für dich\n\nLa la".as_bytes());
    assert_eq!(song.title(), "Für dich");
    assert_eq!(song.lyrics(), ["La la"]);
}

#[test]
fn a_windows_encoded_file_is_readable() {
    let song = open_bytes("a.song", b"#author: M\xfcller\r\n\r\nF\xfcr dich\r\n");
    assert_eq!(song.tags()["author"], "Müller");
    assert_eq!(song.lyrics(), ["Für dich"]);

    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.song");
    std::fs::write(&path, b"F\xfcr dich").unwrap();
    assert!(import_song_from_file(&path).is_ok());
    assert!(slides_from_file(&path, &SlideSettings::default()).is_ok());
}

#[test]
fn text_files_are_told_apart_by_their_content() {
    let export = std::fs::read("tests/data/ExampleCCLISong1.ccli").unwrap();
    let song = open_bytes("a.txt", &export);
    assert_eq!(song.file_type(), FileType::CCLISongselectFile);
    assert_eq!(song.title(), "Example Song");

    let song = open_bytes("My Song.txt", b"La la\n\nLe le");
    assert_eq!(song.file_type(), FileType::ClassicSongFile);
    assert_eq!(song.title(), "My Song");
    assert_eq!(song.lyrics(), ["La la", "", "Le le"]);
}

/// An editor opens empty files, and broken ones all the more.
#[test]
fn a_file_without_a_song_is_still_a_document() {
    for name in ["Neu.song", "Neu.ccli", "Neu.song.yml", "Neu.sng"] {
        let song = open_bytes(name, b"");
        assert!(song.lyrics().is_empty(), "for {name}");
        assert_eq!(song.title(), "Neu", "for {name}");
    }

    let song = open_bytes("a.ccli", b"only a title");
    assert!(song.import_error().is_some());
    assert_eq!(song.file_type(), FileType::CCLISongselectFile);
}

#[test]
fn a_second_language_survives_the_way_to_the_song_format() {
    let content = "#title: T\n\nHello\n---\nHallo\n\nWorld\n";
    let song = SongDocument::from_content(content, "a.song").unwrap();
    assert_eq!(song.lyrics(), ["Hello", "---", "Hallo", "", "World"]);
    assert_eq!(song.to_classic_song(), content);
}

/// Songs with more sections than the standard orders know used to lose the
/// surplus ones without a word.
#[test]
fn every_section_of_a_ccli_file_is_sung() {
    let export = "Title\n\nIntro\nin\n\nVerse 1\nv1\n\nPre-Chorus\npre\n\nChorus 1\nc1\n\n\
        Verse 2\nv2\n\nChorus 2\nc2\n\nBridge 1\nb1\n\nBridge 2\nb2\n\nEnding\nend\n\n\
        CCLI Song # 1\nSomeone\n";
    let song = SongDocument::from_content(export, "a.ccli").unwrap();

    let sung: Vec<&str> = song
        .lyrics()
        .iter()
        .map(String::as_str)
        .filter(|line| !line.is_empty())
        .collect();
    assert_eq!(
        sung,
        ["in", "v1", "pre", "c1", "v2", "c2", "b1", "c2", "b2", "c2", "end"]
    );
}

/// Where the refrain is written down after all the verses, an additional
/// section must not keep it from being sung in between.
#[test]
fn a_refrain_below_the_verses_is_sung_after_each_of_them() {
    let export = "Title\n\nVers 1\nv1\n\nVers 2\nv2\n\nRefrain\nr\n\nSchluss\nend\n\nCCLI 1\nX\n";
    let song = SongDocument::from_content(export, "a.ccli").unwrap();
    assert_eq!(
        song.lyrics(),
        ["v1", "", "r", "", "v2", "", "r", "", "end"]
    );
}
