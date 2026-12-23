# The C interface

Programs that are not written in Rust use this library through the functions in
`src/ffi.rs`. Cantara 2, written in Free Pascal, is the first of them.

## Building

```bash
cargo rustc --profile capi --no-default-features --lib --crate-type staticlib
cargo rustc --profile capi --no-default-features --lib --crate-type cdylib
```

The result is in `target/capi/`, the header in `target/cantarasonglib.h`.

* The `capi` profile optimises for size like `release` does, but keeps
  unwinding. With `panic = "abort"` a bug in this library would take the calling
  program down; with `capi` the function reports a failure.
* `--no-default-features` leaves out the command line wrapper.
* A static library is only small in the finished program if the linker removes
  unused sections (`--gc-sections`, or `-dead_strip` on macOS). It also needs
  the libraries `rustc --print native-static-libs` lists, on Linux
  `-lgcc_s -lm -lpthread -ldl -lc`.

## Rules

* Strings are UTF-8 and NUL-terminated.
* Give every returned `char *` back with `cantara_string_free` and every song
  with `cantara_song_free`. The version string is the only exception.
* Null means failure. If `error` is not null, a message is stored there, which
  has to be freed too. On success it is set to null.

## Functions

| Function | Result |
|----------|--------|
| `cantara_songlib_version()` | the version, not to be freed |
| `cantara_song_open_file(path, &error)` | a song |
| `cantara_song_open_text(content, file_name, &error)` | a song; the name tells the format and the fallback title |
| `cantara_song_info(song)` | JSON: `format`, `title`, `tags`, `lyrics`, `error` |
| `cantara_song_slides(song, settings, &error)` | JSON array of `Slide` |
| `cantara_song_render_meta(song, template, &error)` | the rendered [meta template](meta-information.md) |
| `cantara_song_to_classic(song)` | the content of a `.song` file |
| `cantara_song_to_text(song, settings, &error)` | the lyrics as [text or markup](text-export.md) |
| `cantara_song_to_lilypond(song, settings, &error)` | a LilyPond score |
| `cantara_song_to_abc(song, settings, &error)` | [ABC notation](abc-export.md) |
| `cantara_song_to_songbeamer(song, settings, &error)` | the text of a [`.sng` file](songbeamer.md), without the byte order mark SongBeamer wants in front of it |
| `cantara_song_to_yaml(song, &error)` | the content of a `.song.yml` file |
| `cantara_song_to_json(song, &error)` | JSON: the whole `Song`, notes included |
| `cantara_convert_meta_syntax(source)` | a Cantara 2 template as Handlebars |
| `cantara_song_free(song)`, `cantara_string_free(text)` | |

`settings` is a JSON object. Fields that are left out have their default value,
so `{}` stands for the defaults. The slides take the fields of `SlideSettings`:

```json
{
  "title_slide": true,
  "show_spoiler": true,
  "show_meta_information": {"first_slide": true, "last_slide": true},
  "meta_syntax": "{{title}}{{#if author}} ({{author}}){{/if}}",
  "empty_last_slide": false,
  "max_lines": 4
}
```

The exports have settings of their own:

| Export | Fields |
|--------|--------|
| text | `format`: `"plain"`, `"markdown"`, `"telegram"` or `{"custom": "{{title}}"}`; `language` |
| LilyPond | `include_chords`, `paper_size`, `layout_indent`, `staff_size`, `font`: `"default"` or `{"specific": {"family": "Arial"}}` |
| ABC | `unit_note_length`, `include_chords`, `include_all_verses` |
| SongBeamer | `languages`: the codes to interleave, in order; `editor` |

A file that can be read but makes no sense — an empty one, or a `.ccli` file
without any sections — is a song without lyrics, not a failure. The `error` in
its info says what is wrong. It has slides, but exporting it to another format
fails with that error.

## Example

```c
char *error = NULL;
SongDocument *song = cantara_song_open_file("Amazing Grace.song", &error);
if (song == NULL) {
    fprintf(stderr, "%s\n", error);
    cantara_string_free(error);
    return 1;
}

char *info = cantara_song_info(song);
puts(info);

cantara_string_free(info);
cantara_song_free(song);
```

From Rust the same is available as `SongDocument`:

```rust
use cantara_songlib::document::SongDocument;

let song = SongDocument::from_content("#author: Anna\n\nLa la", "My Song.song")?;
assert_eq!(song.title(), "My Song");
assert_eq!(song.render_meta("{{title}} ({{author}})")?, "My Song (Anna)");
# Ok::<(), Box<dyn std::error::Error>>(())
```
