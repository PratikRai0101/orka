//! The native file layout used by both desktop and app-less session copies.

use std::path::{Path, PathBuf};

pub fn claude_directory(home: &Path, root: &Path) -> PathBuf {
    let name = root
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>();
    home.join("projects").join(name)
}

pub fn codex_directory(home: &Path, date: &str) -> Option<PathBuf> {
    let yyyy = date.get(..4)?;
    let mm = date.get(5..7)?;
    let dd = date.get(8..10)?;
    if ![yyyy, mm, dd]
        .iter()
        .all(|part| part.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    Some(home.join("sessions").join(yyyy).join(mm).join(dd))
}
