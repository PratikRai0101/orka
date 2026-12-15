//! Kernel identity binds each helper to its parent. macOS verifies supported assistant signatures.
use crate::db::Result;
use serde::{Deserialize, Serialize};
#[cfg(unix)]
use std::{os::fd::AsRawFd, os::unix::net::UnixStream};

#[cfg(target_os = "macos")]
use security_framework::os::macos::code_signing::{
    Flags, GuestAttributes, SecCode, SecRequirement,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ProcessIdentity {
    pid: u32,
    started: u64,
    fraction: u64,
}

impl ProcessIdentity {
    pub(crate) fn read(pid: u32) -> Result<(Self, u32)> {
        #[cfg(target_os = "macos")]
        {
            let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
            let size = std::mem::size_of_val(&info) as i32;
            let read = unsafe {
                libc::proc_pidinfo(
                    pid as i32,
                    libc::PROC_PIDTBSDINFO,
                    0,
                    (&mut info as *mut libc::proc_bsdinfo).cast(),
                    size,
                )
            };
            if pid <= 1
                || read != size
                || info.pbi_pid != pid
                || info.pbi_uid != unsafe { libc::geteuid() }
                || info.pbi_status == 5
            {
                return Err("Connector process is unavailable".into());
            }
            Ok((
                Self {
                    pid,
                    started: info.pbi_start_tvsec,
                    fraction: info.pbi_start_tvusec,
                },
                info.pbi_ppid,
            ))
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::MetadataExt;
            let path = format!("/proc/{pid}/stat");
            let stat =
                std::fs::read_to_string(&path).map_err(|_| "Connector process is unavailable")?;
            let fields = stat
                .rsplit_once(')')
                .ok_or("Invalid connector process")?
                .1
                .split_whitespace()
                .collect::<Vec<_>>();
            if pid <= 1
                || std::fs::metadata(&path).map_err(|e| e.to_string())?.uid()
                    != unsafe { libc::geteuid() }
                || fields.first() == Some(&"Z")
            {
                return Err("Connector process is unavailable".into());
            }
            let parent = fields
                .get(1)
                .and_then(|v| v.parse().ok())
                .ok_or("Invalid connector parent")?;
            let started = fields
                .get(19)
                .and_then(|v| v.parse().ok())
                .ok_or("Invalid connector process start")?;
            Ok((
                Self {
                    pid,
                    started,
                    fraction: 0,
                },
                parent,
            ))
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            Ok((
                Self {
                    pid,
                    started: 0,
                    fraction: 0,
                },
                0,
            ))
        }
    }

    pub(crate) fn alive(&self) -> bool {
        Self::read(self.pid).is_ok_and(|(current, _)| current == *self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[allow(dead_code)]
pub(crate) enum AssistantApp {
    Codex,
    ClaudeCode,
    ClaudeDesktop,
    #[serde(rename = "opencode")]
    OpenCode,
    Antigravity,
}

impl AssistantApp {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::ClaudeCode => "Claude Code",
            Self::ClaudeDesktop => "Claude",
            Self::OpenCode => "OpenCode",
            Self::Antigravity => "Antigravity",
        }
    }

    /// The signing identifiers each assistant starts the connector under, and
    /// its Apple team. Keep alternatives in parentheses: `or` binds looser
    /// than `and`, so a bare alternative would skip the team check.
    #[cfg(target_os = "macos")]
    const SIGNED: [(Self, &'static str, &'static str); 5] = [
        (
            Self::Codex,
            r#"(identifier "codex" or identifier "com.openai.codex")"#,
            "2DC432GLL2",
        ),
        (
            Self::ClaudeCode,
            r#"identifier "com.anthropic.claude-code""#,
            "Q6L2SF6YDW",
        ),
        (
            Self::ClaudeDesktop,
            r#"identifier "com.anthropic.claudefordesktop""#,
            "Q6L2SF6YDW",
        ),
        // The standalone CLI, which also runs as its background service, is signed
        // as "opencode". The desktop app's copy of both is signed as "opencode-cli".
        (
            Self::OpenCode,
            r#"(identifier "opencode" or identifier "opencode-cli")"#,
            "5NZ4Q7NXJ4",
        ),
        // `agy` is signed as "cli". The app starts MCP servers from its bundled
        // language server. Both identifiers are anchored to Google's team.
        (
            Self::Antigravity,
            r#"(identifier "cli" or identifier "language_server" or identifier "com.google.antigravity")"#,
            "EQHXZ8M8AV",
        ),
    ];

    /// Developer ID code from `team` signed under one of `identifiers`.
    #[cfg(target_os = "macos")]
    fn requirement(identifiers: &str, team: &str) -> Option<SecRequirement> {
        format!(
            r#"{identifiers} and anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = "{team}""#
        )
        .parse()
        .ok()
    }

    #[cfg(target_os = "macos")]
    fn verify(process: &ProcessIdentity) -> Option<Self> {
        // Check running code from the kernel, not a path or a client-supplied name.
        let code = running_code(process.pid)?;
        let app = Self::SIGNED
            .into_iter()
            .find_map(|(app, identifiers, team)| {
                let requirement = Self::requirement(identifiers, team)?;
                code.check_validity(Flags::empty(), &requirement).ok()?;
                Some(app)
            })?;
        process.alive().then_some(app)
    }
}

#[cfg(target_os = "macos")]
fn running_code(pid: u32) -> Option<SecCode> {
    let mut attributes = GuestAttributes::new();
    attributes.set_pid(pid as i32);
    SecCode::copy_guest_with_attribues(None, &attributes, Flags::empty()).ok()
}

#[cfg(target_os = "macos")]
fn own_code_requirement() -> Option<SecRequirement> {
    use core_foundation::base::TCFType;
    use std::ptr;

    #[link(name = "Security", kind = "framework")]
    extern "C" {
        // Security also accepts a dynamic SecCodeRef here to obtain its requirement.
        fn SecCodeCopyDesignatedRequirement(
            code: <SecCode as TCFType>::Ref,
            flags: u32,
            requirement: *mut <SecRequirement as TCFType>::Ref,
        ) -> i32;
    }

    let own_code = SecCode::for_self(Flags::empty()).ok()?;
    let mut requirement = ptr::null_mut();
    let result = unsafe {
        SecCodeCopyDesignatedRequirement(own_code.as_concrete_TypeRef(), 0, &mut requirement)
    };
    if result != 0 || requirement.is_null() {
        return None;
    }
    let requirement = unsafe { SecRequirement::wrap_under_create_rule(requirement) };
    // The designated requirement works across slices of a signed universal app.
    // Verify it against the running broker before trusting a helper that matches it.
    own_code.check_validity(Flags::empty(), &requirement).ok()?;
    Some(requirement)
}

#[derive(Clone, Debug)]
pub(crate) struct Peer {
    pub(crate) helper: ProcessIdentity,
    pub(crate) assistant: ProcessIdentity,
}

impl Peer {
    pub(crate) fn verified_app(&self) -> Option<AssistantApp> {
        #[cfg(target_os = "macos")]
        {
            if self.helper != self.assistant {
                // Assistants can launch arbitrary MCP servers. Remember access only
                // for Orka's own running connector binary, even under a trusted host.
                running_code(self.helper.pid)?
                    .check_validity(Flags::empty(), &own_code_requirement()?)
                    .ok()?;
                let app = AssistantApp::verify(&self.assistant)?;
                let (helper, parent) = ProcessIdentity::read(self.helper.pid).ok()?;
                if helper == self.helper && parent == self.assistant.pid {
                    return Some(app);
                }
            }
        }
        None
    }

    #[cfg(unix)]
    pub(crate) fn read(stream: &UnixStream) -> Result<Self> {
        crate::plugin_broker::verify_peer(stream)?;
        #[cfg(target_os = "macos")]
        let pid = {
            let mut pid: libc::pid_t = 0;
            let mut size = std::mem::size_of_val(&pid) as libc::socklen_t;
            if unsafe {
                libc::getsockopt(
                    stream.as_raw_fd(),
                    libc::SOL_LOCAL,
                    libc::LOCAL_PEERPID,
                    (&mut pid as *mut libc::pid_t).cast(),
                    &mut size,
                )
            } != 0
                || pid <= 1
            {
                return Err("Cannot identify connector process".into());
            }
            pid as u32
        };
        #[cfg(target_os = "linux")]
        let pid = {
            let mut credentials: libc::ucred = unsafe { std::mem::zeroed() };
            let mut size = std::mem::size_of_val(&credentials) as libc::socklen_t;
            if unsafe {
                libc::getsockopt(
                    stream.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_PEERCRED,
                    (&mut credentials as *mut libc::ucred).cast(),
                    &mut size,
                )
            } != 0
                || credentials.pid <= 1
            {
                return Err("Cannot identify connector process".into());
            }
            credentials.pid as u32
        };
        let (helper, parent) = ProcessIdentity::read(pid)?;
        // An orphan has no assistant authority to share. It remains its own connection.
        let assistant = ProcessIdentity::read(parent)
            .map(|(identity, _)| identity)
            .unwrap_or_else(|_| helper.clone());
        Ok(Self { helper, assistant })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exited_processes_and_reused_process_ids_are_not_live() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let (identity, parent) = ProcessIdentity::read(child.id()).unwrap();
        assert_eq!(parent, std::process::id());
        assert!(identity.alive());
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            let requirement = own_code_requirement().unwrap();
            assert!(running_code(std::process::id())
                .unwrap()
                .check_validity(Flags::empty(), &requirement)
                .is_ok());
            assert!(running_code(child.id())
                .unwrap()
                .check_validity(Flags::empty(), &requirement)
                .is_err());
        }
        let mut reused = identity.clone();
        reused.started += 1;
        assert!(!reused.alive());
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(!identity.alive());
    }

    #[test]
    fn saved_assistant_names_stay_stable() {
        // Grants are stored by these names; renaming one forgets saved access.
        assert_eq!(
            serde_json::to_value([
                AssistantApp::Codex,
                AssistantApp::ClaudeCode,
                AssistantApp::ClaudeDesktop,
                AssistantApp::OpenCode,
                AssistantApp::Antigravity,
            ])
            .unwrap(),
            serde_json::json!([
                "codex",
                "claude_code",
                "claude_desktop",
                "opencode",
                "antigravity"
            ])
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn unsigned_processes_are_not_verified_assistants() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let (identity, _) = ProcessIdentity::read(child.id()).unwrap();
        assert_eq!(AssistantApp::verify(&identity), None);
        child.kill().unwrap();
        child.wait().unwrap();
    }

    /// A system tool signed on this Mac as `identifier`, without a Developer ID.
    #[cfg(target_os = "macos")]
    fn locally_signed(
        directory: &std::path::Path,
        identifier: &str,
    ) -> security_framework::os::macos::code_signing::SecStaticCode {
        use security_framework::os::macos::code_signing::SecStaticCode;
        let path = directory.join(identifier);
        std::fs::copy("/bin/sleep", &path).unwrap();
        let signed = std::process::Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-", "--identifier", identifier])
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            signed.status.success(),
            "{}",
            String::from_utf8_lossy(&signed.stderr)
        );
        let url = core_foundation::url::CFURL::from_path(&path, false).unwrap();
        SecStaticCode::from_path(&url, Flags::empty()).unwrap()
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn opencode_is_named_by_either_cli_identifier_under_its_team() {
        let (_, identifiers, team) = AssistantApp::SIGNED
            .into_iter()
            .find(|(app, ..)| *app == AssistantApp::OpenCode)
            .unwrap();
        assert_eq!(team, "5NZ4Q7NXJ4");
        let named: SecRequirement = identifiers.parse().unwrap();
        let directory = tempfile::tempdir().unwrap();
        for (identifier, is_named) in [
            ("opencode", true),
            // The CLI inside the desktop app, which also runs as its service.
            ("opencode-cli", true),
            ("opencode-cli-helper", false),
            ("ai.opencode.desktop", false),
        ] {
            assert_eq!(
                locally_signed(directory.path(), identifier)
                    .check_validity(Flags::empty(), &named)
                    .is_ok(),
                is_named,
                "{identifier}"
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_matching_name_without_the_assistants_developer_id_is_never_trusted() {
        let directory = tempfile::tempdir().unwrap();
        for (app, identifiers, team) in AssistantApp::SIGNED {
            let named: SecRequirement = identifiers.parse().unwrap();
            // One that doesn't parse would quietly stop that assistant verifying.
            let trusted =
                AssistantApp::requirement(identifiers, team).unwrap_or_else(|| panic!("{app:?}"));
            // The quoted names. An alternative outside parentheses would be
            // trusted here, because the team check would no longer apply to it.
            for identifier in identifiers.split('"').skip(1).step_by(2) {
                let code = locally_signed(directory.path(), identifier);
                assert!(
                    code.check_validity(Flags::empty(), &named).is_ok(),
                    "{app:?} {identifier}"
                );
                assert!(
                    code.check_validity(Flags::empty(), &trusted).is_err(),
                    "{app:?} {identifier}"
                );
            }
        }
    }

    /// Set ORKA_ASSISTANT_PID and ORKA_ASSISTANT_APP (for example `opencode`)
    /// to check a running assistant on this Mac.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn running_assistant_verifies() {
        let pid = std::env::var("ORKA_ASSISTANT_PID")
            .unwrap()
            .parse()
            .unwrap();
        let (identity, _) = ProcessIdentity::read(pid).unwrap();
        let app = AssistantApp::verify(&identity).expect("assistant signature");
        assert_eq!(
            serde_json::to_value(app).unwrap(),
            std::env::var("ORKA_ASSISTANT_APP").unwrap()
        );
    }
}
