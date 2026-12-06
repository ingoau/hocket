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

/// The name for a path ([`segments`]' inverse): segments joined by `/`, a slash within one
/// escaped as `\/`. Segments are trimmed and empty ones dropped, as [`segments`] would. A
/// backslash ending a segment would escape the separator after it, so it is dropped.
pub fn join(path: &[String]) -> String {
    path.iter()
        .map(|s| s.trim().trim_end_matches('\\').trim_end())
        .filter(|s| !s.is_empty())
        .map(|s| s.replace('/', "\\/"))
        .collect::<Vec<_>>()
        .join("/")
}

/// `name` with its folders swapped by `edit` (given the folder path, it returns the new one),
/// keeping the playlist's own name. `None` when the name has no folders `edit` touches.
pub fn with_folders(
    name: &str,
    edit: impl FnOnce(&[String]) -> Option<Vec<String>>,
) -> Option<String> {
    let mut path = segments(name);
    let leaf = path.pop()?;
    let mut folders = edit(&path)?;
    folders.push(leaf);
    Some(join(&folders))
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
    fn join_is_the_inverse_of_segments() {
        let p = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(join(&p(&["Rock", "90s", "Grunge"])), "Rock/90s/Grunge");
        assert_eq!(join(&p(&["AC/DC", "Best of"])), r"AC\/DC/Best of");
        assert_eq!(join(&p(&[" Rock ", "", "x"])), "Rock/x");
        assert_eq!(join(&p(&[r"Back\", "Grunge"])), "Back/Grunge");
        for name in ["Rock/90s/Grunge", r"AC\/DC/Best of", "Plain"] {
            assert_eq!(segments(&join(&segments(name))), segments(name));
        }
    }

    #[test]
    fn with_folders_keeps_the_playlist_name() {
        let to = |f: &[&str]| Some(f.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(
            with_folders("Rock/Grunge", |_| to(&["Jazz"])).unwrap(),
            "Jazz/Grunge"
        );
        assert_eq!(
            with_folders("Grunge", |_| to(&["A", "B"])).unwrap(),
            "A/B/Grunge"
        );
        assert_eq!(
            with_folders(r"Rock/AC\/DC", |_| to(&[])).unwrap(),
            r"AC\/DC"
        );
        assert_eq!(with_folders("Rock/x", |_| None), None);
    }

    #[test]
    fn display_name_follows_the_setting() {
        assert_eq!(display_name("Rock/90s/Grunge", true), "Grunge");
        assert_eq!(display_name("Rock/90s/Grunge", false), "Rock/90s/Grunge");
        assert_eq!(display_name(r"AC\/DC", true), "AC/DC");
        assert_eq!(display_name(r"AC\/DC", false), r"AC\/DC");
    }
}
