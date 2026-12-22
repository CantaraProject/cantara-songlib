//! Reading the metadata templates of Cantara 2.
//!
//! Before it was built on this library, Cantara 2 had a template language of
//! its own for the meta information line. The templates people wrote in it live
//! on in their configuration files, so [`convert_meta_syntax`] turns them into
//! the Handlebars templates [`crate::templating`] understands.

/// Cantara 2's template language, as Handlebars.
///
/// Cantara 2 wrote a metadata line like
///
/// ```text
/// {%author%}Author: {author}
/// {%bible%}Bible reference: {bible}
/// ```
///
/// `{name}` is the value of a tag, and `{%name%}` opens a stretch that is only
/// printed when the song has that tag at all — so a song without an author
/// does not project the word "Author:" followed by nothing. That stretch ends
/// at `{%end%}` or, failing that, at the end of the line; Cantara 2 splits its
/// template on line breaks and never looks past one.
///
/// Handlebars says the same things with `{{name}}` and `{{#if name}}…{{/if}}`,
/// so the conversion is a rewrite rather than a reimplementation. Names are
/// wrapped in brackets where they are not plain identifiers, since a tag such
/// as `ccli-songnumber` would otherwise be read as a subtraction.
///
/// A `</br>` is how the configuration file stores a line break, the file being
/// one line per setting.
///
/// A template that is Handlebars already is returned unchanged, so converting
/// twice does no harm.
///
/// ```
/// use cantara_songlib::legacy_template::convert_meta_syntax;
///
/// let converted = convert_meta_syntax("{%author%}Author: {author}");
/// assert_eq!(converted, "{{#if author}}Author: {{author}}{{/if}}");
/// assert_eq!(convert_meta_syntax(&converted), converted);
/// ```
pub fn convert_meta_syntax(source: &str) -> String {
    let source = source.replace("</br>", "\n").replace("<br>", "\n");

    // The old syntax has no use for two braces in a row.
    if source.contains("{{") {
        return source;
    }

    source
        .lines()
        .map(convert_meta_line)
        .collect::<Vec<String>>()
        .join("\n")
}

/// One line of a Cantara 2 template.
fn convert_meta_line(line: &str) -> String {
    let characters: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    // How many `{%name%}` are still waiting to be closed. A line ends them all,
    // because that is where Cantara 2 stopped looking.
    let mut open = 0usize;
    let mut index = 0usize;

    while index < characters.len() {
        let Some((token, next)) = read_token(&characters, index) else {
            out.push(characters[index]);
            index += 1;
            continue;
        };
        index = next;

        match token {
            Token::End => {
                if open > 0 {
                    open -= 1;
                    out.push_str("{{/if}}");
                }
            }
            Token::Condition(name) => {
                open += 1;
                out.push_str(&format!("{{{{#if {}}}}}", handlebars_name(&name)));
            }
            Token::Value(name) => {
                out.push_str(&format!("{{{{{}}}}}", handlebars_name(&name)));
            }
        }
    }

    for _ in 0..open {
        out.push_str("{{/if}}");
    }
    out
}

/// What a `{…}` in a Cantara 2 template turned out to be.
enum Token {
    /// `{%end%}`
    End,
    /// `{%name%}`
    Condition(String),
    /// `{name}`
    Value(String),
}

/// Reads one `{…}` starting at `index`, and says where it ended.
///
/// `None` when there is no complete, non-empty one there — a stray brace is
/// literal text, exactly as it was in Cantara 2.
fn read_token(characters: &[char], index: usize) -> Option<(Token, usize)> {
    if characters.get(index) != Some(&'{') {
        return None;
    }

    let close = characters[index + 1..].iter().position(|c| *c == '}')? + index + 1;
    let inner: String = characters[index + 1..close].iter().collect();
    let after = close + 1;

    // `{%name%}` — the `%` belongs to the delimiter, not to the name.
    if let Some(name) = inner
        .strip_prefix('%')
        .and_then(|rest| rest.strip_suffix('%'))
    {
        let name = name.trim().to_lowercase();
        return match name.as_str() {
            "" => None,
            "end" => Some((Token::End, after)),
            _ => Some((Token::Condition(name), after)),
        };
    }

    let name = inner.trim().to_lowercase();
    match name.is_empty() {
        true => None,
        false => Some((Token::Value(name), after)),
    }
}

/// A tag name as a Handlebars path.
///
/// Anything that is not a bare identifier goes in brackets — Handlebars' own
/// escape for a name it would otherwise try to read as an expression.
fn handlebars_name(name: &str) -> String {
    let plain = !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');

    match plain {
        true => name.to_string(),
        false => format!("[{name}]"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The whole point of the old syntax: a song without an author does not
    /// project the word "Autor:" with nothing after it.
    #[test]
    fn a_condition_becomes_an_if_that_ends_with_the_line() {
        assert_eq!(
            convert_meta_syntax("{%author%}Autor: {author}"),
            "{{#if author}}Autor: {{author}}{{/if}}"
        );
    }

    /// The configuration file is one line per setting, so a template with
    /// several lines is stored with `</br>` where the breaks were — and each
    /// line closes its own conditions, as Cantara 2 did.
    #[test]
    fn a_stored_line_break_becomes_a_line_break() {
        let converted =
            convert_meta_syntax("{%bible%}Bibelstellen: {bible}</br>{%author%}Autor: {author}");

        assert_eq!(
            converted,
            "{{#if bible}}Bibelstellen: {{bible}}{{/if}}\n\
             {{#if author}}Autor: {{author}}{{/if}}"
        );
    }

    /// A tag with a hyphen in it is not a subtraction. Handlebars needs the
    /// brackets, and the real configuration file is full of such tags.
    #[test]
    fn a_name_that_is_not_an_identifier_is_bracketed() {
        assert_eq!(
            convert_meta_syntax(
                "{%ccli-songnumber%}CCLI: {ccli-songnumber} | {ccli-licensenumber}"
            ),
            "{{#if [ccli-songnumber]}}CCLI: {{[ccli-songnumber]}} | \
             {{[ccli-licensenumber]}}{{/if}}"
        );

        // Handlebars would read a leading digit as a number, too.
        assert_eq!(convert_meta_syntax("{2nd}"), "{{[2nd]}}");
    }

    /// `{%end%}` closes a condition early, so that a line can go on saying
    /// something after it.
    #[test]
    fn an_explicit_end_closes_the_condition_where_it_stands() {
        assert_eq!(
            convert_meta_syntax("{%author%}Autor: {author}{%end%} — immer"),
            "{{#if author}}Autor: {{author}}{{/if}} — immer"
        );
    }

    /// Two conditions on one line nest, and both are closed — an unbalanced
    /// template would refuse to compile and leave the user with no metadata at
    /// all.
    #[test]
    fn every_condition_is_closed() {
        let converted = convert_meta_syntax("{%a%}A {%b%}B");
        assert_eq!(converted, "{{#if a}}A {{#if b}}B{{/if}}{{/if}}");

        // An `{%end%}` with nothing open is dropped rather than written out
        // as a stray `{{/if}}`.
        assert_eq!(convert_meta_syntax("{%end%}text"), "text");

        // Whatever the template, the result compiles.
        for source in [
            REAL_CONFIG_META,
            "{%a%}{%end%}{%end%}{%b%}",
            "{ } {} {%%} plain text",
            "",
        ] {
            let converted = convert_meta_syntax(source);
            assert!(
                crate::templating::MetaTemplate::parse(&converted).is_ok(),
                "{source:?} became {converted:?}, which does not compile"
            );
        }
    }

    const REAL_CONFIG_META: &str = "{%bible%}Bibelstellen: {bible}</br>{%author%}Autor: \
        {author}</br>{%text%}Text 詞: {text}</br>{%ccli-songnumber%}CCLI Liednummer: \
        {ccli-songnumber} | Lizensnummer: {ccli-licensenumber}";

    /// A brace that opens nothing is text, exactly as it was in Cantara 2.
    #[test]
    fn a_stray_brace_is_left_alone() {
        assert_eq!(convert_meta_syntax("a { b"), "a { b");
        assert_eq!(convert_meta_syntax("a } b"), "a } b");
        assert_eq!(convert_meta_syntax("{}"), "{}");
        assert_eq!(convert_meta_syntax("{  }"), "{  }");
    }

    /// Non-ASCII text passes through untouched — the real file has Chinese in
    /// it, and the conversion walks the template by character.
    #[test]
    fn text_that_is_not_ascii_survives() {
        assert_eq!(
            convert_meta_syntax("{%text%}Text 詞: {text}"),
            "{{#if text}}Text 詞: {{text}}{{/if}}"
        );
    }

    /// And the whole thing renders what Cantara 2 rendered.
    #[test]
    fn the_converted_template_says_what_the_old_one_said() {
        use crate::song::Song;
        use crate::templating::MetaTemplate;

        let converted = convert_meta_syntax(REAL_CONFIG_META);
        let template = MetaTemplate::parse(&converted).expect("a template");

        let mut song = Song::new("Amazing Grace");
        song.set_tag("author", "John Newton");
        let rendered = template.render_song(&song).expect("a line");

        assert_eq!(rendered, "Autor: John Newton");

        // A song with nothing at all yields no line rather than a row of
        // empty labels.
        assert_eq!(template.render_song(&Song::new("Untitled")), None);
    }
}
