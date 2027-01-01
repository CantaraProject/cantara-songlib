//! Chords over the words.
//!
//! What has to hold is that a chord stands over the syllable that is sung when
//! it is played. The expected places are written by hand from the notes, and
//! for whole songs they are compared with the ABC export, which is where a
//! musician would look.

use cantara_songlib::chord_text::{ChordLine, chords_over_lyrics, has_chords_over_lyrics};
use cantara_songlib::exporter::abc::{AbcSettings, PartPhrases};
use cantara_songlib::exporter::slides::slides_from_song;
use cantara_songlib::importer::{import_song_from_file, song_yml};
use cantara_songlib::music::TransposeDirection;
use cantara_songlib::slides::{
    LanguageConfiguration, ShowMetaInformation, Slide, SlideContent, SlideElement, SlideSettings,
};
use cantara_songlib::song::Song;
use cantara_songlib::transpose::transpose_song;

/// A song of one verse; `lyrics` are pairs of a language and a text.
fn song(chords: &str, voice: &str, lyrics: &[(&str, &str)]) -> Song {
    let content = |kind: &str, text: &str| {
        format!(
            "  - {{type: {kind}, number: 1, content: {}}}\n",
            serde_json::json!(text)
        )
    };
    let mut yml = String::from(
        "version: 0.1\ntitle: Test\ndefault_language: en\nscore:\n  key: c major\n  time: 4/4\n\
         parts:\n- type: stanza\n  contents:\n",
    );
    yml += &content("chords", chords);
    yml += &content("voice", voice);
    for (language, text) in lyrics {
        yml += &content(&format!("lyrics, language: {language}"), text);
    }
    song_yml::import_from_yml_string(&yml).unwrap()
}

fn lines(song: &Song, language: &str) -> Vec<ChordLine> {
    let part = &song.parts()[0];
    let lyrics = part.lyrics_for(Some(language), Some("en")).unwrap();
    chords_over_lyrics(song, part, lyrics).unwrap()
}

/// The lines of an English verse as ChordPro.
fn written(chords: &str, voice: &str, lyrics: &str) -> Vec<String> {
    lines(&song(chords, voice, &[("en", lyrics)]), "en")
        .iter()
        .map(ChordLine::to_chordpro)
        .collect()
}

#[test]
fn a_chord_stands_over_the_syllable_it_is_played_on() {
    assert_eq!(
        written(
            "c2 g2:7 | a1:m",
            "c4 d e f | g2 a",
            "A -- ma -- zing grace\nhow sweet"
        ),
        ["[C]Ama[G7]zing grace", "[Am]how sweet"]
    );
}

#[test]
fn an_upbeat_is_not_a_full_bar() {
    assert_eq!(
        written(
            "s4 c1 g2 c2",
            "g4 | c4 c c c | d2 e2",
            "A -- maz -- ing is the love song"
        ),
        ["A[C]mazing is the [G]love [C]song"]
    );
}

#[test]
fn slurs_and_ties_take_no_syllable() {
    // "wer" is on the third note.
    assert_eq!(
        written("c2 g2", "c4( d) e f", "Denn wer nun"),
        ["[C]Denn [G]wer nun"]
    );
    assert_eq!(
        written("c2 g2", "c4~ c e f", "Denn wer nun"),
        ["[C]Denn [G]wer nun"]
    );
}

#[test]
fn a_chord_on_a_held_syllable_comes_after_it() {
    let song = song("c2 g2 | c1", "c1 | d2 e", &[("en", "Hei -- lig ist")]);
    let line = &lines(&song, "en")[0];
    let places: Vec<(usize, &str, bool)> = line
        .chords
        .iter()
        .map(|chord| (chord.position, chord.symbol.as_str(), chord.held))
        .collect();
    assert_eq!(places, [(0, "C", false), (3, "G", true), (3, "C", false)]);

    let words = line.words();
    let pieces: Vec<(Option<&str>, &str, bool)> = words[0]
        .iter()
        .map(|piece| {
            (
                piece.chord.as_deref(),
                piece.text.as_str(),
                piece.word_continues,
            )
        })
        .collect();
    assert_eq!(
        pieces,
        [
            (Some("C"), "Hei", true),
            (Some("G"), "", true),
            (Some("C"), "lig", false)
        ]
    );

    // On the second note of a slur, and the next syllable has none of its own.
    let song = self::song("c4 g2.", "c4( d) e f", &[("en", "Hei -- lig ist")]);
    let line = &lines(&song, "en")[0];
    assert_eq!((line.chords[1].position, line.chords[1].held), (3, true));
    let words = line.words();
    let texts: Vec<&str> = words[0].iter().map(|piece| piece.text.as_str()).collect();
    assert_eq!(texts, ["Hei", "", "lig"]);
}

#[test]
fn chords_in_a_rest_stand_between_the_words() {
    assert_eq!(
        written("c4 g4 c2 | f2 g2", "r2 c4 d | e2 r2", "Komm, o mein"),
        ["[C][G][C]Komm, o [F]mein[G]"]
    );
    let song = song("c4 g4 c2", "r2 c4 d", &[("en", "Komm, o")]);
    let held: Vec<bool> = lines(&song, "en")[0]
        .chords
        .iter()
        .map(|chord| chord.held)
        .collect();
    assert_eq!(held, [true, true, false]);
}

#[test]
fn a_syllable_that_occurs_twice_is_not_mistaken() {
    assert_eq!(
        written("c2 f4 g4", "c4 c c c", "la la la la"),
        ["[C]la la [F]la [G]la"]
    );
}

#[test]
fn ignored_melismata_spread_the_words_over_every_note() {
    assert_eq!(
        written(
            "c4 g4 f2",
            "c4( d) e f",
            "\\set ignoreMelismata = ##t Da -- rum \\unset ignoreMelismata sing nun"
        ),
        ["[C]Da[G]rum [F]sing nun"]
    );
    // The new chord comes while the first of them is held. Cutting the note in
    // two, as the staff does, would give the second half to the next syllable.
    assert_eq!(
        written("c4 g4 f2", "c2 e4 f", "[Da -- rum] sing"),
        ["[C]Da[G][F]rum sing"]
    );
}

#[test]
fn signs_and_letters_beyond_ascii_are_counted_as_letters() {
    let song = song("c4 g f c", "c4 d e f", &[("en", "‘Ü -- ber-all*’ groß")]);
    let line = &lines(&song, "en")[0];
    assert_eq!(line.text, "‘Über-all*’ groß");
    let places: Vec<usize> = line.chords.iter().map(|chord| chord.position).collect();
    // The last note has no syllable any more.
    assert_eq!(places, [0, 2, 12, 16]);
    assert!(line.chords[3].held);
}

#[test]
fn every_language_has_the_chords_over_its_own_syllables() {
    let song = song(
        "c2 g | f c",
        "c4 d e f | g4 a b c",
        &[
            ("en", "A -- ma -- zing grace\nhow sweet the sound"),
            // One syllable too many in the first line.
            ("de", "O wun -- der -- ba -- re\nGna -- de für mich"),
        ],
    );
    let written = |language| -> Vec<String> {
        lines(&song, language)
            .iter()
            .map(ChordLine::to_chordpro)
            .collect()
    };
    assert_eq!(
        written("en"),
        ["[C]Ama[G]zing grace", "[F]how sweet [C]the sound"]
    );
    assert_eq!(
        written("de"),
        ["[C]O wun[G]derbare", "[F]Gnade [C]für mich"]
    );
}

#[test]
fn a_song_without_melody_or_chords_has_none_over_its_words() {
    for file in [
        "Amazing Grace.song.yml",
        "What a friend we have in Jesus.song",
    ] {
        assert!(!has_chords_over_lyrics(
            &import_song_from_file(&format!("tests/data/{file}")).unwrap()
        ));
    }
    let mut song = song("c1", "c4 d e f", &[("en", "one two three four")]);
    assert!(has_chords_over_lyrics(&song));
    song.parts_mut()[0]
        .contents
        .retain(|content| !content.content_type.is_voice());
    assert!(!has_chords_over_lyrics(&song));
    let part = &song.parts()[0];
    assert!(chords_over_lyrics(&song, part, part.lyrics_for(None, None).unwrap()).is_none());
}

fn zion() -> Song {
    import_song_from_file("tests/data/Tochter Zion.song.yml").unwrap()
}

#[test]
fn a_whole_song_reads_as_it_is_played() {
    let song = zion();
    let part = &song.parts()[0];
    let lines =
        chords_over_lyrics(&song, part, part.lyrics_for(None, Some("de")).unwrap()).unwrap();
    let written: Vec<String> = lines.iter().map(ChordLine::to_chordpro).collect();
    // By hand, from the score: "kommt" is slurred over the change to E, and
    // "Frie" over those to Bm and E.
    assert_eq!(
        written,
        [
            "[D]Tochter Zion, [A]fre[D]ue [A]dich!",
            "[D]Jauch[A]ze [Bm]laut, [D7]Je[G]ru[A]sa[D]lem!",
            "Sieh, dein [A]Kö[Bm]nig [Em]kommt[E] zu [F#]dir!",
            "[Bm]Ja, er [E]kommt, [E7]der [Fm]Frie[Bm][E]dens[A]fürst.",
            "[D]Tochter Zion, [A]fre[D]ue [A]dich!",
            "[D]Jauch[A]ze [Bm]laut, [D7]Je[G]ru[A]sa[D]lem!",
        ]
    );
}

/// The notes of the ABC export with the chord over each, and the syllables of
/// its `w:` line, read back: an account of the same thing by other code.
fn chords_by_syllable_in_abc(abc: &str) -> Vec<Vec<(String, String)>> {
    let mut found = Vec::new();
    let mut chords: Vec<Option<String>> = Vec::new();
    for line in abc
        .lines()
        .skip_while(|line| !line.starts_with("K:"))
        .skip(1)
    {
        let Some(words) = line.strip_prefix("w:") else {
            chords = line
                .split(' ')
                .filter(|token| token.contains(|c: char| c.is_ascii_alphabetic()))
                .map(|token| {
                    let chord = token.strip_prefix('"')?;
                    Some(chord.split('"').next()?.to_string())
                })
                .collect();
            continue;
        };
        let words = words.replace('-', " ");
        found.push(
            words
                .split_whitespace()
                .zip(&chords)
                .filter(|(word, _)| *word != "_")
                .filter_map(|(word, chord)| Some((chord.clone()?, word.to_string())))
                .collect(),
        );
    }
    found
}

#[test]
fn the_chords_are_where_the_staff_has_them_in_every_verse_and_key() {
    for key in ["d major", "ees major", "a major"] {
        let song = transpose_song(&zion(), key, TransposeDirection::Up).unwrap();
        for part in song.parts() {
            let lyrics = part.lyrics_for(None, Some("de")).unwrap();
            let phrases = PartPhrases::of(&song, part, &AbcSettings::default()).unwrap();
            let abc = phrases
                .excerpt_with_lyrics(0..phrases.len(), &lyrics.content)
                .unwrap();
            let on_the_staff = chords_by_syllable_in_abc(&abc);

            let lines = chords_over_lyrics(&song, part, lyrics).unwrap();
            assert_eq!(lines.len(), on_the_staff.len());
            for (line, staff) in lines.iter().zip(on_the_staff) {
                let text: Vec<char> = line.text.chars().collect();
                let struck: Vec<_> = line.chords.iter().filter(|chord| !chord.held).collect();
                assert_eq!(struck.len(), staff.len(), "{key} {line:?} {staff:?}");
                for (chord, (symbol, syllable)) in struck.into_iter().zip(staff) {
                    let rest: String = text[chord.position..].iter().collect();
                    assert_eq!(chord.symbol, symbol);
                    assert!(
                        rest.starts_with(&syllable),
                        "{symbol} over {rest:?}, not {syllable:?}"
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Slides
// ---------------------------------------------------------------------------

fn settings(language: LanguageConfiguration, max_lines: Option<usize>) -> SlideSettings {
    SlideSettings {
        language,
        max_lines,
        chords_over_text: true,
        show_meta_information: ShowMetaInformation::none(),
        ..SlideSettings::default()
    }
}

/// The rows of a slide as ChordPro, or as they are where they have no chords.
fn rows(slide: &Slide) -> Vec<String> {
    match &slide.slide_content {
        SlideContent::Complex(complex) => complex
            .rows
            .iter()
            .map(|row| {
                let lines: Vec<String> = row
                    .chord_lines()
                    .iter()
                    .map(ChordLine::to_chordpro)
                    .collect();
                if row.is_notation() {
                    "notes".to_string()
                } else {
                    lines.join("\n")
                }
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// What a slide says, whichever kind it is.
fn words(slide: &Slide) -> (Vec<String>, Vec<String>) {
    match &slide.slide_content {
        SlideContent::Complex(complex) => (
            complex.rows.iter().map(|row| row.content.clone()).collect(),
            complex
                .spoiler
                .iter()
                .map(|row| row.content.clone())
                .collect(),
        ),
        SlideContent::SingleLanguageMainContent(main) => (
            vec![main.clone().main_text()],
            main.clone().spoiler_text().into_iter().collect(),
        ),
        SlideContent::MultiLanguageMainContent(multi) => (
            multi.main_text_list.clone(),
            multi.spoiler_text_vector.clone(),
        ),
        _ => (Vec::new(), Vec::new()),
    }
}

#[test]
fn the_slides_are_the_same_with_and_without_chords() {
    for language in [
        LanguageConfiguration::SingleLanguage(None),
        LanguageConfiguration::MultiLanguage(vec!["de".to_string()]),
        LanguageConfiguration::MultiLanguage(Vec::new()),
        LanguageConfiguration::Complex(vec![SlideElement::Lyrics("de".to_string())]),
    ] {
        for max_lines in [None, Some(0), Some(1), Some(2), Some(4), Some(5)] {
            let with = settings(language.clone(), max_lines);
            if max_lines == Some(0) && matches!(language, LanguageConfiguration::Complex(_)) {
                continue;
            }
            let without = SlideSettings {
                chords_over_text: false,
                ..with.clone()
            };
            let with = slides_from_song(&zion(), &with);
            let without = slides_from_song(&zion(), &without);
            let said = |slides: &[Slide]| slides.iter().map(words).collect::<Vec<_>>();
            assert_eq!(said(&with), said(&without), "{language:?} {max_lines:?}");
            assert!(
                with.iter()
                    .any(|slide| rows(slide).concat().contains("[D]"))
            );
        }
    }
}

#[test]
fn a_slide_begins_with_the_chord_that_is_sounding() {
    let slides = slides_from_song(
        &zion(),
        &settings(LanguageConfiguration::default(), Some(2)),
    );
    assert!(matches!(slides[0].slide_content, SlideContent::Title(_)));
    assert!(
        rows(&slides[2])[0].starts_with("[D]Sieh, dein"),
        "{:?}",
        rows(&slides[2])
    );
    // The next line of the same slide does not repeat it.
    let whole = slides_from_song(&zion(), &settings(LanguageConfiguration::default(), None));
    assert!(
        rows(&whole[1])[0].contains("\nSieh, dein"),
        "{:?}",
        rows(&whole[1])
    );
    // And what comes next is only announced.
    let SlideContent::Complex(first) = &slides[1].slide_content else {
        panic!("no chords")
    };
    assert!(first.spoiler.iter().all(|row| !row.has_chords()));
}

#[test]
fn only_the_first_language_has_chords_and_a_staff_has_them_itself() {
    let song = song(
        "c1",
        "c4 d e f",
        &[("en", "one two three four"), ("de", "eins zwei drei vier")],
    );
    let both = || ["en", "de"].map(String::from).to_vec();
    let multi = slides_from_song(
        &song,
        &settings(LanguageConfiguration::MultiLanguage(both()), None),
    );
    assert_eq!(
        rows(&multi[1]),
        ["[C]one two three four", "eins zwei drei vier"]
    );

    let mut elements: Vec<SlideElement> = both().into_iter().map(SlideElement::Lyrics).collect();
    let complex = settings(LanguageConfiguration::Complex(elements.clone()), None);
    assert_eq!(rows(&slides_from_song(&song, &complex)[1]), rows(&multi[1]));

    elements.push(SlideElement::Notation);
    let complex = settings(LanguageConfiguration::Complex(elements), None);
    assert_eq!(
        rows(&slides_from_song(&song, &complex)[1]),
        ["one two three four", "eins zwei drei vier", "notes"]
    );
}

#[test]
fn a_song_without_chords_is_shown_as_before() {
    let song = import_song_from_file("tests/data/Amazing Grace.song.yml").unwrap();
    let with = settings(LanguageConfiguration::default(), None);
    let without = SlideSettings {
        chords_over_text: false,
        ..with.clone()
    };
    assert_eq!(
        slides_from_song(&song, &with),
        slides_from_song(&song, &without)
    );
}

#[test]
fn slides_and_settings_written_before_are_still_read() {
    let mut old = serde_json::to_value(SlideSettings::default()).unwrap();
    old.as_object_mut().unwrap().remove("chords_over_text");
    assert_eq!(
        serde_json::from_value::<SlideSettings>(old).unwrap(),
        SlideSettings::default()
    );

    let slides = slides_from_song(&zion(), &settings(LanguageConfiguration::default(), None));
    let json = serde_json::to_string(&slides).unwrap();
    assert_eq!(serde_json::from_str::<Vec<Slide>>(&json).unwrap(), slides);
    // A row without chords is written as it was.
    let plain = slides_from_song(
        &zion(),
        &SlideSettings {
            chords_over_text: false,
            language: LanguageConfiguration::Complex(vec![SlideElement::Lyrics("de".to_string())]),
            ..SlideSettings::default()
        },
    );
    assert!(
        !serde_json::to_string(&plain)
            .unwrap()
            .contains("\"chords\"")
    );
}

// ---------------------------------------------------------------------------
// Lyrics that say themselves where their chords stand
// ---------------------------------------------------------------------------

/// The parts of a song as ChordPro.
fn written_out(song: &Song) -> Vec<String> {
    song.parts()
        .iter()
        .map(|part| {
            let lyrics = part.lyrics_for(None, None).unwrap();
            chords_over_lyrics(song, part, lyrics)
                .unwrap()
                .iter()
                .map(ChordLine::to_chordpro)
                .collect::<Vec<String>>()
                .join("\n")
        })
        .collect()
}

fn songbeamer() -> Song {
    import_song_from_file("tests/data/Chords over the words.sng").unwrap()
}

#[test]
fn a_songbeamer_song_needs_no_melody() {
    let song = songbeamer();
    assert!(!song.has_voice_content());
    assert!(has_chords_over_lyrics(&song));
    assert_eq!(
        written_out(&song),
        [
            "[F]Großer [C/E]Gott, wir [Dm7]loben [Bb]dich,\n\
             [F]Herr, wir [Bm7b5]preisen deine [C]Stärke;\n\n\
             [F]vor dir [C/E]neigt die [Dm7]Erde [Bb]sich\n\
             und be[F/C]wundert [C7]deine [F]Werke.[Bb][C7]",
            "[F]Alles, was [Dm7]dich preisen [Bb]kann,\n\
             [F]Cherubim und Se[C]raphinen\n\n\
             [F]stimmen dir ein [C7]Loblied an;\n\
             alle [F]Engel, die dir dienen,",
        ]
    );
}

#[test]
fn a_line_says_which_chord_is_still_sounding() {
    let song = songbeamer();
    let part = &song.parts()[0];
    let lines = chords_over_lyrics(&song, part, part.lyrics_for(None, None).unwrap()).unwrap();
    let sounding: Vec<Option<&str>> = lines.iter().map(|line| line.sounding.as_deref()).collect();
    // The third line is blank. The last one begins before its first chord.
    assert_eq!(sounding, [None, None, None, None, Some("Bb")]);
}

#[test]
fn places_survive_the_song_formats() {
    use cantara_songlib::exporter::song_yml::song_yml_from_song;
    use cantara_songlib::exporter::songbeamer::{SngExportSettings, sng_bytes_from_song};
    use cantara_songlib::importer::{song_yml, songbeamer::import_from_bytes};

    let song = songbeamer();
    let yml = song_yml_from_song(&song).unwrap();
    let from_yml = song_yml::import_from_yml_string(&yml).unwrap();
    assert_eq!(written_out(&from_yml), written_out(&song));

    // The blank line of the turnaround is gone, and the lines after it have
    // other numbers.
    let sng = sng_bytes_from_song(&song, &SngExportSettings::default());
    assert_eq!(written_out(&import_from_bytes(&sng).unwrap()), written_out(&song));
}

#[test]
fn chords_known_by_the_melody_are_written_for_songbeamer() {
    use cantara_songlib::exporter::songbeamer::{SngExportSettings, sng_from_song};
    use cantara_songlib::importer::songbeamer::import_from_sng_string;

    let song = song("c2 bes", "c4 d e f", &[("en", "A -- ma -- zing grace")]);
    let sng = sng_from_song(&song, &SngExportSettings::default());
    let read = import_from_sng_string(&sng).unwrap();
    assert_eq!(written_out(&read), ["[C]Ama[Bb]zing grace"]);
}

#[test]
fn places_stay_and_symbols_move_when_transposing() {
    use cantara_songlib::exporter::songbeamer::{SngExportSettings, sng_from_song};
    use cantara_songlib::importer::songbeamer::import_from_sng_string;
    use cantara_songlib::music::TransposeDirection;
    use cantara_songlib::transpose::transpose_song;

    let moved = transpose_song(&songbeamer(), "g major", TransposeDirection::Up).unwrap();
    let first = "[G]Großer [D/F#]Gott, wir [Em7]loben [C]dich,";
    assert!(written_out(&moved)[0].starts_with(first));

    let sng = sng_from_song(&moved, &SngExportSettings::default());
    let read = import_from_sng_string(&sng).unwrap();
    assert!(written_out(&read)[0].starts_with(first));
}

#[test]
fn a_song_without_places_is_stored_as_before() {
    let song = song("c1", "c4 d e f", &[("en", "one two three four")]);
    let json = serde_json::to_string(&song).unwrap();
    assert!(!json.contains("text_chords"));
    assert_eq!(serde_json::from_str::<Song>(&json).unwrap(), song);
}

#[test]
fn slides_have_the_chords_of_a_songbeamer_song() {
    use cantara_songlib::exporter::slides::slides_from_song;
    use cantara_songlib::slides::{SlideContent, SlideSettings};

    let settings = SlideSettings {
        chords_over_text: true,
        ..SlideSettings::default()
    };
    let chords: Vec<String> = slides_from_song(&songbeamer(), &settings)
        .iter()
        .filter_map(|slide| match &slide.slide_content {
            SlideContent::Complex(complex) => Some(complex),
            _ => None,
        })
        .flat_map(|complex| complex.rows.iter().flat_map(|row| row.chords.iter().flatten()))
        .map(|chord| chord.symbol.clone())
        .collect();
    assert_eq!(chords[..5], ["F", "C/E", "Dm7", "Bb", "F"]);
}
