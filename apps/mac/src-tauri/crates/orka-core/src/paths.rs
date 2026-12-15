//! Portable path checks used before either host installs synced files.

use std::{
    fmt,
    path::{Component, Path, PathBuf},
};

#[derive(Debug, PartialEq, Eq)]
pub enum RelativePathError {
    Unsafe,
    InvalidEncoding,
    WindowsName(String),
}

impl fmt::Display for RelativePathError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::Unsafe => "Unsafe relative path",
            Self::InvalidEncoding => "Unsupported file name encoding",
            Self::WindowsName(_) => "Unsupported Windows file name",
        })
    }
}

impl std::error::Error for RelativePathError {}

pub fn is_env_path(raw: &str) -> bool {
    raw.split(['/', '\\']).any(|part| {
        let name = part.to_ascii_lowercase();
        name == ".env" || name.starts_with(".env.") || name.ends_with(".env")
    })
}

// Operating systems leave their own files in the folders people browse:
// macOS's Finder and Spotlight, Windows's Explorer and KDE's Dolphin. They are
// no part of a skill, whatever their size or executable bit, so the app and
// thencee skip them when they read, compare, install or pull one.
//
// Keep these names in sync with osMetadataFolders, osMetadataFiles and
// osMetadataPrefix in internal/server/os_metadata.go in quaylabshq/orka-api,
// where the service leaves them out of merges and served skills. A test on
// each side pins its list to the same table.

/// Folders whose whole contents are metadata.
pub const OS_METADATA_FOLDERS: [&str; 4] =
    ["__MACOSX", ".Spotlight-V100", ".Trashes", ".fseventsd"];
/// Metadata files, by their exact name. `Icon\r` holds a folder's custom icon
/// on macOS.
pub const OS_METADATA_FILES: [&str; 6] = [
    ".DS_Store",
    "Icon\r",
    "Thumbs.db",
    "ehthumbs.db",
    "desktop.ini",
    ".directory",
];
/// The start of each of macOS's AppleDouble file names, which hold another
/// file's metadata on volumes without extended attributes.
pub const OS_METADATA_PREFIX: &str = "._";

/// Whether a skill file, by its path in the skill with `/` between names, is
/// operating-system metadata: a metadata file, or any file in a metadata
/// folder. Names match in exact case.
pub fn is_os_metadata(path: &str) -> bool {
    os_metadata(path.rsplit('/'))
}

/// [`is_os_metadata`] for a file's path relative to its skill folder on disk,
/// whatever its names' encoding.
pub fn is_os_metadata_path(relative: &Path) -> bool {
    os_metadata(relative.iter().rev().map(|name| name.to_string_lossy()))
}

/// Whether the names of a file's path, from its own name back to the top
/// folder, name operating-system metadata.
fn os_metadata(mut names: impl Iterator<Item = impl AsRef<str>>) -> bool {
    names.next().is_some_and(|name| {
        let name = name.as_ref();
        OS_METADATA_FILES.contains(&name) || name.starts_with(OS_METADATA_PREFIX)
    }) || names.any(|folder| OS_METADATA_FOLDERS.contains(&folder.as_ref()))
}

pub fn safe_relative(raw: &str) -> Result<PathBuf, RelativePathError> {
    let path = Path::new(raw);
    if raw.is_empty()
        || raw.contains('\\')
        || raw.chars().any(char::is_control)
        || path.is_absolute()
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(RelativePathError::Unsafe);
    }
    #[cfg(windows)]
    validate_windows_name(raw)?;
    Ok(path.into())
}

pub fn portable_relative(path: &Path) -> Result<String, RelativePathError> {
    let mut names = Vec::new();
    for component in path.components() {
        let Component::Normal(name) = component else {
            return Err(RelativePathError::Unsafe);
        };
        names.push(name.to_str().ok_or(RelativePathError::InvalidEncoding)?);
    }
    let relative = names.join("/");
    safe_relative(&relative)?;
    Ok(relative)
}

pub fn validate_windows_name(relative: &str) -> Result<(), RelativePathError> {
    for part in relative.split('/') {
        let stem = part
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end_matches(' ');
        let stem = stem.to_ascii_uppercase();
        let numbered_device = stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|suffix| {
                matches!(
                    suffix,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            });
        if part.is_empty()
            || part.ends_with(['.', ' '])
            || part.chars().any(|ch| {
                ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '\\' | '|' | '?' | '*')
            })
            || matches!(
                stem.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            )
            || numbered_device
        {
            return Err(RelativePathError::WindowsName(relative.to_owned()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_paths_preserve_names_and_reject_hidden_escapes() {
        assert_eq!(
            portable_relative(&Path::new("docs").join("Release notes.md")).unwrap(),
            "docs/Release notes.md"
        );
        for path in ["", "../skill", "/tmp/skill", "skill\\file", "skill/../file"] {
            assert_eq!(safe_relative(path), Err(RelativePathError::Unsafe));
        }
        for path in ["AUX.md", "dir/COM¹.log", "dir/name."] {
            assert!(matches!(
                validate_windows_name(path),
                Err(RelativePathError::WindowsName(_))
            ));
        }
    }

    /// The service leaves out the same names: TestOSMetadataNames in
    /// internal/server/os_metadata_test.go in quaylabshq/orka-api pins its
    /// list to this table. Change both together.
    #[test]
    fn os_metadata_names_match_the_api() {
        assert_eq!(
            OS_METADATA_FOLDERS,
            ["__MACOSX", ".Spotlight-V100", ".Trashes", ".fseventsd"]
        );
        assert_eq!(
            OS_METADATA_FILES,
            [
                ".DS_Store",
                "Icon\r",
                "Thumbs.db",
                "ehthumbs.db",
                "desktop.ini",
                ".directory"
            ]
        );
        assert_eq!(OS_METADATA_PREFIX, "._");
    }

    /// A file is metadata by its own name or by a folder it is in, in exact
    /// case, as the service's TestOSMetadataPaths has it.
    #[test]
    fn os_metadata_matches_names_and_folders() {
        for path in [
            ".DS_Store",
            "references/deep/.DS_Store",
            "scripts/.DS_Store",
            "Icon\r",
            "assets/Icon\r",
            "Thumbs.db",
            "assets/ehthumbs.db",
            "desktop.ini",
            ".directory",
            "._SKILL.md",
            "scripts/._run.sh",
            "__MACOSX/SKILL.md",
            "__MACOSX/._SKILL.md",
            "assets/__MACOSX/logo.png",
            ".Spotlight-V100/Store-V2/index",
            ".Trashes/501/old.md",
            ".fseventsd/0001",
        ] {
            assert!(is_os_metadata(path), "{path:?}");
            assert!(is_os_metadata_path(Path::new(path)), "{path:?}");
        }
        for path in [
            "SKILL.md",
            ".ds_store",
            ".DS_STORE",
            "notes.DS_Store",
            ".DS_Store.md",
            "Icon",
            "Icon\r.md",
            "thumbs.db",
            "Desktop.ini",
            ".directory.md",
            "_run.sh",
            "a._b",
            ".DS_Store/notes.md",
            "._assets/logo.png",
            "__MACOSX",
            "__macosx/SKILL.md",
            ".Trashes",
            "notes/.fseventsd",
        ] {
            assert!(!is_os_metadata(path), "{path:?}");
            assert!(!is_os_metadata_path(Path::new(path)), "{path:?}");
        }
    }
}
