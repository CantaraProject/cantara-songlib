//! ABC notation exporter — generates `.abc` files from a [`crate::song::Song`].
//!
//! ABC is a text based music notation format that is widely supported by
//! renderers such as `abcm2ps`, `abc2svg` and `abcjs`. This module translates
//! the LilyPond flavoured voice content stored in a song into ABC, together
//! with the lyrics of every verse and the refrain.
//!
//! The conversion works in three stages:
//!
//! 1. `parse_voice` turns the LilyPond input into a list of `MusicEvent`s.
//!    This resolves `\relative` octaves, LilyPond's duration memory (a note
//!    without a duration inherits the previous one), accidentals (`fis`, `bes`,
//!    …), ties, slurs and bar lines.
//! 2. The events are grouped into *slots* — one slot per sung syllable. Notes
//!    that continue a tie or that sit inside a slur belong to the previous
//!    slot, so a slot count can be compared directly with a syllable count.
//! 3. The slots are split into lines along the lyric lines of the song and
//!    rendered as ABC, with one `w:` line per verse underneath each music line.
//!
//! Songs whose refrain carries its own melody get a separate, annotated
//! section after (or before, for refrain-first songs) the stanza.

use serde::Deserialize;

use crate::chords::{chords_from_content, TimedChord};
use crate::exporter::slides::skip_lyric_command;
use crate::music::{
    command_takes_arguments, is_token_delimiter, key_alterations, parse_lilypond_duration,
    parse_note_name, parse_note_token, parse_octave_marks, resolve_relative_octave,
    skip_command_arguments, Frac, Key, Pitch, STEP_LETTERS,
};
use crate::song::{Song, SongPart, SongPartContent, SongPartContentType};

/// Configuration for ABC notation export output.
///
/// Fields missing from a serialised form take their value from the default.
#[derive(Clone, PartialEq, Debug, Deserialize)]
#[serde(default)]
pub struct AbcSettings {
    /// The unit note length (`L:` field), e.g. `"1/4"` or `"1/8"`.
    pub unit_note_length: String,
    /// Whether to print chord symbols above the staff.
    ///
    /// A song stores its chords in LilyPond `\chordmode` spelling; this
    /// exporter reads them and places each symbol in front of the note it
    /// sounds over — see [`crate::chords`].
    pub include_chords: bool,
    /// Whether to include all verses or only the first one.
    pub include_all_verses: bool,
}

impl Default for AbcSettings {
    fn default() -> Self {
        AbcSettings {
            unit_note_length: "1/4".to_string(),
            include_chords: true,
            include_all_verses: true,
        }
    }
}

/// Parse a `"1/4"`-style unit note length. Falls back to a quarter note.
fn parse_unit_note_length(text: &str) -> Frac {
    let mut split = text.trim().split('/');
    let num = split.next().and_then(|s| s.trim().parse::<u32>().ok());
    let den = split.next().and_then(|s| s.trim().parse::<u32>().ok());
    match (num, den) {
        (Some(n), Some(d)) if n > 0 && d > 0 => Frac::new(n, d),
        (Some(n), None) if n > 0 => Frac::new(n, 1),
        _ => Frac::new(1, 4),
    }
}

/// One musical event of a voice.
#[derive(Clone, Debug)]
pub(crate) enum MusicEvent {
    /// A single note or a chord (`pitches` holds more than one entry).
    Note {
        pitches: Vec<Pitch>,
        duration: Frac,
        /// The note is tied to the following one.
        tie: bool,
        /// A slur starts at this note.
        slur_start: bool,
        /// A slur ends at this note.
        slur_end: bool,
    },
    /// A rest. `visible` is false for LilyPond's `s` spacer rests.
    Rest { duration: Frac, visible: bool },
    /// A bar line, already in ABC spelling (`|`, `||`, `|]`, `:|`, …).
    Barline(String),
    /// A chord symbol, printed above the note that follows it. It sounds with
    /// that note rather than before it, so it takes no time of its own.
    ChordSymbol(String),
}

impl MusicEvent {
    fn is_note(&self) -> bool {
        matches!(self, MusicEvent::Note { .. })
    }
}

// ---------------------------------------------------------------------------
// LilyPond parsing
// ---------------------------------------------------------------------------

/// Translate a LilyPond `\bar "…"` argument into its ABC spelling.
fn lilypond_bar_to_abc(bar: &str) -> String {
    match bar {
        "|." => "|]".to_string(),
        "||" => "||".to_string(),
        ".|" => "[|".to_string(),
        ":|." | ":|" | ":|]" => ":|".to_string(),
        ".|:" | "|:" => "|:".to_string(),
        ":..:" | ":|.|:" | ":|:" => "::".to_string(),
        _ => "|".to_string(),
    }
}


/// Parse LilyPond voice content into a list of `MusicEvent`s.
///
/// The content is interpreted as if it were wrapped in `\relative c'`, which is
/// how the LilyPond exporter emits it.
pub(crate) fn parse_voice(content: &str) -> Vec<MusicEvent> {
    let chars: Vec<char> = content.chars().collect();
    let mut events: Vec<MusicEvent> = Vec::new();
    let mut index = 0usize;
    let mut last_duration = Frac::new(1, 4);
    // `\relative c'` starts from middle C.
    let mut previous_pitch = Pitch::new(0, 0, 4);

    /// Apply a flag to the most recently parsed note.
    fn mark_last_note(events: &mut [MusicEvent], apply: impl Fn(&mut MusicEvent)) {
        if let Some(event) = events.iter_mut().rev().find(|e| e.is_note()) {
            apply(event);
        }
    }

    while index < chars.len() {
        let current = chars[index];

        if current.is_whitespace() {
            index += 1;
            continue;
        }

        match current {
            '%' => {
                // A comment runs to the end of the line and holds no music.
                while index < chars.len() && chars[index] != '\n' {
                    index += 1;
                }
            }
            '\\' => {
                index += 1;
                let start = index;
                while index < chars.len() && chars[index].is_ascii_alphabetic() {
                    index += 1;
                }
                let command: String = chars[start..index].iter().collect();

                if command == "bar" {
                    while index < chars.len() && chars[index].is_whitespace() {
                        index += 1;
                    }
                    if index < chars.len() && chars[index] == '"' {
                        index += 1;
                        let arg_start = index;
                        while index < chars.len() && chars[index] != '"' {
                            index += 1;
                        }
                        let argument: String = chars[arg_start..index].iter().collect();
                        index += 1; // closing quote
                        events.push(MusicEvent::Barline(lilypond_bar_to_abc(&argument)));
                    }
                } else if command_takes_arguments(&command) {
                    let byte_index = chars[..index]
                        .iter()
                        .map(|character| character.len_utf8())
                        .sum();
                    let skipped = skip_command_arguments(content, &command, byte_index);
                    index = content[..skipped].chars().count();
                }
                // Every other command (\breathe, \global, dynamics, …) is dropped.
            }
            '|' => {
                let mut count = 0;
                while index < chars.len() && chars[index] == '|' {
                    count += 1;
                    index += 1;
                }
                events.push(MusicEvent::Barline(
                    if count > 1 { "||" } else { "|" }.to_string(),
                ));
            }
            '(' => {
                mark_last_note(&mut events, |event| {
                    if let MusicEvent::Note { slur_start, .. } = event {
                        *slur_start = true;
                    }
                });
                index += 1;
            }
            ')' => {
                mark_last_note(&mut events, |event| {
                    if let MusicEvent::Note { slur_end, .. } = event {
                        *slur_end = true;
                    }
                });
                index += 1;
            }
            '~' => {
                mark_last_note(&mut events, |event| {
                    if let MusicEvent::Note { tie, .. } = event {
                        *tie = true;
                    }
                });
                index += 1;
            }
            '"' => {
                index += 1;
                while index < chars.len() && chars[index] != '"' {
                    index += 1;
                }
                index += 1;
            }
            '<' => {
                index += 1;
                let start = index;
                while index < chars.len() && chars[index] != '>' {
                    index += 1;
                }
                let inner: String = chars[start..index].iter().collect();
                index += 1; // closing '>'

                // The duration follows the closing bracket.
                let duration_start = index;
                while index < chars.len() && !is_token_delimiter(chars[index]) {
                    index += 1;
                }
                let suffix: String = chars[duration_start..index].iter().collect();

                let mut pitches = Vec::new();
                for note in inner.split_whitespace() {
                    if let Some(pitch) = parse_pitch_token(note, &mut previous_pitch) {
                        pitches.push(pitch);
                    }
                }
                if pitches.is_empty() {
                    continue;
                }

                let duration = parse_lilypond_duration(&suffix).unwrap_or(last_duration);
                last_duration = duration;
                events.push(MusicEvent::Note {
                    pitches,
                    duration,
                    tie: suffix.contains('~'),
                    slur_start: false,
                    slur_end: false,
                });
            }
            '[' | ']' => index += 1,
            c if c.is_ascii_alphabetic() => {
                let start = index;
                while index < chars.len() && !is_token_delimiter(chars[index]) {
                    index += 1;
                }
                let token: String = chars[start..index].iter().collect();

                if let Some(event) =
                    parse_note_or_rest(&token, &mut previous_pitch, &mut last_duration)
                {
                    events.push(event);
                }
            }
            _ => index += 1,
        }
    }

    events
}

/// Parse the pitch part of a token and advance the `\relative` reference.
fn parse_pitch_token(token: &str, previous_pitch: &mut Pitch) -> Option<Pitch> {
    let (step, alter, consumed) = parse_note_name(token)?;

    let (octave_marks, _) = parse_octave_marks(&token[consumed..]);

    let octave = resolve_relative_octave(previous_pitch, step, octave_marks);
    let pitch = Pitch::new(step, alter, octave);
    *previous_pitch = pitch;
    Some(pitch)
}

/// Parse a whitespace-delimited LilyPond token into a note or a rest.
fn parse_note_or_rest(
    token: &str,
    previous_pitch: &mut Pitch,
    last_duration: &mut Frac,
) -> Option<MusicEvent> {
    let tie = token.ends_with('~');
    let token = token.trim_end_matches('~');
    if token.is_empty() {
        return None;
    }

    let first = token.chars().next()?;

    // Rests: `r` (rest), `R` (multi-measure rest), `s` (spacer).
    if matches!(first, 'r' | 'R' | 's') {
        let remainder = &token[first.len_utf8()..];
        let is_rest = remainder.is_empty()
            || remainder.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '*');
        if is_rest {
            let duration = parse_lilypond_duration(remainder).unwrap_or(*last_duration);
            *last_duration = duration;
            return Some(MusicEvent::Rest {
                duration,
                visible: first != 's',
            });
        }
    }

    // A word that is no note from end to end — `treble` after a `\clef`, a
    // word of a comment — is none of this melody's notes either.
    let (step, alter, octave_marks, rest_index) = parse_note_token(token)?;

    let octave = resolve_relative_octave(previous_pitch, step, octave_marks);
    let pitch = Pitch::new(step, alter, octave);
    *previous_pitch = pitch;

    let duration = parse_lilypond_duration(&token[rest_index..]).unwrap_or(*last_duration);
    *last_duration = duration;

    Some(MusicEvent::Note {
        pitches: vec![pitch],
        duration,
        tie,
        slur_start: false,
        slur_end: false,
    })
}

/// How long a stretch of LilyPond voice content lasts, as a fraction of a
/// whole note.
///
/// The LilyPond exporter needs this to fill the gap a part without chords
/// leaves in the chord line above the staff: the chords of the part after it
/// have to start where its music ends, not where the staff begins.
pub(crate) fn voice_duration(content: &str) -> Frac {
    parse_voice(content)
        .iter()
        .fold(Frac::zero(), |total, event| match event {
            MusicEvent::Note { duration, .. } | MusicEvent::Rest { duration, .. } => {
                total.add(*duration)
            }
            MusicEvent::Barline(_) | MusicEvent::ChordSymbol(_) => total,
        })
}

// ---------------------------------------------------------------------------
// Chord symbols
// ---------------------------------------------------------------------------

/// Put each chord symbol in front of the note it sounds with.
///
/// Both the melody and the chord line are read from the beginning of the part,
/// so a chord's position in time is all that is needed to find its note. A
/// chord that falls between two notes is printed on the note that is still
/// sounding, which is where a player looks for it.
///
/// Chords past the end of the melody are dropped: there is no note left to
/// print them on.
fn insert_chord_symbols(events: Vec<MusicEvent>, chords: &[TimedChord]) -> Vec<MusicEvent> {
    if chords.is_empty() {
        return events;
    }

    let mut result: Vec<MusicEvent> = Vec::with_capacity(events.len() + chords.len());
    let mut time = Frac::zero();
    let mut next = 0usize;

    for event in events {
        let duration = match &event {
            MusicEvent::Note { duration, .. } | MusicEvent::Rest { duration, .. } => *duration,
            // A bar line or an earlier chord symbol takes no time, and a chord
            // belongs after the bar line that opens its measure.
            MusicEvent::Barline(_) | MusicEvent::ChordSymbol(_) => {
                result.push(event);
                continue;
            }
        };

        let end = time.add(duration);
        let mut remainder = event;
        let mut played = Frac::zero();

        while let Some(chord) = chords.get(next) {
            if chord.start.at_least(end) {
                break;
            }
            next += 1;

            // A chord that starts while the note is still sounding is shown
            // where it starts: the note is cut in two and tied back together,
            // which is how a lead sheet writes a harmony change under a held
            // note. The second half continues a tie, so it sings no syllable
            // of its own and the lyrics stay where they were.
            //
            // `Frac::sub` saturates, so a chord that starts at or before this
            // note simply has nothing to cut.
            let offset = chord.start.sub(time);
            let gap = offset.sub(played);
            if !gap.is_zero()
                && let Some((sounded, rest)) = split_event(&remainder, gap)
            {
                result.push(sounded);
                remainder = rest;
                played = offset;
            }

            result.push(MusicEvent::ChordSymbol(chord.symbol.clone()));
        }

        result.push(remainder);
        time = end;
    }

    result
}

/// Cut a note or a rest in two after `first`, tying the halves together.
///
/// The two halves sound exactly as the undivided event did: a tie makes the
/// second half a continuation rather than a new attack, and [`slot_flags`]
/// therefore gives it no syllable of its own.
///
/// Returns `None` for an event that takes no time — there is nothing to cut —
/// and for a cut that would not leave both halves something to sound.
fn split_event(event: &MusicEvent, first: Frac) -> Option<(MusicEvent, MusicEvent)> {
    match event {
        MusicEvent::Note {
            pitches,
            duration,
            tie,
            slur_start,
            slur_end,
        } if duration.at_least(first) && !duration.sub(first).is_zero() => Some((
            MusicEvent::Note {
                pitches: pitches.clone(),
                duration: first,
                // The halves belong to one sounding note.
                tie: true,
                slur_start: *slur_start,
                slur_end: false,
            },
            MusicEvent::Note {
                pitches: pitches.clone(),
                duration: duration.sub(first),
                tie: *tie,
                slur_start: false,
                slur_end: *slur_end,
            },
        )),
        MusicEvent::Rest { duration, visible }
            if duration.at_least(first) && !duration.sub(first).is_zero() =>
        {
            Some((
                MusicEvent::Rest {
                    duration: first,
                    visible: *visible,
                },
                MusicEvent::Rest {
                    duration: duration.sub(first),
                    visible: *visible,
                },
            ))
        }
        _ => None,
    }
}

/// The chord line that goes with a part's melody, laid out in time.
///
/// The chords are looked up through [`Song::chords_for_part`], so a part that
/// has none of its own is sung over the chords of the part whose melody it
/// reuses — however long the chain of repetitions is, just as the melody
/// itself is inherited.
fn chords_for_part(song: &Song, part: &SongPart, settings: &AbcSettings) -> Vec<TimedChord> {
    if !settings.include_chords {
        return Vec::new();
    }

    song.chords_for_part(part)
        .map(|content| chords_from_content(&content.content))
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Key signatures
// ---------------------------------------------------------------------------

/// Number of sharps (positive) or flats (negative) of a key.
///
/// An unreadable key is treated as C major: an export without accidentals is
/// still a usable tune, while refusing one would lose the song entirely.
fn key_fifths(key_str: &str) -> i32 {
    Key::parse(key_str).map(|key| key.fifths()).unwrap_or(0)
}

/// Convert a key string from LilyPond format to the ABC `K:` field.
///
/// LilyPond: `"f major"`, `"d minor"`, `"bes major"` →
/// ABC: `"F"`, `"Dm"`, `"Bb"`.
pub fn convert_key_to_abc(key_str: &str) -> String {
    Key::parse(key_str)
        .map(|key| key.to_abc())
        .unwrap_or_else(|| "C".to_string())
}

// ---------------------------------------------------------------------------
// ABC rendering of music events
// ---------------------------------------------------------------------------

/// Accidentals that are currently in force, keyed by (step, octave).
/// ABC resets them at every bar line.
#[derive(Default)]
struct BarAccidentals {
    entries: Vec<((u8, i32), i8)>,
}

impl BarAccidentals {
    fn get(&self, step: u8, octave: i32) -> Option<i8> {
        self.entries
            .iter()
            .find(|((s, o), _)| *s == step && *o == octave)
            .map(|(_, alter)| *alter)
    }

    fn set(&mut self, step: u8, octave: i32, alter: i8) {
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|((s, o), _)| *s == step && *o == octave)
        {
            entry.1 = alter;
        } else {
            self.entries.push(((step, octave), alter));
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
    }
}

/// Render a duration as an ABC length modifier relative to the unit note length.
fn render_duration(duration: Frac, unit: Frac) -> String {
    let ratio = duration.div(unit);
    match (ratio.num, ratio.den) {
        (1, 1) => String::new(),
        (n, 1) => n.to_string(),
        (1, 2) => "/".to_string(),
        (1, d) => format!("/{}", d),
        (n, d) => format!("{}/{}", n, d),
    }
}

/// Render a single pitch, emitting an accidental only where it is needed.
fn render_pitch(pitch: &Pitch, key: &[i8; 7], bar: &mut BarAccidentals) -> String {
    let effective = bar
        .get(pitch.step, pitch.octave)
        .unwrap_or(key[pitch.step as usize]);

    let mut result = String::new();
    if pitch.alter != effective {
        result.push_str(match pitch.alter {
            2 => "^^",
            1 => "^",
            0 => "=",
            -1 => "_",
            -2 => "__",
            _ => "",
        });
        bar.set(pitch.step, pitch.octave, pitch.alter);
    }

    let letter = STEP_LETTERS[pitch.step as usize];
    // ABC: octave 4 is uppercase, octave 5 lowercase, then ' / , per octave.
    if pitch.octave >= 5 {
        result.push(letter);
        for _ in 5..pitch.octave {
            result.push('\'');
        }
    } else {
        result.push(letter.to_ascii_uppercase());
        for _ in pitch.octave..4 {
            result.push(',');
        }
    }

    result
}

/// Take the chord symbol waiting to be printed, as the ABC annotation that
/// goes in front of a note: `"Bm"`, or nothing when no chord changes here.
fn take_chord(chord: &mut Option<&str>) -> String {
    match chord.take() {
        Some(symbol) => format!("\"{}\"", symbol),
        None => String::new(),
    }
}

/// Render a slice of events into a single ABC music line.
fn render_events(
    events: &[MusicEvent],
    key: &[i8; 7],
    unit: Frac,
    bar: &mut BarAccidentals,
) -> String {
    render_events_from_chord(events, key, unit, bar, None)
}

/// Render a slice of events, starting from a chord that is already sounding.
///
/// `sounding` is printed on the first note, which is what an excerpt torn out
/// of the middle of a song needs: the chord it starts under was last written
/// on a phrase the reader cannot see.
fn render_events_from_chord(
    events: &[MusicEvent],
    key: &[i8; 7],
    unit: Frac,
    bar: &mut BarAccidentals,
    sounding: Option<String>,
) -> String {
    let mut pieces: Vec<String> = Vec::new();
    // A chord symbol is written as `"Bm"` glued to the front of its note, so
    // it waits here until that note is rendered.
    let mut chord: Option<&str> = sounding.as_deref();

    for event in events {
        match event {
            MusicEvent::ChordSymbol(symbol) => chord = Some(symbol),
            MusicEvent::Barline(text) => {
                bar.clear();
                pieces.push(text.clone());
            }
            MusicEvent::Rest { duration, visible } => {
                let symbol = if *visible { 'z' } else { 'x' };
                pieces.push(format!(
                    "{}{}{}",
                    take_chord(&mut chord),
                    symbol,
                    render_duration(*duration, unit)
                ));
            }
            MusicEvent::Note {
                pitches,
                duration,
                tie,
                slur_start,
                slur_end,
            } => {
                let mut text = take_chord(&mut chord);
                if *slur_start {
                    text.push('(');
                }

                if pitches.len() == 1 {
                    text.push_str(&render_pitch(&pitches[0], key, bar));
                } else {
                    text.push('[');
                    for pitch in pitches {
                        text.push_str(&render_pitch(pitch, key, bar));
                    }
                    text.push(']');
                }

                text.push_str(&render_duration(*duration, unit));

                if *tie {
                    text.push('-');
                }
                if *slur_end {
                    text.push(')');
                }
                pieces.push(text);
            }
        }
    }

    pieces.join(" ")
}

// ---------------------------------------------------------------------------
// Syllable slots and lyrics
// ---------------------------------------------------------------------------

/// Determine, for every event, whether it starts a new sung syllable.
///
/// Notes that continue a tie or that sit inside a slur are melismas and stay
/// with the preceding syllable.
pub(crate) fn slot_flags(events: &[MusicEvent]) -> Vec<bool> {
    let mut flags = Vec::with_capacity(events.len());
    let mut in_slur = false;
    let mut tie_pending = false;

    for event in events {
        match event {
            MusicEvent::Note {
                tie,
                slur_start,
                slur_end,
                ..
            } => {
                flags.push(!tie_pending && !in_slur);
                tie_pending = *tie;
                if *slur_start {
                    in_slur = true;
                }
                if *slur_end {
                    in_slur = false;
                }
            }
            _ => flags.push(false),
        }
    }

    flags
}

/// One syllable of a lyrics line.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Syllable {
    pub(crate) text: String,
    /// The syllable continues the previous word and is joined with a hyphen.
    joined: bool,
    /// The syllable sits in a region where melismata are ignored, so it takes a
    /// note of its own even where the music slurs or ties.
    ignore_melismata: bool,
}

impl Syllable {
    /// A plain syllable outside any `ignoreMelismata` region.
    fn plain(text: impl Into<String>, joined: bool) -> Self {
        Syllable {
            text: text.into(),
            joined,
            ignore_melismata: false,
        }
    }
}

/// Whether melismata are currently ignored while a lyrics block is parsed.
///
/// The state outlives a single line: LilyPond's `\set ignoreMelismata = ##t`
/// holds until the matching `\unset`, and the bracket form may wrap several
/// lines just as well.
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct IgnoreMelismata {
    /// Turned on by `\set ignoreMelismata = ##t`.
    set: bool,
    /// Open `[` brackets; they nest so that a stray one cannot swallow the
    /// rest of the song.
    brackets: usize,
}

impl IgnoreMelismata {
    fn active(&self) -> bool {
        self.set || self.brackets > 0
    }
}

/// Escape the characters ABC treats as control characters inside a `w:` line.
fn escape_lyric_text(text: &str) -> String {
    let mut result = String::new();
    for c in text.chars() {
        match c {
            '-' | '_' | '*' | '|' | '~' | '\\' => {
                result.push('\\');
                result.push(c);
            }
            _ => result.push(c),
        }
    }
    result
}

/// Split a LilyPond lyrics line into syllables.
///
/// `--` (as its own token or inside a word) marks a syllable break and `_` is a
/// melisma extender that is passed through.
///
/// Two forms switch melismata off, so that the text is spread over every note
/// even where the music slurs or ties — useful when one stanza needs a syllable
/// on each of the notes another stanza sings as a melisma:
///
/// * LilyPond's `\set ignoreMelismata = ##t` … `\unset ignoreMelismata`
/// * a `[…]` bracket around the affected words
///
/// Both may span several lines of the same lyrics block, which is why the state
/// is threaded in and out rather than reset per line. Any other inline command
/// is dropped together with its arguments.
pub(crate) fn lyrics_line_to_syllables_with(
    line: &str,
    state: &mut IgnoreMelismata,
) -> Vec<Syllable> {
    let mut syllables: Vec<Syllable> = Vec::new();
    let mut join_next = false;
    let mut words = line.split_whitespace().peekable();

    while let Some(word) = words.next() {
        if word.starts_with('\\') {
            // `\set ignoreMelismata = ##t` and `\unset ignoreMelismata` carry
            // meaning; every other command is dropped with its arguments.
            let (target, value) = skip_lyric_command(word, &mut words);
            if target == Some("ignoreMelismata") {
                // `##f` turns the setting back off just like `\unset`.
                state.set = word != "\\unset" && value.is_some_and(|value| value != "##f");
            }
            continue;
        }

        if word == "--" {
            join_next = true;
            continue;
        }

        // Brackets may stand alone or hug the words they enclose.
        let opened = word.chars().take_while(|c| *c == '[').count();
        state.brackets += opened;
        let word = &word[opened..];
        let closing = word.chars().rev().take_while(|c| *c == ']').count();
        let word = &word[..word.len() - closing];

        if word == "_" {
            syllables.push(Syllable {
                text: "_".to_string(),
                joined: false,
                ignore_melismata: state.active(),
            });
        } else {
            // A word may carry the syllable separator without spaces
            // ("hei--lig").
            for (index, chunk) in word.split("--").enumerate() {
                if chunk.is_empty() {
                    continue;
                }
                syllables.push(Syllable {
                    text: escape_lyric_text(chunk),
                    joined: join_next || index > 0,
                    ignore_melismata: state.active(),
                });
                join_next = false;
            }
            join_next = false;
        }

        state.brackets = state.brackets.saturating_sub(closing);
    }

    syllables
}

/// Split a lyrics line on its own, starting outside any ignore region.
#[cfg(test)]
fn lyrics_line_to_syllables(line: &str) -> Vec<Syllable> {
    lyrics_line_to_syllables_with(line, &mut IgnoreMelismata::default())
}

/// Split a whole lyrics block into one syllable list per line, dropping lines
/// which contain no singable text.
fn lyrics_to_lines(content: &str) -> Vec<Vec<Syllable>> {
    let mut state = IgnoreMelismata::default();
    content
        .lines()
        .map(|line| lyrics_line_to_syllables_with(line, &mut state))
        .filter(|line| !line.is_empty())
        .collect()
}

/// Render the body of a `w:` line against the notes it is sung on.
///
/// ABC binds the tokens of a `w:` line to notes one by one, so a note that
/// continues a tie or sits inside a slur needs an explicit `_` melisma marker.
/// Without it every syllable behind the melisma slides one note to the left —
/// `(F G)` under "Denn wer" would put "wer" on the second note of the slur
/// instead of holding "Denn" across both.
///
/// Whether a note takes the next syllable instead of holding the previous one.
///
/// A slur or a tie makes a note a melisma — unless the syllable waiting to be
/// sung sits in an `ignoreMelismata` region, which spreads the text over every
/// note regardless of what the music does.
pub(crate) fn note_takes_syllable(is_slot: bool, pending: Option<&Syllable>) -> bool {
    is_slot || pending.is_some_and(|syllable| syllable.ignore_melismata)
}

/// How many syllable slots a stretch of music offers to `syllables`.
///
/// Notes past the end of the text are counted by the music alone, so a line
/// with little text still reports the full capacity a caller needs to pad it
/// out to.
fn slot_capacity(events: &[MusicEvent], flags: &[bool], syllables: &[Syllable]) -> usize {
    let mut cursor = 0usize;
    let mut slots = 0usize;

    for (index, event) in events.iter().enumerate() {
        if !event.is_note() {
            continue;
        }
        if note_takes_syllable(flags[index], syllables.get(cursor)) {
            slots += 1;
            cursor = (cursor + 1).min(syllables.len());
        }
    }

    slots
}

/// How many of `syllables` fit onto the notes of `events`.
///
/// Unlike [`slot_capacity`] this stops at the end of the text. It is the
/// capacity of one music line for one particular verse — not a property of the
/// music alone, because an `ignoreMelismata` region lets a verse put text on
/// notes another verse sings as a melisma.
fn syllables_fitting(events: &[MusicEvent], flags: &[bool], syllables: &[Syllable]) -> usize {
    let mut cursor = 0usize;

    for (index, event) in events.iter().enumerate() {
        if !event.is_note() {
            continue;
        }
        if cursor >= syllables.len() {
            break;
        }
        if note_takes_syllable(flags[index], syllables.get(cursor)) {
            cursor += 1;
        }
    }

    cursor
}

/// `flags` are the slot flags of `events` and must be sliced in step with it.
///
/// Returns the rendered body together with the number of syllables it used, so
/// that a caller which must not lose surplus text can append the remainder.
fn render_syllables_over_notes(
    events: &[MusicEvent],
    flags: &[bool],
    syllables: &[Syllable],
) -> (String, usize) {
    let mut result = String::new();
    let mut cursor = 0usize;
    let mut tokens = 0usize;
    // Whether the hyphen joining the next syllable to the current word has
    // already been written. A melisma inside a word has to be spelled
    // `al- _ rea-dy`: the hyphen belongs to the syllable the melisma extends,
    // not to the one that resumes after it.
    let mut hyphen_written = false;

    for (index, event) in events.iter().enumerate() {
        if !event.is_note() {
            continue;
        }

        if note_takes_syllable(flags[index], syllables.get(cursor)) {
            // Once the text has run out the remaining notes stay bare rather
            // than getting melisma markers for a syllable that is not there.
            let Some(syllable) = syllables.get(cursor) else {
                break;
            };
            if tokens > 0 {
                result.push(if syllable.joined && !hyphen_written {
                    '-'
                } else {
                    ' '
                });
            }
            result.push_str(&syllable.text);
            hyphen_written = false;
            cursor += 1;
        } else {
            // The note belongs to the syllable written last. If the word
            // continues after the melisma, close it with its hyphen first.
            if !hyphen_written && syllables.get(cursor).is_some_and(|s| s.joined) {
                result.push('-');
                hyphen_written = true;
            }
            if tokens > 0 {
                result.push(' ');
            }
            result.push('_');
        }

        tokens += 1;
    }

    (result, cursor)
}

/// Append syllables that found no note behind an already rendered `w:` body.
fn append_surplus_syllables(body: &mut String, syllables: &[Syllable]) {
    for syllable in syllables {
        if !body.is_empty() {
            body.push(if syllable.joined { '-' } else { ' ' });
        }
        body.push_str(&syllable.text);
    }
}

/// Render a list of syllables as the body of an ABC `w:` line.
fn render_syllables(syllables: &[Syllable]) -> String {
    let mut result = String::new();
    for (index, syllable) in syllables.iter().enumerate() {
        if index > 0 {
            result.push(if syllable.joined { '-' } else { ' ' });
        }
        result.push_str(&syllable.text);
    }
    result
}

// ---------------------------------------------------------------------------
// Section assembly
// ---------------------------------------------------------------------------

/// A musical section (the stanza or the refrain) together with its lyrics.
struct Section {
    /// Text printed above the first note, or `None` for the stanza.
    annotation: Option<String>,
    events: Vec<MusicEvent>,
    /// One entry per lyrics block: an optional verse label plus its syllables.
    lyrics: Vec<(Option<String>, Vec<Vec<Syllable>>)>,
}

/// Split a section's events into music lines along the reference lyrics lines.
///
/// Returns the event ranges of each line together with the number of syllable
/// slots it holds.
pub(crate) fn segment_events(events: &[MusicEvent], reference: &[Vec<Syllable>]) -> Vec<(usize, usize, usize)> {
    let flags = slot_flags(events);
    let total_slots = flags.iter().filter(|f| **f).count();

    // Without usable lyrics the whole section becomes one line.
    if reference.is_empty() || total_slots == 0 {
        return vec![(0, events.len(), total_slots)];
    }

    let mut segments = Vec::new();
    let mut index = 0usize;

    for (line_number, line) in reference.iter().enumerate() {
        if index >= events.len() {
            break;
        }

        let is_last_line = line_number + 1 == reference.len();
        let wanted = line.len();
        let start = index;
        let mut seen = 0usize;

        if is_last_line {
            // Everything that is left belongs to the final line. Its slot count
            // is the music's capacity, not the length of this verse's text —
            // a shorter line is padded up to it.
            index = events.len();
            seen = slot_capacity(&events[start..], &flags[start..], line);
        } else {
            while index < events.len() && seen < wanted {
                if events[index].is_note() && note_takes_syllable(flags[index], line.get(seen)) {
                    seen += 1;
                }
                index += 1;
            }
            // Pull trailing bar lines and rests into this line. A melisma note
            // belongs to the syllable before it, so it stays here too.
            while index < events.len() && !flags[index] {
                index += 1;
            }
            // A chord symbol is printed on the note that follows it, so one
            // that ended up last goes to the next line together with it.
            while index > start && matches!(events[index - 1], MusicEvent::ChordSymbol(_)) {
                index -= 1;
            }
        }

        if index > start {
            segments.push((start, index, seen));
        }
    }

    if index < events.len() {
        let seen = flags[index..].iter().filter(|f| **f).count();
        segments.push((index, events.len(), seen));
    }

    segments
}

/// Render one section into ABC lines.
fn render_section(
    section: &Section,
    key: &[i8; 7],
    unit: Frac,
    bar: &mut BarAccidentals,
) -> String {
    // The first lyrics block defines where the music lines are broken.
    let reference: &[Vec<Syllable>] = section
        .lyrics
        .first()
        .map(|(_, lines)| lines.as_slice())
        .unwrap_or(&[]);

    let segments = segment_events(&section.events, reference);
    // Computed over the whole section so that slur and tie state is not lost
    // at a segment boundary; sliced per segment below.
    let flags = slot_flags(&section.events);

    // Flatten every verse into a single syllable stream so that verses with a
    // different line layout still line up with the music.
    let mut streams: Vec<(Option<String>, Vec<Syllable>)> = section
        .lyrics
        .iter()
        .map(|(label, lines)| {
            (
                label.clone(),
                lines.iter().flatten().cloned().collect::<Vec<Syllable>>(),
            )
        })
        .collect();

    let mut output = String::new();
    let mut cursors = vec![0usize; streams.len()];

    for (segment_index, (start, end, slots)) in segments.iter().enumerate() {
        let mut line = render_events(&section.events[*start..*end], key, unit, bar);

        if segment_index == 0
            && let Some(annotation) = &section.annotation {
                line = format!("\"^{}\" {}", annotation, line);
            }

        output.push_str(&line);
        output.push('\n');

        for (stream_index, (label, syllables)) in streams.iter_mut().enumerate() {
            let cursor = cursors[stream_index];
            if cursor >= syllables.len() && segment_index > 0 {
                continue;
            }

            let is_last_segment = segment_index + 1 == segments.len();
            // Never write more syllables than the line has notes — ABC would
            // drop the surplus and the text would slide out of alignment. The
            // capacity is measured per verse: an `ignoreMelismata` region lets
            // this one put text on notes another verse holds a syllable over.
            let take = syllables_fitting(
                &section.events[*start..*end],
                &flags[*start..*end],
                &syllables[cursor..],
            );

            let mut chunk: Vec<Syllable> = syllables[cursor..cursor + take].to_vec();
            cursors[stream_index] = cursor + take;

            // A verse line shorter than the melody is padded with skip markers
            // so the following lines stay aligned.
            if !is_last_segment && chunk.len() < *slots {
                for _ in chunk.len()..*slots {
                    chunk.push(Syllable::plain("*", false));
                }
            }

            if chunk.is_empty() {
                continue;
            }

            // The verse number is bound to the first note with `~`.
            let prefix = if segment_index == 0 {
                label.clone().map(|l| format!("{}~", l)).unwrap_or_default()
            } else {
                String::new()
            };

            // The chunk is already capped at the line's slot count, so nothing
            // is left over here.
            let (body, _) = render_syllables_over_notes(
                &section.events[*start..*end],
                &flags[*start..*end],
                &chunk,
            );
            output.push_str(&format!("w:{}{}\n", prefix, body));
        }
    }

    // Text that has no notes left to sit on (a verse with more lines than the
    // melody has phrases) is kept as a comment rather than silently dropped or
    // pushed onto notes it does not belong to.
    for (stream_index, (label, syllables)) in streams.iter().enumerate() {
        let cursor = cursors[stream_index];
        if cursor >= syllables.len() {
            continue;
        }
        output.push_str(&format!(
            "% unaligned {}{}\n",
            label.clone().map(|l| format!("{} ", l)).unwrap_or_default(),
            render_syllables(&syllables[cursor..])
        ));
    }

    output
}

// ---------------------------------------------------------------------------
// Song → sections
// ---------------------------------------------------------------------------

/// A part together with the melody it sings, which may be another part's.
fn part_with_voice<'a>(
    song: &'a Song,
    part: &'a SongPart,
) -> Option<(&'a SongPart, &'a SongPartContent)> {
    song.voice_for_part(part).map(|voice| (part, voice))
}

/// Find voice content that is stored on the part itself (not inherited).
fn find_own_voice(part: &SongPart) -> Option<&SongPartContent> {
    part.contents.iter().find(|content| {
        matches!(
            content.content_type,
            SongPartContentType::LeadVoice
                | SongPartContentType::SupranoVoice
                | SongPartContentType::AltoVoice
                | SongPartContentType::TenorVoice
                | SongPartContentType::BassVoice
        )
    })
}

/// Build the ABC header (everything up to and including the `K:` field).
fn build_header(song: &Song, settings: &AbcSettings) -> String {
    let mut header = String::new();
    header.push_str("X:1\n");
    header.push_str(&format!("T:{}\n", song.title));

    if let Some(author) = song.tag("author") {
        header.push_str(&format!("C:{}\n", author));
    }

    if let Some(time) = song.score.time.as_ref() {
        header.push_str(&format!("M:{}\n", time));
    } else {
        header.push_str("M:none\n");
    }

    header.push_str(&format!("L:{}\n", settings.unit_note_length));

    let key = song
        .score
        .key
        .as_ref()
        .map(|k| convert_key_to_abc(k))
        .unwrap_or_else(|| "C".to_string());
    header.push_str(&format!("K:{}\n", key));
    // A single-voice tune does not need a V: field, but declaring it keeps the
    // output usable as-is when further voices are added.
    header.push_str("V:1\n");

    header
}

/// Build a text-only tune for a song that carries no notation.
///
/// There is no staff to hang syllables on, so the lyrics go into `W:` fields —
/// the ABC standard's "words printed after the tune" — instead of the `w:`
/// lines that align text to notes. `K:none` closes the header without claiming
/// a key the song does not have.
fn abc_lyrics_only(song: &Song) -> String {
    let mut output = String::from("X:1\n");
    output.push_str(&format!("T:{}\n", song.title));
    if let Some(author) = song.tag("author") {
        output.push_str(&format!("C:{}\n", author));
    }
    output.push_str("K:none\n");

    for (index, block) in crate::exporter::readable_lyrics_blocks(song)
        .iter()
        .enumerate()
    {
        if index > 0 {
            // An empty W: field is the standard's blank line between verses.
            output.push_str("W:\n");
        }
        for (line_number, line) in block.lines.iter().enumerate() {
            let prefix = if line_number == 0 {
                format!("{} ", block.label)
            } else {
                String::new()
            };
            output.push_str(&format!("W:{}{}\n", prefix, line));
        }
    }

    output
}

/// Collect the stanza and refrain sections of a song in singing order.
fn build_sections(song: &Song, settings: &AbcSettings) -> Result<Vec<Section>, String> {
    use crate::song::SongPartType;

    let parts = song.parts();

    let mut verse_parts: Vec<&SongPart> = parts
        .iter()
        .filter(|part| part.part_type == SongPartType::Verse)
        .collect();
    verse_parts.sort_by_key(|part| part.number);

    let refrain_parts: Vec<&SongPart> = parts
        .iter()
        .filter(|part| part.part_type.is_chorus_like())
        .collect();

    // The stanza melody; fall back to any part that carries a voice so that
    // refrain-only or single-block songs still export. The part it came from
    // is kept too — it is the one whose chord line goes with the melody.
    let (stanza_part, stanza_voice) = verse_parts
        .iter()
        .find_map(|part| part_with_voice(song, part))
        .or_else(|| parts.iter().find_map(|part| part_with_voice(song, part)))
        .ok_or_else(|| "Song has no voice content for ABC export".to_string())?;

    let refrain_voice: Option<(&SongPart, &SongPartContent)> = refrain_parts
        .iter()
        .find_map(|part| find_own_voice(part).map(|voice| (*part, voice)));

    // --- Verse lyrics ---
    let mut verse_lyrics: Vec<(Option<String>, Vec<Vec<Syllable>>)> = Vec::new();
    let mut verse_number = 1u32;
    for part in &verse_parts {
        for content in &part.contents {
            if content.content_type.is_lyrics() {
                verse_lyrics.push((
                    Some(format!("{}.", verse_number)),
                    lyrics_to_lines(&content.content),
                ));
                verse_number += 1;
            }
        }
    }

    // Songs without verse parts (e.g. a lyrics-only refrain) still need lyrics.
    if verse_lyrics.is_empty() {
        for part in parts {
            for content in &part.contents {
                if content.content_type.is_lyrics() {
                    verse_lyrics.push((
                        Some(format!("{}.", verse_number)),
                        lyrics_to_lines(&content.content),
                    ));
                    verse_number += 1;
                }
            }
        }
    }

    if !settings.include_all_verses {
        verse_lyrics.truncate(1);
    }

    // --- Refrain lyrics ---
    let refrain_lyrics: Vec<Vec<Syllable>> = refrain_parts
        .iter()
        .find_map(|part| {
            part.contents
                .iter()
                .find(|content| content.content_type.is_lyrics())
        })
        .map(|content| lyrics_to_lines(&content.content))
        .unwrap_or_default();

    let stanza_events = insert_chord_symbols(
        parse_voice(&stanza_voice.content),
        &chords_for_part(song, stanza_part, settings),
    );

    // A refrain without its own melody shares the stanza music; its text is
    // added as one more lyrics line underneath the stanza.
    let Some((refrain_part, refrain_voice)) = refrain_voice else {
        let mut lyrics = verse_lyrics;
        if !refrain_lyrics.is_empty() {
            lyrics.push((Some("R.".to_string()), refrain_lyrics));
        }
        return Ok(vec![Section {
            annotation: None,
            events: stanza_events,
            lyrics,
        }]);
    };

    let refrain_events = insert_chord_symbols(
        parse_voice(&refrain_voice.content),
        &chords_for_part(song, refrain_part, settings),
    );

    let stanza_section = Section {
        annotation: Some("Stanza".to_string()),
        events: stanza_events,
        lyrics: verse_lyrics,
    };
    let refrain_section = Section {
        annotation: Some("Refrain".to_string()),
        events: refrain_events,
        lyrics: if refrain_lyrics.is_empty() {
            Vec::new()
        } else {
            vec![(None, refrain_lyrics)]
        },
    };

    let refrain_first = song
        .part_orders
        .first()
        .is_some_and(|order| order.is_refrain_first());

    Ok(if refrain_first {
        vec![refrain_section, stanza_section]
    } else {
        vec![stanza_section, refrain_section]
    })
}

/// Insert the bar lines the LilyPond source left out.
///
/// LilyPond treats `|` as an optional bar *check*, so hand written melodies
/// frequently omit some of them. In ABC bar lines are structural — a missing
/// one merges two measures — so every time a full measure has been filled and
/// no bar line follows, one is inserted.
///
/// The measure fill is carried across sections because a stanza that ends on an
/// incomplete bar is completed by the pickup of the refrain.
fn insert_missing_barlines(sections: &mut [Section], bar_length: Frac, initial_fill: Frac) {
    if bar_length.is_zero() {
        return;
    }

    let mut fill = initial_fill;
    let section_count = sections.len();

    for (section_index, section) in sections.iter_mut().enumerate() {
        let is_last_section = section_index + 1 == section_count;
        let events = std::mem::take(&mut section.events);
        let event_count = events.len();
        let mut rebarred: Vec<MusicEvent> = Vec::with_capacity(event_count);

        for (index, event) in events.into_iter().enumerate() {
            let duration = match &event {
                MusicEvent::Barline(_) => {
                    // Trust an explicit bar line and start a fresh measure.
                    fill = Frac::zero();
                    rebarred.push(event);
                    continue;
                }
                MusicEvent::Note { duration, .. } | MusicEvent::Rest { duration, .. } => *duration,
                // A chord symbol belongs to the note behind it; it neither
                // fills the measure nor starts a new one.
                MusicEvent::ChordSymbol(_) => {
                    rebarred.push(event);
                    continue;
                }
            };

            rebarred.push(event);

            fill = fill.add(duration);
            let mut crossed = false;
            while fill.at_least(bar_length) {
                fill = fill.sub(bar_length);
                crossed = true;
            }

            // Only a measure that ends exactly here needs a bar line.
            if !crossed || !fill.is_zero() {
                continue;
            }

            let is_final_event = is_last_section && index + 1 == event_count;
            let next_is_barline = matches!(rebarred.last(), Some(MusicEvent::Barline(_)));
            if is_final_event || next_is_barline {
                continue;
            }

            rebarred.push(MusicEvent::Barline("|".to_string()));
        }

        section.events = rebarred;
    }

    // A bar line inserted right before an explicit one would double up.
    for section in sections.iter_mut() {
        section.events.dedup_by(|a, b| {
            matches!((&*a, &*b), (MusicEvent::Barline(_), MusicEvent::Barline(second))
                if second == "|")
        });
    }
}

/// The length of one measure as a fraction of a whole note, from the `M:` tag.
fn meter_bar_length(song: &Song) -> Frac {
    match song.score.time.as_ref() {
        Some(time) => {
            let mut parts = time.trim().split('/');
            let beats: u32 = parts.next().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
            let unit: u32 = parts.next().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
            if beats == 0 || unit == 0 {
                Frac::zero()
            } else {
                Frac::new(beats, unit)
            }
        }
        None => Frac::zero(),
    }
}

/// How much of the first measure the anacrusis leaves empty.
fn initial_bar_fill(song: &Song, bar_length: Frac) -> Frac {
    match song.score.partial {
        Some(partial) if partial > 0 => bar_length.sub(Frac::new(1, partial)),
        _ => Frac::zero(),
    }
}

/// Append a closing bar line to the last section if it has none.
fn ensure_final_barline(sections: &mut [Section]) {
    if let Some(section) = sections.last_mut() {
        let has_final = matches!(
            section.events.last(),
            Some(MusicEvent::Barline(text)) if text == "|]"
        );
        if !has_final {
            // Drop a trailing plain bar line so we do not emit `| |]`.
            if matches!(section.events.last(), Some(MusicEvent::Barline(_))) {
                section.events.pop();
            }
            section.events.push(MusicEvent::Barline("|]".to_string()));
        }
    }
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// The music of one song part, cut into phrases along its lyrics lines.
///
/// This is what lets a presentation slide show the notes that belong to exactly
/// the lyrics printed underneath them: ask for phrases `2..4` and you get a
/// playable tune covering the third and fourth lyrics line, nothing more.
///
/// ```
/// use cantara_songlib::exporter::abc::{AbcSettings, PartPhrases};
/// use cantara_songlib::importer::song_yml;
///
/// let content = std::fs::read_to_string("tests/data/Amazing Grace.song.yml").unwrap();
/// let song = song_yml::import_from_yml_string(&content).unwrap();
/// let verse = song.part(&"verse.1".parse().unwrap()).unwrap();
///
/// let phrases = PartPhrases::of(&song, verse, &AbcSettings::default()).unwrap();
/// assert_eq!(phrases.len(), 4); // "Amazing Grace" has four lines per verse
///
/// let excerpt = phrases.excerpt(0..2).unwrap();
/// assert!(excerpt.starts_with("X:1"));
/// ```
pub struct PartPhrases {
    events: Vec<MusicEvent>,
    /// One `(start, end, syllables)` triple per lyrics line.
    segments: Vec<(usize, usize, usize)>,
    header: String,
    unit: Frac,
    key: [i8; 7],
}

impl PartPhrases {
    /// Split a part's melody into phrases.
    ///
    /// The melody is looked up through [`Song::voice_for_part`], so a verse
    /// that only references another verse's tune works too. Returns `None` when
    /// no melody can be found.
    ///
    /// The phrase boundaries come from the part's own lyrics: a note that
    /// continues a tie or sits inside a slur is a melisma and stays with the
    /// preceding syllable, so counting syllables against notes lines up.
    pub fn of(song: &Song, part: &SongPart, settings: &AbcSettings) -> Option<PartPhrases> {
        let voice = song.voice_for_part(part)?;

        let mut sections = [Section {
            annotation: None,
            events: insert_chord_symbols(
                parse_voice(&voice.content),
                &chords_for_part(song, part, settings),
            ),
            lyrics: Vec::new(),
        }];

        let bar_length = meter_bar_length(song);
        insert_missing_barlines(&mut sections, bar_length, initial_bar_fill(song, bar_length));
        ensure_final_barline(&mut sections);

        let events = std::mem::take(&mut sections[0].events);

        // The lyrics of the part itself define where the phrases end. Any
        // language will do — every language of a part sings the same melody.
        let reference: Vec<Vec<Syllable>> = part
            .lyrics_for(None, song.default_language.as_deref())
            .map(|content| lyrics_to_lines(&content.content))
            .unwrap_or_default();

        let segments = segment_events(&events, &reference);

        let fifths = song.score.key.as_ref().map(|key| key_fifths(key)).unwrap_or(0);

        Some(PartPhrases {
            events,
            segments,
            header: build_excerpt_header(song, settings),
            unit: parse_unit_note_length(&settings.unit_note_length),
            key: key_alterations(fifths),
        })
    }

    /// How many phrases the melody has — one per lyrics line.
    pub fn len(&self) -> usize {
        self.segments.len()
    }

    /// Whether the part has no phrases at all.
    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    /// How many syllables the phrase at `index` carries.
    pub fn syllables(&self, index: usize) -> usize {
        self.segments.get(index).map_or(0, |(_, _, count)| *count)
    }

    /// A standalone ABC tune covering the phrases in `lines`, notes only.
    ///
    /// Each phrase becomes one music line, so the notation breaks where the
    /// lyrics break. Use [`PartPhrases::excerpt_with_lyrics`] to write the
    /// words under the notes as well.
    ///
    /// Returns `None` for an empty or out-of-range request.
    pub fn excerpt(&self, lines: std::ops::Range<usize>) -> Option<String> {
        self.render_excerpt(lines, &[])
    }

    /// A standalone ABC tune covering the phrases in `lines`, with `lyrics`
    /// written underneath the notes.
    ///
    /// `lyrics` is the text as the song stores it, with its `--` syllable
    /// markers intact — those are what tell a syllable from a word. Line *i* of
    /// the text goes under phrase *i*, so the notation ends up with as many
    /// systems as the text has lines and breaks in the same places.
    ///
    /// A text line with fewer syllables than its phrase has notes is padded
    /// with ABC's `*` skip marker so the remaining words stay under the right
    /// notes. A line with more syllables is written out in full: because every
    /// phrase carries its own `w:` line, the surplus cannot push the next line
    /// out of place, and cutting it would show a mangled word.
    ///
    /// ```
    /// use cantara_songlib::exporter::abc::{AbcSettings, PartPhrases};
    /// use cantara_songlib::importer::song_yml;
    ///
    /// let content = std::fs::read_to_string("tests/data/Amazing Grace.song.yml").unwrap();
    /// let song = song_yml::import_from_yml_string(&content).unwrap();
    /// let verse = song.part(&"verse.1".parse().unwrap()).unwrap();
    /// let lyrics = verse.lyrics_for(None, None).unwrap();
    ///
    /// let phrases = PartPhrases::of(&song, verse, &AbcSettings::default()).unwrap();
    /// let abc = phrases.excerpt_with_lyrics(0..2, &lyrics.content).unwrap();
    ///
    /// // One music line and one lyrics line per phrase.
    /// assert_eq!(abc.matches("w:").count(), 2);
    /// assert!(abc.contains("w:A-ma-zing _ grace, How sweet the sound"));
    /// ```
    pub fn excerpt_with_lyrics(
        &self,
        lines: std::ops::Range<usize>,
        lyrics: &str,
    ) -> Option<String> {
        self.render_excerpt(lines, &lyrics_to_lines(lyrics))
    }

    /// Render the phrases in `lines`, one music line each, optionally followed
    /// by the matching `w:` line.
    fn render_excerpt(
        &self,
        lines: std::ops::Range<usize>,
        lyrics: &[Vec<Syllable>],
    ) -> Option<String> {
        if lines.start >= lines.end || lines.end > self.segments.len() {
            return None;
        }

        // One accidental state for the whole excerpt: an accidental carries
        // over a line break as long as the bar has not ended.
        let mut bar = BarAccidentals::default();
        let mut body = String::new();
        let flags = slot_flags(&self.events);

        // An excerpt is a tune of its own: whoever reads it cannot see the
        // phrases before it, so the chord that is still sounding at its first
        // note has to be printed again even though the full export leaves a
        // held chord unrepeated.
        let mut carried = self.chord_in_force(self.segments[lines.start].0);

        for index in lines.clone() {
            let (start, end, slots) = self.segments[index];
            let music = match carried.take() {
                Some(chord) => render_events_from_chord(
                    &self.events[start..end],
                    &self.key,
                    self.unit,
                    &mut bar,
                    Some(chord),
                ),
                None => render_events(&self.events[start..end], &self.key, self.unit, &mut bar),
            };
            if music.trim().is_empty() {
                continue;
            }

            body.push_str(&music);
            body.push('\n');

            if let Some(line) = lyrics.get(index) {
                let mut syllables: Vec<Syllable> = line.clone();
                // Pad so that the remaining words stay under the right notes.
                while syllables.len() < slots {
                    syllables.push(Syllable::plain("*", false));
                }
                if !syllables.is_empty() {
                    let (mut line, used) = render_syllables_over_notes(
                        &self.events[start..end],
                        &flags[start..end],
                        &syllables,
                    );
                    // A phrase with more syllables than notes is written out in
                    // full — every phrase has its own `w:` line, so the surplus
                    // cannot displace anything, and cutting it would show a
                    // mangled word.
                    append_surplus_syllables(&mut line, &syllables[used..]);
                    body.push_str(&format!("w:{}\n", line));
                }
            }
        }

        if body.trim().is_empty() {
            return None;
        }

        Some(format!("{}{}", self.header, body))
    }

    /// The chord still sounding when the event at `index` is reached, unless
    /// that event is itself preceded by a chord symbol — then the excerpt
    /// states its own harmony and nothing has to be carried in.
    fn chord_in_force(&self, index: usize) -> Option<String> {
        if matches!(self.events.get(index), Some(MusicEvent::ChordSymbol(_))) {
            return None;
        }

        self.events[..index].iter().rev().find_map(|event| match event {
            MusicEvent::ChordSymbol(symbol) => Some(symbol.clone()),
            _ => None,
        })
    }

    /// How many syllables the phrases in `lines` carry in total.
    pub fn syllables_in(&self, lines: std::ops::Range<usize>) -> usize {
        self.segments[lines.start.min(self.segments.len())..lines.end.min(self.segments.len())]
            .iter()
            .map(|(_, _, count)| count)
            .sum()
    }
}

/// The header of an excerpt tune.
///
/// Unlike a full export this leaves out `T:` and `C:` — a slide shows the title
/// elsewhere, and an ABC renderer would print it above the staff.
fn build_excerpt_header(song: &Song, settings: &AbcSettings) -> String {
    let mut header = String::from("X:1\n");

    match &song.score.time {
        Some(time) => header.push_str(&format!("M:{}\n", time)),
        None => header.push_str("M:none\n"),
    }
    header.push_str(&format!("L:{}\n", settings.unit_note_length));

    let key = song
        .score
        .key
        .as_ref()
        .map(|key| convert_key_to_abc(key))
        .unwrap_or_else(|| "C".to_string());
    header.push_str(&format!("K:{}\n", key));

    header
}

/// Generate a complete ABC notation file from a [`crate::song::Song`].
///
/// The result contains the header fields, the melody and one `w:` lyrics line
/// per verse aligned to the notes. If the refrain has its own melody it is
/// emitted as a separate, labelled section.
///
/// A song without any notation is exported as a text-only tune whose lyrics sit
/// in `W:` fields — see [`abc_lyrics_only`].
///
/// Returns an error only if the song has neither notation nor lyrics.
pub fn abc_from_song(song: &Song, settings: &AbcSettings) -> Result<String, String> {
    if !song.has_voice_content() {
        if !song.has_lyrics_content() {
            return Err("Song has neither voice nor lyrics content for ABC export".to_string());
        }
        return Ok(abc_lyrics_only(song));
    }

    let mut output = build_header(song, settings);

    let unit = parse_unit_note_length(&settings.unit_note_length);
    let fifths = song.score.key.as_ref().map(|k| key_fifths(k)).unwrap_or(0);
    let key = key_alterations(fifths);

    let mut sections = build_sections(song, settings)?;
    let bar_length = meter_bar_length(song);
    insert_missing_barlines(&mut sections, bar_length, initial_bar_fill(song, bar_length));
    ensure_final_barline(&mut sections);

    let mut bar = BarAccidentals::default();
    for (index, section) in sections.iter().enumerate() {
        // A blank line would end the tune, so sections are separated by a
        // comment line instead.
        if index > 0 {
            output.push_str("%\n");
        }
        output.push_str(&render_section(section, &key, unit, &mut bar));
    }

    Ok(output)
}

/// Generate ABC notation with the whole melody on one line and the lyrics
/// stacked underneath it.
///
/// This is useful when the caller wants to re-flow the music themselves; the
/// syllable-to-note alignment is identical to [`abc_from_song`].
pub fn abc_from_song_separated(song: &Song, settings: &AbcSettings) -> Result<String, String> {
    let mut output = build_header(song, settings);

    let unit = parse_unit_note_length(&settings.unit_note_length);
    let fifths = song.score.key.as_ref().map(|k| key_fifths(k)).unwrap_or(0);
    let key = key_alterations(fifths);

    let mut sections = build_sections(song, settings)?;
    let bar_length = meter_bar_length(song);
    insert_missing_barlines(&mut sections, bar_length, initial_bar_fill(song, bar_length));
    ensure_final_barline(&mut sections);

    let mut bar = BarAccidentals::default();
    for (index, section) in sections.iter().enumerate() {
        if index > 0 {
            output.push_str("%\n");
        }

        let mut line = render_events(&section.events, &key, unit, &mut bar);
        if let Some(annotation) = &section.annotation {
            line = format!("\"^{}\" {}", annotation, line);
        }
        output.push_str(&line);
        output.push('\n');

        let flags = slot_flags(&section.events);
        for (label, lines) in &section.lyrics {
            let syllables: Vec<Syllable> = lines.iter().flatten().cloned().collect();
            if syllables.is_empty() {
                continue;
            }
            let prefix = label.clone().map(|l| format!("{}~", l)).unwrap_or_default();
            let (mut body, used) =
                render_syllables_over_notes(&section.events, &flags, &syllables);
            append_surplus_syllables(&mut body, &syllables[used..]);
            output.push_str(&format!("w:{}{}\n", prefix, body));
        }
    }

    Ok(output)
}

/// Generate a standalone ABC tune for a single song part.
pub fn abc_part_from_song(
    song: &Song,
    part_number: usize,
    settings: &AbcSettings,
) -> Result<String, String> {
    let parts = song.parts();

    let part = parts
        .get(part_number)
        .ok_or_else(|| format!("Part number {} out of range", part_number))?;

    let voice = song
        .voice_for_part(part)
        .ok_or_else(|| format!("Part {} has no voice content", part.id()))?;

    let unit = parse_unit_note_length(&settings.unit_note_length);
    let fifths = song.score.key.as_ref().map(|k| key_fifths(k)).unwrap_or(0);
    let key_alter = key_alterations(fifths);

    let mut output = String::new();
    output.push_str(&format!("X:{}\n", part_number + 1));
    output.push_str(&format!("T:{} - {}\n", song.title, part.id()));
    if let Some(author) = song.tag("author") {
        output.push_str(&format!("C:{}\n", author));
    }
    if let Some(time) = song.score.time.as_ref() {
        output.push_str(&format!("M:{}\n", time));
    } else {
        output.push_str("M:none\n");
    }
    output.push_str(&format!("L:{}\n", settings.unit_note_length));
    output.push_str(&format!(
        "K:{}\n",
        song.score.key.as_ref()
            .map(|k| convert_key_to_abc(k))
            .unwrap_or_else(|| "C".to_string())
    ));
    output.push_str("V:1\n");

    let lyrics: Vec<(Option<String>, Vec<Vec<Syllable>>)> = part
        .contents
        .iter()
        .filter(|content| content.content_type.is_lyrics())
        .map(|content| (None, lyrics_to_lines(&content.content)))
        .collect();

    let mut sections = [Section {
        annotation: None,
        events: insert_chord_symbols(
            parse_voice(&voice.content),
            &chords_for_part(song, part, settings),
        ),
        lyrics,
    }];
    let bar_length = meter_bar_length(song);
    insert_missing_barlines(&mut sections, bar_length, initial_bar_fill(song, bar_length));
    ensure_final_barline(&mut sections);

    let mut bar = BarAccidentals::default();
    output.push_str(&render_section(&sections[0], &key_alter, unit, &mut bar));

    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::importer::song_yml;
    use crate::song::{LyricLanguage, Song, SongPartContent, SongPartContentType, SongPartType};

    fn amazing_grace() -> Song {
        let content = std::fs::read_to_string("tests/data/Amazing Grace.song.yml").unwrap();
        song_yml::import_from_yml_string(&content).unwrap()
    }

    fn sei_nicht_stolz() -> Song {
        let content =
            std::fs::read_to_string("tests/data/Sei nicht stolz auf das, was du bist.song.yml")
                .unwrap();
        song_yml::import_from_yml_string(&content).unwrap()
    }

    // --- Header ---------------------------------------------------------

    #[test]
    fn test_abc_export_basic_header() {
        let abc = abc_from_song(&amazing_grace(), &AbcSettings::default()).unwrap();

        assert!(abc.contains("X:1"));
        assert!(abc.contains("T:Amazing Grace"));
        assert!(abc.contains("C:John Newton"));
        assert!(abc.contains("K:F"));
        assert!(abc.contains("M:3/4"));
        assert!(abc.contains("L:1/4"));
    }

    #[test]
    fn test_header_field_order() {
        let abc = abc_from_song(&amazing_grace(), &AbcSettings::default()).unwrap();
        let m = abc.find("M:").unwrap();
        let l = abc.find("L:").unwrap();
        let k = abc.find("K:").unwrap();
        assert!(m < l && l < k, "M: must precede L: which must precede K:");
    }

    // --- Key signatures -------------------------------------------------

    #[test]
    fn test_convert_key_to_abc() {
        assert_eq!(convert_key_to_abc("f major"), "F");
        assert_eq!(convert_key_to_abc("d minor"), "Dm");
        assert_eq!(convert_key_to_abc("C major"), "C");
        assert_eq!(convert_key_to_abc("G mixolydian"), "Gmix");
        assert_eq!(convert_key_to_abc("E dorian"), "Edor");
        assert_eq!(convert_key_to_abc("bes major"), "Bb");
        assert_eq!(convert_key_to_abc("fis minor"), "F#m");
    }

    #[test]
    fn test_key_fifths() {
        assert_eq!(key_fifths("c major"), 0);
        assert_eq!(key_fifths("d major"), 2);
        assert_eq!(key_fifths("f major"), -1);
        assert_eq!(key_fifths("bes major"), -2);
        assert_eq!(key_fifths("a minor"), 0);
        assert_eq!(key_fifths("d minor"), -1);
    }

    #[test]
    fn test_key_alterations() {
        // D major: F# and C#
        let alterations = key_alterations(2);
        assert_eq!(alterations[3], 1, "f should be sharp");
        assert_eq!(alterations[0], 1, "c should be sharp");
        assert_eq!(alterations[4], 0, "g stays natural");
    }

    // --- Durations ------------------------------------------------------

    #[test]
    fn test_parse_lilypond_duration() {
        assert_eq!(parse_lilypond_duration("4"), Some(Frac::new(1, 4)));
        assert_eq!(parse_lilypond_duration("8"), Some(Frac::new(1, 8)));
        assert_eq!(parse_lilypond_duration("2."), Some(Frac::new(3, 4)));
        assert_eq!(parse_lilypond_duration("4.."), Some(Frac::new(7, 16)));
        assert_eq!(parse_lilypond_duration(""), None);
    }

    #[test]
    fn test_render_duration_relative_to_unit() {
        let unit = Frac::new(1, 4);
        assert_eq!(render_duration(Frac::new(1, 4), unit), "");
        assert_eq!(render_duration(Frac::new(1, 2), unit), "2");
        assert_eq!(render_duration(Frac::new(1, 8), unit), "/");
        assert_eq!(render_duration(Frac::new(1, 16), unit), "/4");
        // A dotted half note is three quarter notes — never "2." in ABC.
        assert_eq!(render_duration(Frac::new(3, 4), unit), "3");
        // A dotted quarter note is one and a half quarter notes.
        assert_eq!(render_duration(Frac::new(3, 8), unit), "3/2");
    }

    #[test]
    fn test_duration_is_carried_over() {
        // In LilyPond a note without a duration reuses the previous one.
        let events = parse_voice("c8 d e f");
        let durations: Vec<Frac> = events
            .iter()
            .filter_map(|e| match e {
                MusicEvent::Note { duration, .. } => Some(*duration),
                _ => None,
            })
            .collect();
        assert_eq!(durations, vec![Frac::new(1, 8); 4]);
    }

    #[test]
    fn prose_in_a_melody_does_not_become_notes() {
        // A clef name and a comment both hold letters that start like notes.
        let events = parse_voice("\\clef bass c4 % the refrain\nd4");
        let pitches: Vec<Pitch> = events
            .iter()
            .filter_map(|event| match event {
                MusicEvent::Note { pitches, .. } => Some(pitches[0]),
                _ => None,
            })
            .collect();
        assert_eq!(pitches.len(), 2, "{:?}", events);
    }

    #[test]
    fn an_inline_key_does_not_add_its_tonic_to_the_melody() {
        let events = parse_voice("\\key g \\major fis4 g");
        assert_eq!(events.iter().filter(|event| event.is_note()).count(), 2);
        assert_eq!(voice_duration("\\key g \\major fis4 g"), Frac::new(1, 2));
    }

    #[test]
    fn a_voices_length_is_the_sum_of_its_notes() {
        assert_eq!(voice_duration("c4 d e f"), Frac::new(1, 1));
        assert_eq!(voice_duration("c'4 d e f | g2 g2 |"), Frac::new(2, 1));
        assert_eq!(voice_duration("c2. r4"), Frac::new(1, 1));
        assert_eq!(voice_duration(""), Frac::zero());
    }

    // --- Pitches --------------------------------------------------------

    #[test]
    fn test_parse_note_name_accidentals() {
        assert_eq!(parse_note_name("c"), Some((0, 0, 1)));
        assert_eq!(parse_note_name("fis"), Some((3, 1, 3)));
        assert_eq!(parse_note_name("bes"), Some((6, -1, 3)));
        assert_eq!(parse_note_name("as"), Some((5, -1, 2)));
        assert_eq!(parse_note_name("es"), Some((2, -1, 2)));
        assert_eq!(parse_note_name("cisis"), Some((0, 2, 5)));
    }

    #[test]
    fn test_relative_octave_resolution() {
        // \relative c' { c d e f g a b c } stays within one ascending scale.
        let events = parse_voice("c4 d e f g a b c");
        let octaves: Vec<i32> = events
            .iter()
            .filter_map(|e| match e {
                MusicEvent::Note { pitches, .. } => Some(pitches[0].octave),
                _ => None,
            })
            .collect();
        assert_eq!(octaves, vec![4, 4, 4, 4, 4, 4, 4, 5]);
    }

    #[test]
    fn test_relative_octave_marks() {
        // The melody of "Sei nicht stolz": `a2.` is followed by `d,`, which has
        // to drop an octave below the d LilyPond would pick on its own.
        let events = parse_voice("d8 e fis a2. d,8 e");
        let pitches: Vec<Pitch> = events
            .iter()
            .filter_map(|e| match e {
                MusicEvent::Note { pitches, .. } => Some(pitches[0]),
                _ => None,
            })
            .collect();
        // \relative c' — d e fis all sit in the octave of middle C.
        assert_eq!(pitches[0].octave, 4);
        assert_eq!(pitches[3].octave, 4, "a after fis stays in the same octave");
        // Nearest d to a4 would be d5; the comma lowers it back to d4.
        assert_eq!(pitches[4].step, 1);
        assert_eq!(pitches[4].octave, 4);
    }

    #[test]
    fn test_no_lilypond_octave_marks_leak_into_output() {
        let abc = abc_from_song(&sei_nicht_stolz(), &AbcSettings::default()).unwrap();
        for line in abc.lines() {
            if line.starts_with("w:") || line.starts_with(|c: char| c.is_ascii_uppercase()) {
                continue;
            }
            assert!(
                !line.contains(",'"),
                "LilyPond octave syntax leaked into: {}",
                line
            );
        }
        // Lowercase note followed by a comma is not valid ABC.
        assert!(!abc.contains("d,"), "found LilyPond-style octave mark d,");
    }

    #[test]
    fn test_accidental_only_emitted_when_needed() {
        // D major has F# in the key signature, so `fis` needs no accidental.
        let mut song = Song::new("Key Test");
        song.score.key = Some("d major".to_string());
        song.score.time = Some("4/4".to_string());
        let id = song.add_part_of_type(SongPartType::Verse, Some(1));
        {
            let part = song.part_mut(&id).unwrap();
            part.add_content(SongPartContent {
                content_type: SongPartContentType::LeadVoice,
                content: "fis4 f g a".to_string(),
                text_chords: Vec::new(),
            });
            part.add_content(SongPartContent {
                content_type: SongPartContentType::Lyrics {
                    language: LyricLanguage::Default,
                },
                content: "one two three four".to_string(),
                text_chords: Vec::new(),
            });
        }

        let abc = abc_from_song(&song, &AbcSettings::default()).unwrap();
        let music = abc.lines().find(|l| l.starts_with('^') || l.contains('F')).unwrap();
        // fis -> F (from the key), f -> =F (natural sign needed).
        assert!(music.contains("=F"), "expected a natural sign in {}", music);
    }

    // --- Ties and slurs -------------------------------------------------

    #[test]
    fn test_tie_becomes_abc_dash() {
        let events = parse_voice("c2~ c2");
        match &events[0] {
            MusicEvent::Note { tie, .. } => assert!(*tie),
            other => panic!("expected a note, got {:?}", other),
        }
        let abc = render_events(
            &events,
            &key_alterations(0),
            Frac::new(1, 4),
            &mut BarAccidentals::default(),
        );
        assert_eq!(abc, "C2- C2");
    }

    #[test]
    fn test_slur_uses_abc_parentheses() {
        let events = parse_voice("c8( d)");
        let abc = render_events(
            &events,
            &key_alterations(0),
            Frac::new(1, 4),
            &mut BarAccidentals::default(),
        );
        // LilyPond puts `(` after the first note of the slur, ABC before it.
        assert_eq!(abc, "(C/ D/)");
    }

    #[test]
    fn test_slurred_and_tied_notes_do_not_consume_syllables() {
        let events = parse_voice("c4 d8( e) f4~ f4");
        let flags = slot_flags(&events);
        assert_eq!(flags.iter().filter(|f| **f).count(), 3);
    }

    /// Render `syllables` over `voice` the way a `w:` line is built.
    fn w_line(voice: &str, syllables: &str) -> String {
        let events = parse_voice(voice);
        let flags = slot_flags(&events);
        render_syllables_over_notes(&events, &flags, &lyrics_line_to_syllables(syllables)).0
    }

    /// ABC binds one `w:` token per note, so every note a slur or a tie
    /// swallows needs a `_`. Without it the text slides off the melody from the
    /// melisma onwards.
    #[test]
    fn test_melisma_holds_its_syllable_over_every_slurred_note() {
        // The refrain of "Sei nicht stolz": "Denn" spans the slurred fis–g.
        assert_eq!(
            w_line("fis8( g ) | a8 a a a d,4.", "Denn wer sich rüh -- men will,"),
            "Denn _ wer sich rüh-men will,"
        );
    }

    #[test]
    fn test_melisma_marks_tied_notes_too() {
        assert_eq!(w_line("c4 d4~ d4 e4", "one two three"), "one two _ three");
    }

    #[test]
    fn test_several_melismas_in_one_line() {
        assert_eq!(
            w_line("d8( e ) | f f g f8( e )", "denn er ist uns nicht"),
            "denn _ er ist uns nicht _"
        );
    }

    /// A melisma inside a word keeps the hyphen on the syllable it extends —
    /// `al- _ rea-dy`, never `al _-rea-dy`.
    #[test]
    fn test_melisma_inside_a_word_keeps_the_hyphen_with_its_syllable() {
        // Slur on the first syllable of the word …
        assert_eq!(w_line("c4( d ) e4 f4", "al -- rea -- dy"), "al- _ rea-dy");
        // … and on the second: the hyphen always closes the syllable the
        // melisma extends, so the word never breaks across the marker.
        assert_eq!(w_line("c4 d4( e ) f4", "al -- rea -- dy"), "al-rea- _ dy");
    }

    /// A note without text left stays bare instead of collecting stray markers.
    #[test]
    fn test_melisma_marker_stops_when_the_text_runs_out() {
        assert_eq!(w_line("c4 d4 e4 f4", "one two"), "one two");
    }

    /// Rests carry no lyrics token at all.
    #[test]
    fn test_rests_do_not_take_a_syllable_or_a_melisma_marker() {
        assert_eq!(w_line("c4 r4 d8( e )", "one two"), "one two _");
    }

    // --- Ignoring melismata ---------------------------------------------

    /// Inside an `ignoreMelismata` region the text is spread over every note,
    /// slur or no slur, so no `_` is emitted.
    #[test]
    fn test_set_ignore_melismata_spreads_the_text_over_every_note() {
        assert_eq!(
            w_line(
                "c4( d ) e f",
                "\\set ignoreMelismata = ##t one two three four"
            ),
            "one two three four"
        );
    }

    /// The same music without the setting holds the first syllable.
    #[test]
    fn test_without_the_setting_the_slur_is_a_melisma_again() {
        assert_eq!(w_line("c4( d ) e f", "one two three"), "one _ two three");
    }

    #[test]
    fn test_unset_ignore_melismata_switches_back_mid_line() {
        // Two slurs: the first falls inside the region and is spread over, the
        // second is behind the `\unset` and becomes a melisma again.
        assert_eq!(
            w_line(
                "c4( d ) e f( g ) a",
                "\\set ignoreMelismata = ##t one two \\unset ignoreMelismata three four five"
            ),
            "one two three four _ five"
        );
    }

    /// `##f` is the other way LilyPond turns the setting off.
    #[test]
    fn test_setting_ignore_melismata_to_false_turns_it_off() {
        assert_eq!(
            w_line(
                "c4( d ) e",
                "\\set ignoreMelismata = ##f one two"
            ),
            "one _ two"
        );
    }

    /// The bracket form is the shorthand for the same thing.
    #[test]
    fn test_brackets_ignore_melismata() {
        assert_eq!(w_line("c4( d ) e f", "[one two] three four"), "one two three four");
    }

    /// Brackets may hug their words rather than standing alone.
    #[test]
    fn test_brackets_may_be_attached_to_the_words() {
        assert_eq!(w_line("c4( d ) e", "[Da -- rum] hier"), "Da-rum hier");
    }

    /// Outside the brackets the melisma is back.
    #[test]
    fn test_brackets_only_reach_to_the_closing_one() {
        assert_eq!(
            w_line("c4 d4( e ) f", "[one] two three"),
            "one two _ three"
        );
    }

    /// A `[` that is never closed must not swallow the rest of the song, and a
    /// stray `]` must not underflow the nesting count.
    #[test]
    fn test_unbalanced_brackets_are_survivable() {
        assert_eq!(w_line("c4( d ) e", "[one two"), "one two");
        assert_eq!(w_line("c4( d ) e", "one] two"), "one _ two");
    }

    /// The setting holds across the lines of one lyrics block, the way
    /// LilyPond's does — it ends at `\unset`, not at the line break.
    #[test]
    fn test_ignore_melismata_spans_lines_of_a_block() {
        let lines = lyrics_to_lines("\\set ignoreMelismata = ##t one\ntwo\n\\unset ignoreMelismata three");
        assert!(lines[0][0].ignore_melismata, "{:?}", lines);
        assert!(lines[1][0].ignore_melismata, "the setting ended at the line break");
        assert!(!lines[2][0].ignore_melismata, "{:?}", lines);
    }

    #[test]
    fn test_brackets_span_lines_of_a_block() {
        let lines = lyrics_to_lines("[one\ntwo]\nthree");
        assert!(lines[0][0].ignore_melismata, "{:?}", lines);
        assert!(lines[1][0].ignore_melismata, "{:?}", lines);
        assert!(!lines[2][0].ignore_melismata, "{:?}", lines);
    }

    /// Commands other than `ignoreMelismata` are still dropped whole.
    #[test]
    fn test_other_commands_are_still_dropped_with_their_arguments() {
        let syllables = lyrics_line_to_syllables("\\set fontSize = #2 one two");
        assert_eq!(render_syllables(&syllables), "one two");
    }

    /// The case this exists for: one stanza needs a syllable on a note that
    /// another stanza sings as a melisma. Both have to stay aligned, and the
    /// following music line must start in the same place for both.
    #[test]
    fn test_stanzas_with_and_without_melismata_stay_aligned() {
        let yml = r#"
version: 0.1
title: Mixed Melismata
score:
  key: c major
  time: 4/4
parts:
  - type: stanza
    contents:
    - type: voice
      number: 1
      content: |
        c4( d ) e f | g4 a b c
    - type: lyrics
      number: 1
      content: |
        one two three
        four five six seven
    - type: lyrics
      number: 2
      content: |
        [ei ne] zwei drei
        vier fünf sechs sieben
"#;
        let song = song_yml::import_from_yml_string(yml).unwrap();
        let abc = abc_from_song(&song, &AbcSettings::default()).unwrap();

        // The slur holds "one" in verse 1 but carries "ne" in verse 2.
        assert!(abc.contains("w:1.~one _ two three"), "{}", abc);
        assert!(abc.contains("w:2.~ei ne zwei drei"), "{}", abc);
        // Both verses resume together on the second music line.
        assert!(abc.contains("w:four five six seven"), "{}", abc);
        assert!(abc.contains("w:vier fünf sechs sieben"), "{}", abc);
        // Nothing was pushed past the end of the melody.
        assert!(!abc.contains("% unaligned"), "{}", abc);
    }

    // --- Bar lines and rests --------------------------------------------

    #[test]
    fn test_bar_lines_and_final_bar() {
        let events = parse_voice("c4 d4 | e4 f4 \\bar \"|.\"");
        let abc = render_events(
            &events,
            &key_alterations(0),
            Frac::new(1, 4),
            &mut BarAccidentals::default(),
        );
        assert_eq!(abc, "C D | E F |]");
    }

    #[test]
    fn test_rests() {
        let events = parse_voice("r4 r2 s4");
        let abc = render_events(
            &events,
            &key_alterations(0),
            Frac::new(1, 4),
            &mut BarAccidentals::default(),
        );
        assert_eq!(abc, "z z2 x");
    }

    #[test]
    fn test_lilypond_commands_are_dropped() {
        let events = parse_voice("c4 \\breathe d4 \\set foo = ##t\ne4");
        assert_eq!(events.iter().filter(|e| e.is_note()).count(), 3);
    }

    // --- Lyrics ---------------------------------------------------------

    #[test]
    fn test_syllable_splitting() {
        let syllables = lyrics_line_to_syllables("A -- ma -- zing grace");
        assert_eq!(syllables.len(), 4);
        assert_eq!(render_syllables(&syllables), "A-ma-zing grace");
    }

    #[test]
    fn test_syllable_splitting_without_spaces() {
        let syllables = lyrics_line_to_syllables("A--ma--zing grace");
        assert_eq!(render_syllables(&syllables), "A-ma-zing grace");
    }

    #[test]
    fn test_lyrics_commands_are_removed() {
        let syllables =
            lyrics_line_to_syllables("\\set ignoreMelismata = ##t Da -- rum \\unset ignoreMelismata");
        assert_eq!(render_syllables(&syllables), "Da-rum");
    }

    #[test]
    fn test_melisma_marker_survives() {
        let syllables = lyrics_line_to_syllables("weg -- ge -- tan. _");
        assert_eq!(render_syllables(&syllables), "weg-ge-tan. _");
    }

    #[test]
    fn test_every_verse_gets_its_own_w_line() {
        let abc = abc_from_song(&amazing_grace(), &AbcSettings::default()).unwrap();

        // Three verses × four lyric lines each.
        assert_eq!(abc.matches("w:").count(), 12);
        // "zing" is held across the slurred `a8( f)`, so a melisma marker follows.
        assert!(abc.contains("w:1.~A-ma-zing _ grace,"));
        assert!(abc.contains("w:2.~"));
        assert!(abc.contains("w:3.~"));
    }

    #[test]
    fn test_syllables_align_with_notes() {
        // Amazing Grace: every lyric line must match its music line exactly.
        let song = amazing_grace();
        let sections = build_sections(&song, &AbcSettings::default()).unwrap();
        let section = &sections[0];
        let reference: Vec<Vec<Syllable>> = section.lyrics[0].1.clone();
        let segments = segment_events(&section.events, &reference);

        assert_eq!(segments.len(), reference.len());
        for (index, (_, _, slots)) in segments.iter().enumerate() {
            assert_eq!(
                *slots,
                reference[index].len(),
                "line {} has {} notes but {} syllables",
                index + 1,
                slots,
                reference[index].len()
            );
        }
    }

    #[test]
    fn test_verse_number_only_on_first_line() {
        let abc = abc_from_song(&amazing_grace(), &AbcSettings::default()).unwrap();
        assert_eq!(abc.matches("w:1.~").count(), 1);
        assert_eq!(abc.matches("w:2.~").count(), 1);
    }

    #[test]
    fn test_only_first_verse_when_requested() {
        let settings = AbcSettings {
            include_all_verses: false,
            ..AbcSettings::default()
        };
        let abc = abc_from_song(&amazing_grace(), &settings).unwrap();
        assert_eq!(abc.matches("w:").count(), 4);
        assert!(abc.contains("w:1.~"));
        assert!(!abc.contains("w:2.~"));
    }

    #[test]
    fn test_custom_unit_note_length() {
        let settings = AbcSettings {
            unit_note_length: "1/8".to_string(),
            ..AbcSettings::default()
        };
        let abc = abc_from_song(&amazing_grace(), &settings).unwrap();
        assert!(abc.contains("L:1/8"));
        // With L:1/8 a quarter note is written as "2".
        assert!(abc.contains("C2"));
    }

    // --- Refrain --------------------------------------------------------

    #[test]
    fn test_refrain_with_own_melody_gets_its_own_section() {
        let abc = abc_from_song(&sei_nicht_stolz(), &AbcSettings::default()).unwrap();

        assert!(abc.contains("\"^Refrain\""), "refrain section missing:\n{}", abc);
        assert!(
            abc.contains("Denn _ wer sich rüh-men will,"),
            "refrain lyrics missing:\n{}",
            abc
        );
        // The refrain text must not be glued onto a stanza lyrics line.
        let stanza_line = abc
            .lines()
            .find(|l| l.starts_with("w:1.~"))
            .expect("first verse line");
        assert!(!stanza_line.contains("Denn wer sich"));
    }

    #[test]
    fn test_refrain_without_own_melody_is_extra_lyrics_line() {
        let yml = r#"
version: 0.1
title: Shared Melody
score:
  key: c major
  time: 4/4
parts:
  - type: stanza
    contents:
    - type: voice
      number: 1
      content: |
        c4 d e f
    - type: lyrics
      number: 1
      content: |
        one two three four
  - type: refrain
    contents:
    - type: lyrics
      number: 1
      content: |
        five six se -- ven
"#;
        let song = song_yml::import_from_yml_string(yml).unwrap();
        let abc = abc_from_song(&song, &AbcSettings::default()).unwrap();

        assert!(abc.contains("w:1.~one two three four"));
        assert!(abc.contains("w:R.~five six se-ven"));
        assert!(!abc.contains("\"^Refrain\""));
    }

    #[test]
    fn test_refrain_first_song_puts_refrain_first() {
        let yml = r#"
version: 0.1
title: Refrain First
score:
  key: c major
  time: 4/4
orders:
  - refrain-stanza-refrain
parts:
  - type: stanza
    contents:
    - type: voice
      number: 1
      content: |
        c4 d e f
    - type: lyrics
      number: 1
      content: |
        one two three four
  - type: refrain
    contents:
    - type: voice
      number: 1
      content: |
        g4 a b c
    - type: lyrics
      number: 1
      content: |
        five six se -- ven eight
"#;
        let song = song_yml::import_from_yml_string(yml).unwrap();
        let abc = abc_from_song(&song, &AbcSettings::default()).unwrap();

        let refrain_position = abc.find("\"^Refrain\"").expect("refrain section");
        let stanza_position = abc.find("\"^Stanza\"").expect("stanza section");
        assert!(refrain_position < stanza_position);
    }

    // --- Errors and misc ------------------------------------------------

    /// Build a song whose only content is one verse of lyrics.
    fn lyrics_only_song(title: &str, lyrics: &str) -> Song {
        let mut song = Song::new(title);
        let id = song.add_part_of_type(SongPartType::Verse, Some(1));
        let part = song.part_mut(&id).unwrap();
        part.add_content(SongPartContent {
            content_type: SongPartContentType::Lyrics {
                language: LyricLanguage::Default,
            },
            content: lyrics.to_string(),
            text_chords: Vec::new(),
        });
        song
    }

    /// Without notation there is no staff to align syllables to, so the text
    /// goes into `W:` fields instead of `w:` lines.
    #[test]
    fn test_song_without_voice_exports_its_lyrics_as_words() {
        let song = lyrics_only_song("Test No Voice", "Test lyrics\nSecond line");
        let abc = abc_from_song(&song, &AbcSettings::default()).unwrap();

        assert!(abc.contains("T:Test No Voice"), "{}", abc);
        assert!(abc.contains("W:1. Test lyrics"), "{}", abc);
        assert!(abc.contains("W:Second line"), "{}", abc);
        // No staff means no note-aligned lyrics line and no voice.
        assert!(!abc.contains("\nw:"), "{}", abc);
        assert!(!abc.contains("V:1"), "{}", abc);
    }

    /// The syllable markup is for singing, not for reading.
    #[test]
    fn test_lyrics_only_export_strips_the_syllable_markup() {
        let song = lyrics_only_song("Markup", "A -- ma -- zing grace _");
        let abc = abc_from_song(&song, &AbcSettings::default()).unwrap();

        assert!(abc.contains("W:1. Amazing grace"), "{}", abc);
    }

    /// A song with nothing in it at all is still an error — the caller decides
    /// whether that deserves a warning or a failure.
    #[test]
    fn test_song_without_voice_and_lyrics_is_an_error() {
        let mut song = Song::new("Empty");
        song.add_part_of_type(SongPartType::Verse, Some(1));

        let result = abc_from_song(&song, &AbcSettings::default());
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("neither voice nor lyrics"));
    }

    #[test]
    fn test_abc_part_export() {
        let abc = abc_part_from_song(&amazing_grace(), 0, &AbcSettings::default()).unwrap();
        assert!(abc.contains("X:1"));
        assert!(abc.contains("Amazing Grace"));
        assert!(abc.contains("w:"));
    }

    #[test]
    fn test_abc_separated_export() {
        let abc = abc_from_song_separated(&amazing_grace(), &AbcSettings::default()).unwrap();
        assert!(abc.contains("T:Amazing Grace"));
        assert!(abc.contains("w:1.~A-ma-zing"));
    }

    /// An empty line terminates a tune in ABC — everything after it is ignored
    /// by renderers, so the body must not contain one.
    #[test]
    fn test_no_blank_lines_inside_the_tune() {
        for song in [amazing_grace(), sei_nicht_stolz()] {
            for output in [
                abc_from_song(&song, &AbcSettings::default()).unwrap(),
                abc_from_song_separated(&song, &AbcSettings::default()).unwrap(),
                abc_part_from_song(&song, 0, &AbcSettings::default()).unwrap(),
            ] {
                assert!(
                    !output.trim_end().contains("\n\n"),
                    "a blank line would end the tune early:\n{}",
                    output
                );
            }
        }
    }

    // --- Bar lines ------------------------------------------------------

    #[test]
    fn test_missing_barlines_are_inserted() {
        // LilyPond treats `|` as an optional check; ABC needs it to be present.
        let mut sections = [Section {
            annotation: None,
            events: parse_voice("c4 d e f g a b c"),
            lyrics: Vec::new(),
        }];
        insert_missing_barlines(&mut sections, Frac::new(4, 4), Frac::zero());

        let abc = render_events(
            &sections[0].events,
            &key_alterations(0),
            Frac::new(1, 4),
            &mut BarAccidentals::default(),
        );
        assert_eq!(abc, "C D E F | G A B c");
    }

    #[test]
    fn test_existing_barlines_are_not_duplicated() {
        let mut sections = [Section {
            annotation: None,
            events: parse_voice("c4 d e f | g a b c"),
            lyrics: Vec::new(),
        }];
        insert_missing_barlines(&mut sections, Frac::new(4, 4), Frac::zero());

        let abc = render_events(
            &sections[0].events,
            &key_alterations(0),
            Frac::new(1, 4),
            &mut BarAccidentals::default(),
        );
        assert_eq!(abc, "C D E F | G A B c");
    }

    #[test]
    fn test_anacrusis_is_respected() {
        let mut song = Song::new("Pickup");
        song.score.key = Some("c major".to_string());
        song.score.time = Some("4/4".to_string());
        song.score.partial = Some(4);
        let id = song.add_part_of_type(SongPartType::Verse, Some(1));
        {
            let part = song.part_mut(&id).unwrap();
            part.add_content(SongPartContent {
                content_type: SongPartContentType::LeadVoice,
                // One pickup note, then two full bars.
                content: "g4 c4 d e f g a b c".to_string(),
                text_chords: Vec::new(),
            });
            part.add_content(SongPartContent {
                content_type: SongPartContentType::Lyrics {
                    language: LyricLanguage::Default,
                },
                content: "a b c d e f g h i".to_string(),
                text_chords: Vec::new(),
            });
        }

        let abc = abc_from_song(&song, &AbcSettings::default()).unwrap();
        let music = abc
            .lines()
            .find(|line| line.starts_with("G,"))
            .expect("music line");
        // The bar line has to follow the single pickup note, not the fourth one.
        assert_eq!(music, "G, | C D E F | G A B c |]");
    }

    #[test]
    fn test_tune_ends_with_final_barline() {
        let abc = abc_from_song(&amazing_grace(), &AbcSettings::default()).unwrap();
        assert!(abc.contains("|]"), "missing final bar line:\n{}", abc);
    }
}
