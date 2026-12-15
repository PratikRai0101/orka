use std::fmt;

/// What went wrong, as far as a script is concerned. Each kind has a stable exit code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Failed,
    Usage,
    SignIn,
    Desktop,
    SignInMismatch,
    DesktopMismatch,
    DesktopSignIn,
    DesktopUpdate,
    DesktopBusy,
    /// Background sync stopped because another thencee was pinned, so the
    /// scheduler starts it again on that one.
    Updated,
}

impl Kind {
    pub fn exit_code(self) -> i32 {
        match self {
            Kind::Failed | Kind::SignInMismatch => 1,
            Kind::Usage => 2,
            Kind::SignIn => 3,
            Kind::Desktop | Kind::DesktopMismatch | Kind::DesktopSignIn => 4,
            Kind::DesktopUpdate => 5,
            Kind::DesktopBusy => 6,
            Kind::Updated => 7,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Kind::Failed => "failed",
            Kind::Usage => "usage",
            Kind::SignIn => "sign_in_required",
            Kind::Desktop => "desktop_owns_sync",
            Kind::SignInMismatch | Kind::DesktopMismatch => "sign_in_mismatch",
            Kind::DesktopSignIn => "desktop_not_signed_in",
            Kind::DesktopUpdate => "update_in_progress",
            Kind::DesktopBusy => "busy",
            Kind::Updated => "updated",
        }
    }
}

#[derive(Debug)]
pub struct Error {
    pub kind: Kind,
    pub message: String,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn failed(message: impl Into<String>) -> Self {
        Self {
            kind: Kind::Failed,
            message: message.into(),
        }
    }

    pub fn usage(message: impl Into<String>) -> Self {
        Self {
            kind: Kind::Usage,
            message: message.into(),
        }
    }

    pub fn sign_in(message: impl Into<String>) -> Self {
        Self {
            kind: Kind::SignIn,
            message: message.into(),
        }
    }

    pub fn desktop(message: impl Into<String>) -> Self {
        Self {
            kind: Kind::Desktop,
            message: message.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<String> for Error {
    fn from(message: String) -> Self {
        Self::failed(message)
    }
}

impl From<&str> for Error {
    fn from(message: &str) -> Self {
        Self::failed(message)
    }
}

/// Whether `text` may hold a secret, which no error repeats: a link, whose
/// token may be its access; anything that names a thencee credential or
/// variable, as `THENCEE_TOKEN=<credential>` does; or a token, which is a
/// run of at least 32 letters, digits, dashes or underscores anywhere in the
/// text, as in a link without its `https://` or a token before a comma. A
/// run that is an ID (a UUID) is none, since IDs are no secret.
pub fn may_hold_secret(text: &str) -> bool {
    text.contains("://")
        || text.to_ascii_lowercase().contains("thencee_")
        || text
            .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_')))
            .any(|run| run.len() >= 32 && !is_id(run))
}

/// Whether `run` is a UUID in its usual form, as project and session IDs are.
fn is_id(run: &str) -> bool {
    run.len() == 36 && uuid::Uuid::try_parse(run).is_ok()
}

#[cfg(test)]
mod tests {
    use super::may_hold_secret;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn secrets_are_told_by_links_long_runs_and_thencee_names() {
        // A run of 32 letters, digits, dashes or underscores may be a token.
        assert!(!may_hold_secret(&"a".repeat(31)));
        assert!(may_hold_secret(&"a".repeat(32)));
        // Wherever it is in the text.
        for text in [
            format!("orka.example.com/join/{TOKEN}"),
            format!("{TOKEN}."),
            format!("{TOKEN},"),
            format!("-{TOKEN}"),
            format!("--{TOKEN}"),
            format!("key={}", "a".repeat(32)),
            format!("{} words", "a".repeat(32)),
        ] {
            assert!(may_hold_secret(&text), "{text}");
        }
        // A link, however short, and anything that names a thencee credential
        // or variable.
        for text in [
            "https://a.b/c",
            "thencee_x",
            "THENCEE_TOKEN=x",
            "Thencee_cli_",
        ] {
            assert!(may_hold_secret(text), "{text}");
        }
        // An ID is no secret, but a run as long that isn't one may be.
        assert!(!may_hold_secret("6f1c2b8e-1d2a-4c3b-9e8f-0a1b2c3d4e5f"));
        assert!(!may_hold_secret("6F1C2B8E-1D2A-4C3B-9E8F-0A1B2C3D4E5F"));
        assert!(may_hold_secret("6f1c2b8e1d2a4c3b9e8f0a1b2c3d4e5f"));
        assert!(may_hold_secret(&"a".repeat(36)));
        assert!(may_hold_secret("6f1c2b8e-1d2a-4c3b-9e8f-0a1b2c3d4e5f0"));
        // Words people type are shown.
        for text in [
            "status",
            "--porject",
            "-x",
            "docs/notes.md",
            "api.tryorka.ai",
            "thencee",
            "my-project-name",
        ] {
            assert!(!may_hold_secret(text), "{text}");
        }
    }
}
