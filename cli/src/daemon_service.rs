//! Register one user job with the operating system. The job runs one bounded
//! sync pass. The system scheduler waits before it tries again.
//!
//! A pass that stops because another thencee was pinned exits with
//! `Kind::Updated`'s code. launchd, the systemd timer and Task Scheduler
//! start the job on their interval whatever its code was, so the next pass
//! runs the new copy. systemd counts that code as success, so the stop
//! doesn't leave the unit failed. It refuses `RestartForceExitStatus=` for
//! a oneshot service, so it can't restart the service on that code.

use crate::error::{Error, Kind, Result};
use crate::paths;
use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const MARKER: &str = "Managed by thencee daemon";
const LABEL: &str = "ai.tryorka.thencee.sync";
const SERVICE: &str = "thencee-sync.service";
const TIMER: &str = "thencee-sync.timer";
const TASK: &str = r"\Orka Thencee Sync";
const INTERVAL_SECONDS: u64 = 300;

pub enum Scheduler {
    Launchd {
        domain: String,
        plist: PathBuf,
    },
    Systemd {
        directory: PathBuf,
    },
    Windows,
    /// Debug builds with a test home write the job's program to a file there
    /// and leave the system's service manager alone.
    #[cfg(any(debug_assertions, test))]
    Recorded {
        file: PathBuf,
    },
}

impl Scheduler {
    pub fn user() -> Result<Self> {
        #[cfg(any(debug_assertions, test))]
        if let Some(home) = paths::test_home() {
            return Ok(Self::Recorded {
                file: home.join("scheduled-job"),
            });
        }
        match std::env::consts::OS {
            "macos" => Ok(Self::Launchd {
                domain: format!("gui/{}", unix_user()?),
                plist: paths::home()?.join(format!("Library/LaunchAgents/{LABEL}.plist")),
            }),
            "linux" => Ok(Self::Systemd {
                directory: dirs::config_dir()
                    .filter(|path| path.is_absolute())
                    .ok_or("Can't find your user configuration folder.")?
                    .join("systemd/user"),
            }),
            "windows" => Ok(Self::Windows),
            _ => Err(Error::failed(
                "Background sync is unavailable on this platform.",
            )),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::Launchd { .. } => "launchd",
            Self::Systemd { .. } => "systemd",
            Self::Windows => "Task Scheduler",
            #[cfg(any(debug_assertions, test))]
            Self::Recorded { .. } => "recorded",
        }
    }

    pub fn registered(&self) -> Result<bool> {
        let result = match self {
            Self::Launchd { domain, .. } => launchctl(["print", &format!("{domain}/{LABEL}")]),
            Self::Systemd { .. } => systemctl(["is-enabled", TIMER]),
            Self::Windows => windows_tool("schtasks", ["/Query", "/TN", TASK]),
            #[cfg(any(debug_assertions, test))]
            Self::Recorded { file } => return Ok(file.is_file()),
        }?;
        Ok(result.status.success())
    }

    /// Whether the job is set up and still on. launchd loads a job from its
    /// file at each login, so a job counts while its file is there, loaded
    /// or not: after a `launchctl bootout`, outside the login session, or
    /// after a change that failed to load it. Elsewhere a job the user
    /// removed isn't registered, and systemd counts a disabled timer as
    /// unregistered. launchd and Task Scheduler each note a job they turned
    /// off.
    pub fn active(&self) -> Result<bool> {
        match self {
            Self::Launchd { domain, plist } => {
                if !managed_file(plist)? {
                    return Ok(false);
                }
                let listing = launchctl(["print-disabled", domain.as_str()])?;
                Ok(!launch_disabled(&String::from_utf8_lossy(&listing.stdout)))
            }
            Self::Windows => {
                if !self.registered()? {
                    return Ok(false);
                }
                let task = windows_tool("schtasks", ["/Query", "/TN", TASK, "/XML"])?;
                Ok(task.status.success()
                    && !task_text(&task.stdout).contains("<Enabled>false</Enabled>"))
            }
            _ => self.registered(),
        }
    }

    pub fn install(&self, binary: &Path) -> Result<()> {
        let binary = configured_path(binary)?;
        match self {
            #[cfg(any(debug_assertions, test))]
            Self::Recorded { file } => {
                // Tests kill a change of the job here, where they can't time
                // a kill: reading the named pipe in `THENCEE_TEST_HOLD_JOB`
                // waits until they write to it, or for good.
                if let Some(hold) = std::env::var_os("THENCEE_TEST_HOLD_JOB") {
                    let _ = fs::read(hold);
                }
                paths::write_private(file, format!("{binary}\n").as_bytes())?;
                // With `THENCEE_TEST_JOB_ERROR` set, the job changes and then
                // the change fails, as launchd's does when it wrote the
                // agent's file and can't load it.
                if std::env::var_os("THENCEE_TEST_JOB_ERROR").is_some() {
                    return Err(Error::failed(format!(
                        "The {} user service manager didn't accept the operation.",
                        self.name()
                    )));
                }
                Ok(())
            }
            Self::Launchd { domain, plist } => {
                if self.registered()? {
                    if !managed_file(plist)? {
                        return Err(Error::failed(
                            "A different launch agent already uses thencee's label.",
                        ));
                    }
                    checked(self, launchctl(["bootout", &format!("{domain}/{LABEL}")]))?;
                }
                write_registration(plist, &launch_agent(binary))?;
                checked(
                    self,
                    launchctl([OsString::from("bootstrap"), domain.into(), plist.into()]),
                )
            }
            Self::Systemd { directory } => {
                let service_path = directory.join(SERVICE);
                let timer_path = directory.join(TIMER);
                managed_file(&service_path)?;
                managed_file(&timer_path)?;
                let (service, timer) = systemd_units(binary);
                write_registration(&service_path, &service)?;
                write_registration(&timer_path, &timer)?;
                checked(self, systemctl(["daemon-reload"]))?;
                checked(self, systemctl(["enable", "--now", TIMER]))
            }
            Self::Windows => {
                if self.registered()? {
                    let task = windows_tool("schtasks", ["/Query", "/TN", TASK, "/XML"])?;
                    if !task.status.success() || !task_description(&task.stdout) {
                        return Err(Error::failed(
                            "A different scheduled task already uses thencee's name.",
                        ));
                    }
                }
                let user = windows_user()?;
                let mut file = tempfile::NamedTempFile::new_in(paths::state_root()?)
                    .map_err(|e| error("stage the scheduled task", e))?;
                use io::Write;
                let start = (chrono::Utc::now() + chrono::Duration::seconds(30))
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
                let document = windows_task(binary, &user, &start);
                // Task Scheduler accepts a UTF-16 file with its BOM.
                file.write_all(&[0xff, 0xfe])
                    .and_then(|_| {
                        document
                            .encode_utf16()
                            .try_for_each(|c| file.write_all(&c.to_le_bytes()))
                    })
                    .map_err(|e| error("write the scheduled task", e))?;
                checked(
                    self,
                    windows_tool(
                        "schtasks",
                        [
                            OsString::from("/Create"),
                            "/TN".into(),
                            TASK.into(),
                            "/XML".into(),
                            file.path().into(),
                            "/F".into(),
                        ],
                    ),
                )
            }
        }
    }

    pub fn uninstall(&self) -> Result<()> {
        match self {
            #[cfg(any(debug_assertions, test))]
            Self::Recorded { file } => paths::remove_file(file)?,
            Self::Launchd { domain, plist } => {
                if managed_file(plist)? {
                    if self.registered()? {
                        checked(self, launchctl(["bootout", &format!("{domain}/{LABEL}")]))?;
                    }
                    paths::remove_file(plist)?;
                }
            }
            Self::Systemd { directory } => {
                let service_path = directory.join(SERVICE);
                let timer_path = directory.join(TIMER);
                let timer = managed_file(&timer_path)?;
                let service = managed_file(&service_path)?;
                if timer && self.registered()? {
                    checked(self, systemctl(["disable", "--now", TIMER]))?;
                }
                if service {
                    checked(self, systemctl(["stop", SERVICE]))?;
                    paths::remove_file(&service_path)?;
                }
                if timer {
                    paths::remove_file(&timer_path)?;
                }
                if timer || service {
                    checked(self, systemctl(["daemon-reload"]))?;
                }
            }
            Self::Windows => {
                if self.registered()? {
                    let task = windows_tool("schtasks", ["/Query", "/TN", TASK, "/XML"])?;
                    if !task.status.success() || !task_description(&task.stdout) {
                        return Err(Error::failed(
                            "A different scheduled task uses thencee's name.",
                        ));
                    }
                    let _ = windows_tool("schtasks", ["/End", "/TN", TASK]);
                    checked(
                        self,
                        windows_tool("schtasks", ["/Delete", "/TN", TASK, "/F"]),
                    )?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(unix)]
fn unix_user() -> Result<u32> {
    Ok(unsafe { libc::geteuid() })
}

#[cfg(not(unix))]
fn unix_user() -> Result<u32> {
    Err(Error::failed("No Unix user on this platform."))
}

fn configured_path(binary: &Path) -> Result<&str> {
    binary
        .to_str()
        .filter(|value| binary.is_absolute() && !value.chars().any(char::is_control))
        .ok_or_else(|| Error::failed("Background sync needs a valid absolute path to thencee."))
}

fn escape_xml(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn launch_agent(binary: &str) -> String {
    let binary = escape_xml(binary);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<!-- {MARKER} -->
<plist version="1.0">
<dict>
    <key>Label</key><string>{LABEL}</string>
    <key>ProgramArguments</key>
    <array><string>{binary}</string><string>daemon</string><string>run</string></array>
    <key>RunAtLoad</key><true/>
    <key>StartInterval</key><integer>{INTERVAL_SECONDS}</integer>
</dict>
</plist>
"#
    )
}

fn systemd_units(binary: &str) -> (String, String) {
    let binary = binary
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    let updated = Kind::Updated.exit_code();
    let service = format!(
        "# {MARKER}\n[Unit]\nDescription=Refresh thencee linked checkouts\n\
         [Service]\nType=oneshot\nExecStart=:\"{binary}\" daemon run\n\
         UnsetEnvironment=THENCEE_TOKEN THENCEE_SERVER\nTimeoutStartSec=20min\n\
         # A pass that stopped for an updated thencee didn't fail: the timer\n\
         # starts the next one on the new copy.\n\
         SuccessExitStatus={updated}\n"
    );
    let timer = format!(
        "# {MARKER}\n[Unit]\nDescription=Refresh thencee linked checkouts periodically\n\
         [Timer]\nOnStartupSec=1min\nOnUnitInactiveSec={INTERVAL_SECONDS}s\nUnit={SERVICE}\n\
         [Install]\nWantedBy=timers.target\n"
    );
    (service, timer)
}

fn windows_task(binary: &str, user: &str, start: &str) -> String {
    let binary = escape_xml(binary);
    let minutes = INTERVAL_SECONDS / 60;
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
 <RegistrationInfo><Description>{MARKER}</Description></RegistrationInfo>
 <Triggers><TimeTrigger><Repetition><Interval>PT{minutes}M</Interval></Repetition><StartBoundary>{start}</StartBoundary><Enabled>true</Enabled></TimeTrigger></Triggers>
 <Principals><Principal id="Owner"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
 <Settings>
  <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
  <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
  <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
  <StartWhenAvailable>true</StartWhenAvailable>
  <ExecutionTimeLimit>PT20M</ExecutionTimeLimit>
 </Settings>
 <Actions Context="Owner"><Exec><Command>{binary}</Command><Arguments>daemon run</Arguments></Exec></Actions>
</Task>
"#
    )
}

fn windows_user() -> Result<String> {
    let result = windows_tool("whoami", ["/User", "/FO", "CSV", "/NH"])?;
    let user = String::from_utf8_lossy(&result.stdout);
    let sid = user
        .trim()
        .rsplit_once("\",\"")
        .map(|(_, sid)| sid.trim_end_matches('"'));
    sid.filter(|sid| {
        result.status.success()
            && sid.starts_with("S-1-")
            && sid[2..]
                .split('-')
                .all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit()))
    })
    .map(str::to_owned)
    .ok_or_else(|| Error::failed("Can't identify the Windows user for the scheduled task."))
}

fn task_description(bytes: &[u8]) -> bool {
    task_text(bytes).contains(&format!("<Description>{MARKER}</Description>"))
}

/// A task definition as `schtasks /Query /XML` prints it, in UTF-16 or not.
fn task_text(bytes: &[u8]) -> String {
    let utf16 = bytes
        .strip_prefix(&[0xff, 0xfe])
        .or_else(|| bytes.get(1).is_some_and(|byte| *byte == 0).then_some(bytes));
    match utf16 {
        Some(bytes) => String::from_utf16_lossy(
            &bytes
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes)
                .collect::<Vec<_>>(),
        ),
        None => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// Whether `launchctl print-disabled` lists the job as turned off: as
/// `disabled`, or `true` before macOS 13.
fn launch_disabled(listing: &str) -> bool {
    listing.lines().any(|line| {
        line.trim()
            .strip_prefix(&format!("\"{LABEL}\" =>"))
            .is_some_and(|state| matches!(state.trim(), "disabled" | "true"))
    })
}

fn managed_file(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(info) if info.is_file() && info.len() < 64 * 1024 => {
            if fs::read_to_string(path).is_ok_and(|contents| contents.contains(MARKER)) {
                Ok(true)
            } else {
                Err(Error::failed(format!(
                    "A different service file exists at {}.",
                    paths::display(path)
                )))
            }
        }
        Ok(_) => Err(Error::failed(format!(
            "Can't use {} as a thencee service file.",
            paths::display(path)
        ))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(error("read the service file", e)),
    }
}

fn write_registration(path: &Path, text: &str) -> Result<()> {
    use io::Write;
    let replace = managed_file(path)?;
    let directory = path.parent().ok_or("Missing service folder.")?;
    fs::create_dir_all(directory).map_err(|e| error("create the user service folder", e))?;
    let mut staged = tempfile::NamedTempFile::new_in(directory)
        .map_err(|e| error("stage the service file", e))?;
    staged
        .write_all(text.as_bytes())
        .and_then(|_| staged.as_file().sync_all())
        .map_err(|e| error("write the service file", e))?;
    let installed = if replace {
        staged.persist(path)
    } else {
        staged.persist_noclobber(path)
    };
    installed
        .map(drop)
        .map_err(|e| error("install the service file", e.error))
}

fn launchctl<S: AsRef<std::ffi::OsStr>, const N: usize>(args: [S; N]) -> Result<Output> {
    run_tool(Path::new("/bin/launchctl"), args)
}

fn systemctl<const N: usize>(args: [&str; N]) -> Result<Output> {
    let executable = ["/usr/bin/systemctl", "/bin/systemctl"]
        .into_iter()
        .map(Path::new)
        .find(|path| path.is_file())
        .ok_or("Background sync on Linux needs the systemd user service manager.")?;
    run_tool(executable, std::iter::once("--user").chain(args))
}

fn windows_tool<S: AsRef<std::ffi::OsStr>, const N: usize>(
    tool: &str,
    args: [S; N],
) -> Result<Output> {
    let root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or("Can't locate Windows system tools.")?;
    run_tool(&root.join("System32").join(format!("{tool}.exe")), args)
}

fn run_tool(
    program: &Path,
    args: impl IntoIterator<Item = impl AsRef<std::ffi::OsStr>>,
) -> Result<Output> {
    Command::new(program)
        .args(args)
        .env_remove(crate::credentials::TOKEN_VARIABLE)
        .env_remove(crate::credentials::SERVER_VARIABLE)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| error("start the user service manager", e))
}

fn checked(scheduler: &Scheduler, output: Result<Output>) -> Result<()> {
    if output?.status.success() {
        Ok(())
    } else {
        Err(Error::failed(format!(
            "The {} user service manager didn't accept the operation.",
            scheduler.name()
        )))
    }
}

fn error(operation: &str, error: io::Error) -> Error {
    Error::failed(format!("Can't {operation}: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_configs_run_an_absolute_binary_without_a_shell_or_secret() {
        let (unit, timer) = systemd_units(r#"/home/My Folder/50%/$app\name"thencee"#);
        assert!(
            unit.contains(r#"ExecStart=:"/home/My Folder/50%%/$app\\name\"thencee" daemon run"#)
        );
        assert!(unit.contains("UnsetEnvironment=THENCEE_TOKEN THENCEE_SERVER"));
        // A pass that stopped for an updated thencee didn't fail. systemd
        // refuses to load a oneshot service that sets RestartForceExitStatus.
        assert!(unit.contains("\nSuccessExitStatus=7\n"));
        assert!(!unit.contains("Restart"));
        assert!(timer.contains("OnUnitInactiveSec=300s"));
        let agent = launch_agent("/Users/A & B/<Orka>/thencee");
        assert!(agent.contains("/Users/A &amp; B/&lt;Orka&gt;/thencee"));
        assert!(agent.contains("<string>daemon</string><string>run</string>"));
        let task = windows_task(
            r"C:\Users\A & B\thencee.exe",
            "S-1-5-21-7",
            "2026-12-11T06:00:00Z",
        );
        assert!(task.contains(r"C:\Users\A &amp; B\thencee.exe"));
        assert!(task.contains("<LogonType>InteractiveToken</LogonType>"));
        assert!(task.contains("<RunLevel>LeastPrivilege</RunLevel>"));
        assert!(task.contains("<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>"));
        assert!(task_description(task.as_bytes()));
        // A job the user turned off stays off.
        assert!(!task.contains("<Enabled>false</Enabled>"));
        let listing = format!(
            "disabled services = {{\n\t\"{LABEL}.other\" => disabled\n\t\"{LABEL}\" => enabled\n}}\n"
        );
        assert!(!launch_disabled(&listing));
        for state in ["disabled", "true"] {
            let listing = format!("disabled services = {{\n\t\"{LABEL}\" => {state}\n}}\n");
            assert!(launch_disabled(&listing), "{listing}");
        }
    }

    #[test]
    fn registration_never_overwrites_someone_elses_file() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("user").join(SERVICE);
        write_registration(&file, MARKER).unwrap();
        write_registration(&file, &format!("{MARKER}\nupdated")).unwrap();
        fs::write(&file, "another service").unwrap();
        assert!(write_registration(&file, MARKER).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "another service");
    }
}
