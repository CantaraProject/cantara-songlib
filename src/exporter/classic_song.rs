//! Writing the classic Cantara `.song` format.
//!
//! The counterpart of [`crate::importer::classic_song`]. The format holds
//! tags and blocks of lyrics in the order they are sung, and nothing else:
//! refrains are written out every time, and notation is lost.

use std::collections::BTreeMap;

/// Write tags and lyrics as the content of a `.song` file.
///
/// `lyrics` are lines, with a blank one between two blocks. The title comes
/// first, the other tags follow in alphabetical order. A tag is one line in
/// this format, so the lines of a longer value are joined with `" / "`.
///
/// ```
/// use cantara_songlib::exporter::classic_song::write_song;
/// use std::collections::BTreeMap;
///
/// let tags = BTreeMap::from([
///     ("author".to_string(), "John Newton".to_string()),
///     ("title".to_string(), "Amazing Grace".to_string()),
/// ]);
///
/// assert_eq!(
///     write_song(&tags, &["Amazing grace", "how sweet the sound"]),
///     "#title: Amazing Grace\n#author: John Newton\n\nAmazing grace\nhow sweet the sound\n"
/// );
/// ```
pub fn write_song<S: AsRef<str>>(tags: &BTreeMap<String, String>, lyrics: &[S]) -> String {
    let title = tags.get_key_value("title");
    let others = tags.iter().filter(|(key, _)| *key != "title");

    let mut out = String::new();
    for (key, value) in title.into_iter().chain(others) {
        let value: Vec<&str> = value
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        if !value.is_empty() {
            out.push_str(&format!("#{key}: {}\n", value.join(" / ")));
        }
    }

    if !lyrics.is_empty() {
        out.push('\n');
    }
    for line in lyrics {
        out.push_str(line.as_ref());
        out.push('\n');
    }
    out
}
