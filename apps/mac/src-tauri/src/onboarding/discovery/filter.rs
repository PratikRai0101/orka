use std::path::Path;

const NOISE_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    "vendor",
    ".venv",
    "__pycache__",
    ".gradle",
    ".turbo",
    ".parcel-cache",
    "DerivedData",
    "Pods",
];

const TOOL_INTERNAL_ROOTS: &[&str] = &[
    ".claude",
    ".codex",
    ".pi",
    ".opencode",
    ".local/share/opencode",
    ".gemini",
    ".cache",
    ".npm",
    ".cargo",
    ".t3/caches",
    ".t3/userdata",
    ".t3/logs",
    ".t3/tmp",
];

pub(super) fn is_downloads_path(path: &Path, home: &Path) -> bool {
    let downloads = home.join("Downloads");
    path == downloads || path.starts_with(&downloads)
}

pub(super) fn is_t3_owned_path(path: &Path, home: &Path) -> bool {
    let t3 = home.join(".t3");
    path == t3 || path.starts_with(&t3)
}

pub(super) fn is_tool_internal_path(path: &Path, home: &Path) -> bool {
    TOOL_INTERNAL_ROOTS.iter().any(|root| {
        let root = home.join(root);
        path == root || path.starts_with(&root)
    })
}

pub(super) fn is_temp_outside_home(path: &Path, home: &Path) -> bool {
    if path.starts_with(home) {
        return false;
    }
    path.starts_with("/tmp")
        || path.starts_with("/private/tmp")
        || path.starts_with("/private/var/folders")
        || path.starts_with("/var/folders")
        || path.starts_with("/private")
}

/// Non-T3 scratch locations where a Codex chat can be reassigned to a real project root.
pub(super) fn is_reassignable_scratch_path(path: &Path, home: &Path) -> bool {
    if is_t3_owned_path(path, home) {
        return false;
    }
    let codex_docs = home.join("Documents/Codex");
    path == home
        || is_temp_outside_home(path, home)
        || is_downloads_path(path, home)
        || path == codex_docs
        || path.starts_with(&codex_docs)
}

pub(super) fn has_noise_component(path: &Path, home: &Path) -> bool {
    let inspected = path.strip_prefix(home).unwrap_or(path);
    inspected.components().any(|component| {
        component
            .as_os_str()
            .to_str()
            .is_some_and(|name| NOISE_DIRS.contains(&name))
    })
}

pub(super) fn usable_root(path: &Path, home: &Path) -> bool {
    path.is_dir()
        && path != Path::new("/")
        && path != home
        && crate::sources::too_broad(path, Some(home)).is_none()
        && !is_temp_outside_home(path, home)
        && !is_tool_internal_path(path, home)
        && !has_noise_component(path, home)
}
