//! Chords over the words: a song as a lead sheet without the staff.
//!
//! A chord is stored with a length, not with a syllable, and the melody is
//! what connects the two. Both run in parallel from the first note of a part,
//! so the note that sounds when a chord starts is known exactly, and with it
//! the syllable that is sung on that note. Ties, slurs, rests and
//! `ignoreMelismata` are read by the same code that puts the words under the
//! notes in the ABC export — see [`crate::exporter::abc`].
//!
//! A part whose melody is not written down has no place for such chords, and is
//! given none: a chord over the wrong word is worse than no chord.
//!
//! Other formats, SongBeamer's among them, say themselves over which letter a
//! chord stands. Those chords are kept with the lyrics, in
//! [`SongPartContent::text_chords`], and need no melody.
//!
//! ```
//! use cantara_songlib::chord_text::chords_over_lyrics;
//! use cantara_songlib::importer::song_yml;
//!
//! let yml = r#"
//! version: 0.1
//! title: Example
//! parts:
//!   - type: stanza
//!     contents:
//!     - {type: chords, content: "c2 g2:7"}
//!     - {type: voice, content: "c4 d e f"}
//!     - {type: lyrics, content: "A -- ma -- zing grace"}
//! "#;
//! let song = song_yml::import_from_yml_string(yml).unwrap();
//! let part = &song.parts()[0];
//! let lyrics = part.lyrics_for(None, None).unwrap();
//!
//! let lines = chords_over_lyrics(&song, part, lyrics).unwrap();
//! assert_eq!(lines[0].text, "Amazing grace");
//! assert_eq!(lines[0].to_chordpro(), "[C]Ama[G7]zing grace");
//! ```

use serde::{Deserialize, Serialize};

use crate::chords::{TimedChord, chords_from_content};
use crate::exporter::abc::{
    IgnoreMelismata, MusicEvent, Syllable, lyrics_line_to_syllables_with, note_takes_syllable,
    parse_voice, segment_events, slot_flags,
};
use crate::exporter::slides::lyrics_for_reading;
use crate::music::Frac;
use crate::song::{Song, SongPart, SongPartContent};

/// A chord symbol and where it stands over a line of text.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Debug)]
pub struct TextChord {
    /// Before which character of the line it stands, counted in `char`s. The
    /// length of the line for a chord after its last word.
    pub position: usize,
    /// The chord symbol, e.g. `Bm7`.
    pub symbol: String,
    /// Whether the chord comes while no new syllable is sung: on a syllable
    /// that is held, or in a rest. Then `position` is the end of the syllable
    /// before it, and what follows there is *not* sung on this chord yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held: bool,
}

/// A line of lyrics as it is read, and the chords over it.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct ChordLine {
    /// The words, without any marks for the notes.
    pub text: String,
    /// The chords in the order they sound.
    pub chords: Vec<TextChord>,
    /// The chord that is still sounding when the line begins, if no chord of
    /// its own starts there. For whoever shows the line without those before
    /// it — see [`ChordLine::standing_alone`].
    pub sounding: Option<String>,
}

/// A piece of a word, and the chord over its beginning.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ChordPiece {
    pub chord: Option<String>,
    /// Empty for a chord that comes while no new syllable is sung.
    pub text: String,
    /// Whether the word goes on in one of the next pieces.
    pub word_continues: bool,
}

impl ChordLine {
    /// Adds chords that come after the last word of the line.
    fn hold(&mut self, chords: Vec<TextChord>) {
        let end = self.text.chars().count();
        self.chords.extend(chords.into_iter().map(|chord| TextChord {
            position: end,
            held: true,
            ..chord
        }));
    }

    /// The line for a page or a slide that begins with it: with the chord that
    /// is still sounding written over its beginning.
    pub fn standing_alone(mut self) -> ChordLine {
        if let Some(symbol) = self.sounding.take() {
            self.chords.insert(
                0,
                TextChord {
                    position: 0,
                    symbol,
                    held: false,
                },
            );
        }
        self
    }

    /// The line cut into words, and every word into pieces where a chord
    /// stands over it. A word may only be broken between lines as a whole, and
    /// a chord has to stay with its piece.
    pub fn words(&self) -> Vec<Vec<ChordPiece>> {
        let characters: Vec<char> = self.text.chars().collect();
        let mut words: Vec<Vec<ChordPiece>> = vec![Vec::new()];
        let mut chords = self.chords.iter().peekable();

        for position in 0..=characters.len() {
            // Before the space, so that a chord held after a word stays there.
            while let Some(chord) =
                chords.next_if(|chord| chord.position <= position || position == characters.len())
            {
                if let Some(word) = words.last_mut() {
                    word.push(ChordPiece {
                        chord: Some(chord.symbol.clone()),
                        text: String::new(),
                        word_continues: false,
                    });
                    if chord.held {
                        // What is sung next begins a piece of its own.
                        word.push(ChordPiece {
                            chord: None,
                            text: String::new(),
                            word_continues: false,
                        });
                    }
                }
            }
            match characters.get(position) {
                None => {}
                Some(character) if character.is_whitespace() => words.push(Vec::new()),
                Some(character) => {
                    if let Some(word) = words.last_mut() {
                        match word.last_mut() {
                            Some(piece) => piece.text.push(*character),
                            None => word.push(ChordPiece {
                                chord: None,
                                text: character.to_string(),
                                word_continues: false,
                            }),
                        }
                    }
                }
            }
        }

        for word in &mut words {
            word.retain(|piece| piece.chord.is_some() || !piece.text.is_empty());
            let mut continues = false;
            let mut begun: usize = word.iter().filter(|piece| !piece.text.is_empty()).count();
            for piece in word.iter_mut() {
                if !piece.text.is_empty() {
                    begun -= 1;
                    continues = true;
                }
                piece.word_continues = continues && begun > 0;
            }
        }
        words.retain(|word| !word.is_empty());
        words
    }

    /// The line as ChordPro writes it, with every chord in brackets where it
    /// stands: `[C]Ama[G7]zing grace`.
    pub fn to_chordpro(&self) -> String {
        self.words()
            .iter()
            .map(|word| {
                word.iter()
                    .map(|piece| match &piece.chord {
                        Some(chord) => format!("[{}]{}", chord, piece.text),
                        None => piece.text.clone(),
                    })
                    .collect::<String>()
            })
            .collect::<Vec<String>>()
            .join(" ")
    }
}

/// Whether the chords of any part can be written over its words. That takes a
/// melody as well, unless the lyrics say where their chords stand.
pub fn has_chords_over_lyrics(song: &Song) -> bool {
    song.parts().iter().any(|part| {
        part.all_lyrics().any(|(_, lyrics)| has_places(lyrics))
            || (part.has_lyrics()
                && song.voice_for_part(part).is_some()
                && !chords_of(song, part).is_empty())
    })
}

/// Whether these lyrics say themselves where their chords stand.
pub(crate) fn has_places(lyrics: &SongPartContent) -> bool {
    lyrics.text_chords.iter().any(|chords| !chords.is_empty())
}

/// The lines of lyrics that say themselves where their chords stand.
fn lines_with_places(lyrics: &SongPartContent) -> Vec<ChordLine> {
    let mut last_chord: Option<String> = None;
    let mut result: Vec<ChordLine> = Vec::new();

    for (index, line) in lyrics.content.lines().enumerate() {
        let text = lyrics_for_reading(line);
        let chords: Vec<TextChord> = lyrics
            .text_chords
            .get(index)
            .into_iter()
            .flatten()
            .map(|chord| TextChord {
                position: place_when_read(line, &text, chord.position),
                ..chord.clone()
            })
            .collect();
        // A blank line is sung on no chord.
        let sounding = last_chord
            .clone()
            .filter(|_| !text.is_empty() && chords.first().is_none_or(|chord| chord.position > 0));
        if let Some(last) = chords.last() {
            last_chord = Some(last.symbol.clone());
        }

        if !text.is_empty() || line.trim().is_empty() {
            result.push(ChordLine {
                text,
                chords,
                sounding,
            });
        } else if let Some(before) = result.last_mut() {
            before.hold(chords);
        }
    }
    result
}

/// Where the character at `position` of a stored line is once the line is
/// written as it is read, which only ever leaves characters out.
fn place_when_read(stored: &str, read: &str, position: usize) -> usize {
    let mut read = read.chars().peekable();
    stored
        .chars()
        .take(position)
        .filter(|character| read.next_if_eq(character).is_some())
        .count()
}

fn chords_of(song: &Song, part: &SongPart) -> Vec<TimedChord> {
    song.chords_for_part(part)
        .map(|content| chords_from_content(&content.content))
        .unwrap_or_default()
}

/// A line of the stored lyrics and what it is read and sung as.
struct LyricsLine {
    text: String,
    syllables: Vec<Syllable>,
    /// Whether it is blank in the song, and not only for having nothing but
    /// markup in it.
    is_blank: bool,
}

/// The lines of stored lyrics.
fn lines_of(content: &str) -> Vec<LyricsLine> {
    // Outlives a line, as `\set ignoreMelismata` does.
    let mut state = IgnoreMelismata::default();
    content
        .lines()
        .map(|line| LyricsLine {
            text: lyrics_for_reading(line),
            syllables: lyrics_line_to_syllables_with(line, &mut state),
            is_blank: line.trim().is_empty(),
        })
        .collect()
}

fn sung(lines: &[LyricsLine]) -> Vec<Vec<Syllable>> {
    lines
        .iter()
        .map(|line| line.syllables.clone())
        .filter(|syllables| !syllables.is_empty())
        .collect()
}

/// `lyrics`, which belong to `part`, with the chords over them.
///
/// The lines are those [`lyrics_for_reading`] makes of the text. [`None`] if
/// the part has no melody or no chords, its own or those of the part whose
/// melody it is sung to, and the lyrics do not say where chords stand either.
pub fn chords_over_lyrics(
    song: &Song,
    part: &SongPart,
    lyrics: &SongPartContent,
) -> Option<Vec<ChordLine>> {
    if has_places(lyrics) {
        return Some(lines_with_places(lyrics));
    }
    let voice = song.voice_for_part(part)?;
    let chords = chords_of(song, part);
    if chords.is_empty() {
        return None;
    }

    let events = parse_voice(&voice.content);
    let flags = slot_flags(&events);
    let lines = lines_of(&lyrics.content);
    let own = sung(&lines);

    // The melody is cut into phrases along the same lyrics as for the notes of
    // a slide. A translation that has a syllable too many in one line is then
    // right again in the next. If its lines are others, only its own syllables
    // can say where they begin.
    let phrases_of = part
        .lyrics_for(None, song.default_language.as_deref())
        .map(|content| sung(&lines_of(&content.content)))
        .filter(|reference| reference.len() == own.len())
        .unwrap_or(own);
    let mut phrases = segment_events(&events, &phrases_of).into_iter();

    let mut chords = chords.into_iter().peekable();
    let mut time = Frac::zero();
    let mut last_chord: Option<String> = None;

    let mut result: Vec<ChordLine> = Vec::new();
    for line in lines {
        let mut shown = ChordLine {
            text: line.text,
            ..ChordLine::default()
        };
        if !line.syllables.is_empty()
            && let Some((start, end, _)) = phrases.next()
        {
            if chords.peek().is_none_or(|chord| chord.start != time) {
                shown.sounding = last_chord.clone();
            }
            let mut words = Words::new(&shown.text, &line.syllables);

            for (event, is_slot) in events[start..end].iter().zip(&flags[start..end]) {
                let (duration, begins) = match event {
                    MusicEvent::Note { duration, .. } => (*duration, words.sing(*is_slot)),
                    MusicEvent::Rest { duration, .. } => (*duration, None),
                    MusicEvent::Barline(_) | MusicEvent::ChordSymbol(_) => continue,
                };
                let note_ends = time.add(duration);
                while let Some(chord) = chords.next_if(|chord| !chord.start.at_least(note_ends)) {
                    let begins = begins.filter(|_| chord.start == time);
                    last_chord = Some(chord.symbol.clone());
                    shown.chords.push(TextChord {
                        position: begins.unwrap_or(words.sung_until),
                        symbol: chord.symbol,
                        held: begins.is_none(),
                    });
                }
                time = note_ends;
            }
        }
        if !shown.text.is_empty() || line.is_blank {
            result.push(shown);
        } else if let Some(before) = result.last_mut() {
            // A line of `_` alone takes notes and has nothing to read. Its
            // chords come while the line before is held.
            before.hold(shown.chords);
        }
    }
    Some(result)
}

/// Follows the syllables of a line through its text while they are sung.
struct Words<'a> {
    text: Vec<char>,
    syllables: &'a [Syllable],
    next: usize,
    /// Where the syllable that was sung last ends.
    sung_until: usize,
}

impl<'a> Words<'a> {
    fn new(text: &str, syllables: &'a [Syllable]) -> Words<'a> {
        Words {
            text: text.chars().collect(),
            syllables,
            next: 0,
            sung_until: 0,
        }
    }

    /// Goes on to the next note. Where a syllable begins on it, the position
    /// of that syllable.
    fn sing(&mut self, is_slot: bool) -> Option<usize> {
        let syllable = self.syllables.get(self.next)?;
        if !note_takes_syllable(is_slot, Some(syllable)) {
            return None;
        }
        self.next += 1;
        // Holds the syllable before it over one more note.
        if syllable.text == "_" {
            return None;
        }
        let letters = unescaped(&syllable.text);
        let begins = (self.sung_until..=self.text.len().checked_sub(letters.len())?)
            .find(|at| self.text[*at..].starts_with(&letters))?;
        self.sung_until = begins + letters.len();
        Some(begins)
    }
}

/// The letters of a syllable without the marks that protect some of them in an
/// ABC file.
fn unescaped(text: &str) -> Vec<char> {
    let mut letters = Vec::new();
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        match character {
            '\\' => letters.extend(characters.next()),
            _ => letters.push(character),
        }
    }
    letters
}
