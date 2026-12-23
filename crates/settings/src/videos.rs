#![forbid(unsafe_code)]
//! Default output directory below the user's videos folder (REQ-STOR-06).
//!
//! - Windows: the `Videos` known folder, including a relocated one.
//! - Linux: `XDG_VIDEOS_DIR` from the environment, else from
//!   `user-dirs.dirs` (xdg-user-dirs), else `$HOME/Videos`.

use framelet_core::settings::OutputDirectory;
use std::path::PathBuf;

/// Folder created below the videos folder.
const FOLDER: &str = "Framelet";

/// Returns the platform's default output directory, or `None` when no
/// absolute videos folder can be determined. Reads the environment and at
/// most one small file, so call it from a worker thread.
#[must_use]
pub fn default_output_directory() -> Option<OutputDirectory> {
    let path = videos_folder()?.join(FOLDER);
    OutputDirectory::new(path.to_str()?).ok()
}

#[cfg(windows)]
fn videos_folder() -> Option<PathBuf> {
    known_folders::get_known_folder_path(known_folders::KnownFolder::Videos)
}

#[cfg(not(windows))]
fn videos_folder() -> Option<PathBuf> {
    xdg::videos_folder(|name| std::env::var_os(name), xdg::read_small_file)
}

#[cfg(not(windows))]
mod xdg {
    use std::ffi::OsString;
    use std::fs::File;
    use std::io::Read;
    use std::path::{Path, PathBuf};

    /// Real `user-dirs.dirs` files are a few hundred bytes.
    const MAX_BYTES: u64 = 64 * 1024;

    pub fn read_small_file(path: &Path) -> Option<String> {
        if !std::fs::metadata(path).ok()?.is_file() {
            return None;
        }
        let mut text = String::new();
        File::open(path)
            .ok()?
            .take(MAX_BYTES)
            .read_to_string(&mut text)
            .ok()?;
        Some(text)
    }

    pub fn videos_folder(
        variable: impl Fn(&str) -> Option<OsString>,
        read: impl Fn(&Path) -> Option<String>,
    ) -> Option<PathBuf> {
        let absolute = |name: &str| {
            variable(name)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        };
        if let Some(videos) = absolute("XDG_VIDEOS_DIR") {
            return Some(videos);
        }
        let home = absolute("HOME")?;
        let config = absolute("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
        read(&config.join("user-dirs.dirs"))
            .and_then(|text| parse(&text, &home))
            // xdg-user-dirs disables a folder by pointing it at the home.
            .filter(|videos| *videos != home)
            .or_else(|| Some(home.join("Videos")))
    }

    /// Reads `XDG_VIDEOS_DIR="$HOME/..."` or an absolute path. The format is
    /// a shell subset; anything else is ignored, nothing is ever executed.
    fn parse(text: &str, home: &Path) -> Option<PathBuf> {
        let value = text
            .lines()
            .filter_map(|line| line.trim().strip_prefix("XDG_VIDEOS_DIR="))
            .next_back()?
            .trim()
            .strip_prefix('"')?
            .strip_suffix('"')?;
        let mut unescaped = String::with_capacity(value.len());
        let mut characters = value.chars();
        while let Some(character) = characters.next() {
            unescaped.push(match character {
                '\\' => characters.next()?,
                other => other,
            });
        }
        if unescaped == "$HOME" || unescaped == "$HOME/" {
            return Some(home.to_path_buf());
        }
        match unescaped.strip_prefix("$HOME/") {
            Some(relative) => Some(home.join(relative.trim_start_matches('/'))),
            None => Some(PathBuf::from(unescaped)).filter(|path| path.is_absolute()),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn resolve(variables: &[(&str, &str)], file: Option<&str>) -> Option<PathBuf> {
            videos_folder(
                |name| {
                    variables
                        .iter()
                        .find(|(key, _)| *key == name)
                        .map(|(_, value)| OsString::from(value))
                },
                |path| {
                    assert!(path.ends_with("user-dirs.dirs"));
                    file.map(str::to_owned)
                },
            )
        }

        const HOME: (&str, &str) = ("HOME", "/home/user");

        #[test]
        fn environment_wins_over_the_file() {
            let variables = [HOME, ("XDG_VIDEOS_DIR", "/data/films")];
            let file = Some("XDG_VIDEOS_DIR=\"$HOME/Other\"");
            assert_eq!(resolve(&variables, file), Some("/data/films".into()));
        }

        #[test]
        fn localized_folder_comes_from_user_dirs() {
            let file = "# comment\nXDG_MUSIC_DIR=\"$HOME/Musik\"\n XDG_VIDEOS_DIR=\"$HOME/Meine \\\"Videos\\\"\" \n";
            assert_eq!(
                resolve(&[HOME], Some(file)),
                Some("/home/user/Meine \"Videos\"".into())
            );
            assert_eq!(
                resolve(&[HOME], Some("XDG_VIDEOS_DIR=\"/mnt/videos\"")),
                Some("/mnt/videos".into())
            );
        }

        #[test]
        fn unusable_entries_fall_back_to_videos_in_home() {
            for file in [
                None,
                Some(""),
                Some("XDG_VIDEOS_DIR=\"$HOME\""),
                Some("XDG_VIDEOS_DIR=\"$HOME/\""),
                Some("XDG_VIDEOS_DIR=\"relative\""),
                Some("XDG_VIDEOS_DIR=$HOME/unquoted"),
                Some("XDG_VIDEOS_DIR=\"$OTHER/x\""),
                Some("#XDG_VIDEOS_DIR=\"/commented\""),
            ] {
                assert_eq!(
                    resolve(&[HOME, ("XDG_VIDEOS_DIR", "relative")], file),
                    Some("/home/user/Videos".into()),
                    "{file:?}"
                );
            }
        }

        #[test]
        fn no_home_means_no_default() {
            assert_eq!(resolve(&[], None), None);
            assert_eq!(resolve(&[("HOME", "relative")], None), None);
        }
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    #[test]
    fn known_videos_folder_is_the_default() {
        let directory = super::default_output_directory().expect("Windows has a videos folder");
        let path = directory.as_path();
        assert!(path.is_absolute());
        assert!(path.ends_with("Framelet"));
        assert_eq!(path.parent(), super::videos_folder().as_deref());
    }
}
