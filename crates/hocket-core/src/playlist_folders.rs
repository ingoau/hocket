//! Playlist folders: a playlist named `Rock/90s/Grunge` is the playlist `Grunge` in the folder
//! `90s` inside the folder `Rock`, when the `library.playlistFolders` setting is on. `\/` is a
//! literal slash in a name rather than a separator. Segments are trimmed of Unicode `White_Space`
//! (what [`str::trim`] strips: U+0009–000D, 0020, 0085, 00A0, 1680, 2000–200A, 2028, 2029, 202F,
//! 205F, 3000) and empty ones dropped, so
//! `Rock / 90s` and `Rock//90s` both mean `Rock` › `90s`; a name with no non-empty segment (`/`)
//! stays whole.
//!
//! The Android (`PlaylistFolders.kt`) and desktop (`playlist-folders.ts`) copies follow these
//! rules exactly; keep the three in step.

/// The path of `name`: its folders, outermost first, then the playlist's own name. Never empty.
pub fn segments(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = name.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'/') => {
                chars.next();
                cur.push('/');
            }
            '/' => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    out.push(cur);
    let out: Vec<String> = out
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if out.is_empty() {
        vec![name.to_string()]
    } else {
        out
    }
}

/// What to call the playlist `name`: its last segment with folders on, the whole name off.
pub fn display_name(name: &str, folders: bool) -> String {
    if folders {
        segments(name).pop().unwrap_or_default()
    } else {
        name.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_on_slashes() {
        assert_eq!(segments("Rock/90s/Grunge"), ["Rock", "90s", "Grunge"]);
        assert_eq!(segments("Plain"), ["Plain"]);
    }

    #[test]
    fn escaped_slash_is_literal() {
        assert_eq!(segments(r"AC\/DC/Best of"), ["AC/DC", "Best of"]);
        assert_eq!(segments(r"Rock/AC\/DC"), ["Rock", "AC/DC"]);
        // A backslash not before a slash is kept.
        assert_eq!(segments(r"a\b/c"), [r"a\b", "c"]);
        assert_eq!(segments(r"a\\/b"), [r"a\/b"]);
    }

    #[test]
    fn trims_and_drops_empty_segments() {
        assert_eq!(segments(" Rock / 90s "), ["Rock", "90s"]);
        assert_eq!(segments("/Rock//90s/"), ["Rock", "90s"]);
        assert_eq!(segments("/"), ["/"]);
        assert_eq!(segments(""), [""]);
        assert_eq!(segments("  "), ["  "]);
        assert_eq!(segments("Rock\u{85}/\u{3000}x"), ["Rock", "x"]);
        assert_eq!(segments("\u{1c}x\u{feff}"), ["\u{1c}x\u{feff}"]);
    }

    #[test]
    fn display_name_follows_the_setting() {
        assert_eq!(display_name("Rock/90s/Grunge", true), "Grunge");
        assert_eq!(display_name("Rock/90s/Grunge", false), "Rock/90s/Grunge");
        assert_eq!(display_name(r"AC\/DC", true), "AC/DC");
        assert_eq!(display_name(r"AC\/DC", false), r"AC\/DC");
    }
}
