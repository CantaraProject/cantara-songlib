//! This module contains helper functions for parsing meta data

use std::collections::HashMap;
use std::path::Path;

/// Reads one `#key: value` line.
///
/// The key is everything up to the *first* colon, so a value may contain
/// further ones (`#bible: John 3:16`) and a key may contain more than letters
/// (`#ccli-songnumber: 123`, `#background-image: sky.jpg`). It is lower-cased,
/// because tags are looked up without regard to case.
///
/// Returns `None` for a line that is no tag, or one without a key or a value.
///
/// ```
/// use cantara_songlib::importer::metadata::parse_metadata_line;
///
/// assert_eq!(
///     parse_metadata_line("#Bible: John 3:16"),
///     Some(("bible".to_string(), "John 3:16".to_string()))
/// );
/// assert_eq!(parse_metadata_line("# just a comment"), None);
/// ```
pub fn parse_metadata_line(line: &str) -> Option<(String, String)> {
    let (key, value) = line.trim().strip_prefix('#')?.split_once(':')?;
    let (key, value) = (key.trim(), value.trim());

    match key.is_empty() || value.is_empty() {
        true => None,
        false => Some((key.to_lowercase(), value.to_string())),
    }
}

/// Splits the metadata off the top of a block.
///
/// The lines starting with `#` that open a block are its metadata; whatever
/// follows them is lyrics. Usually a blank line separates the two, but a file
/// that leaves it out must not lose its first stanza over it.
pub fn split_leading_metadata<'a, 'b>(lines: &'b [&'a str]) -> (&'b [&'a str], &'b [&'a str]) {
    let count = lines
        .iter()
        .take_while(|line| line.trim_start().starts_with('#'))
        .count();
    lines.split_at(count)
}

/// Parses a meta data block and returns a key value hashmap
pub fn parse_metadata_block(block: &str) -> HashMap<String, String> {
    block.lines().filter_map(parse_metadata_line).collect()
}

/// The value of the `#title` tag, if the content has one.
pub fn get_title_from_file_content(content: &str) -> Option<String> {
    content
        .lines()
        .filter_map(parse_metadata_line)
        .find(|(key, _)| key == "title")
        .map(|(_, title)| title)
}

pub fn get_filename_without_extension(path: &str) -> Option<&str> {
    Path::new(path)
        .file_stem()           // Gets filename without extension
        .and_then(|s| s.to_str()) // Converts OsStr to str
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_metadata_parsing() {
        let metadata_block: &str = "#title: Test \n\
            #author: J.S. Bach";
        let metadata = parse_metadata_block(metadata_block);
        
        assert_eq!(metadata.len(), 2);
        assert_eq!(metadata.get("title").unwrap(), "Test");
        assert_eq!(metadata.get("author").unwrap(), "J.S. Bach");
    }

    /// Tags such as these come out of Cantara 2 and used to be dropped, because
    /// only letters, digits and underscores counted as a key.
    #[test]
    fn test_a_key_may_contain_a_hyphen() {
        let metadata =
            parse_metadata_block("#ccli-songnumber: 4711\n#background-image: my sky.jpg");

        assert_eq!(metadata["ccli-songnumber"], "4711");
        assert_eq!(metadata["background-image"], "my sky.jpg");
    }

    #[test]
    fn test_a_tag_without_key_or_value_is_no_tag() {
        for line in ["#author:", "#: value", "#", "# comment", "author: x", ""] {
            assert_eq!(parse_metadata_line(line), None, "for {line:?}");
        }
    }

    #[test]
    fn test_get_filename_without_extension() {
        assert!(get_filename_without_extension("test.abc").unwrap() == "test");
        assert!(get_filename_without_extension("/a/v/c/test.abc").unwrap() == "test");
        assert!(get_filename_without_extension("hallo welt").unwrap() == "hallo welt");
        assert!(get_filename_without_extension("").is_none());
    }
}