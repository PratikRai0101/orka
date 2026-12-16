#![cfg(debug_assertions)]

mod common;

use common::*;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};

const NPM: (&str, &str) = ("THENCEE_LAUNCHER", "npm");

fn cargo() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_thencee"))
}

fn as_version(version: &str) -> [(&str, &str); 1] {
    [("THENCEE_TEST_VERSION", version)]
}

/// Another build of thencee: this one with `trailer` after it, which changes
/// its checksum and nothing it does.
fn variant(home: &Home, trailer: &str) -> PathBuf {
    let folder = home.path.join("npm").join(trailer);
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(if cfg!(windows) {
        "thencee.exe"
    } else {
        "thencee"
    });
    let mut bytes = fs::read(cargo()).unwrap();
    bytes.extend_from_slice(trailer.as_bytes());
    fs::write(&path, bytes).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    // A process that another test starts holds the files this one writes
    // until it starts its own program, and Linux won't run a file that is
    // open for writing. Once it runs, nothing holds it.
    while let Err(error) = home
        .program(&path, &home.path, &["--version"], &[])
        .output()
    {
        assert_eq!(
            error.kind(),
            std::io::ErrorKind::ExecutableFileBusy,
            "{error}"
        );
        thread::sleep(Duration::from_millis(10));
    }
    path
}

fn record(home: &Home) -> Value {
    home.read_state("bin/version.json")
}

fn pinned_bytes(home: &Home) -> Vec<u8> {
    fs::read(home.pinned()).unwrap()
}

/// The OS error of a file system that can't lock files.
#[cfg(unix)]
fn no_locks() -> String {
    libc::ENOLCK.to_string()
}

/// ERROR_NOT_SUPPORTED.
#[cfg(windows)]
fn no_locks() -> String {
    "50".to_owned()
}

/// Whether this test runs as root, which writes into folders it can't.
#[cfg(unix)]
fn root() -> bool {
    unsafe { libc::geteuid() == 0 }
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn npm_replaces_the_pinned_copy_only_with_a_newer_thencee() {
    let home = Home::new();
    let first = home.run_with(&home.path, &["install", "--json"], &as_version("0.2.0"));
    assert_eq!(first.code, 0, "{}{}", first.stdout, first.stderr);
    let json = first.json();
    assert_eq!(json["change"], "installed");
    assert_eq!(json["version"], "0.2.0");
    assert_eq!(json["daemon"], "not_installed");
    assert_eq!(json["path"], home.pinned().display().to_string());
    assert_eq!(pinned_bytes(&home), fs::read(cargo()).unwrap());
    assert_eq!(
        record(&home)["thencee"],
        json!({"version":"0.2.0","sha256":digest(&fs::read(cargo()).unwrap()),"size":fs::metadata(cargo()).unwrap().len()})
    );
    #[cfg(unix)]
    {
        assert_eq!(mode(&home.pinned()), 0o755);
        assert_eq!(mode(&home.state("bin")), 0o700);
    }
    // The copy runs on its own, signature and all.
    let alone = home.run_program(&home.pinned(), &["--version"], &[]);
    assert_eq!(alone.code, 0, "{}", alone.stderr);
    assert!(alone.stdout.starts_with("thencee "), "{}", alone.stdout);
    #[cfg(target_os = "macos")]
    {
        let verify = |path: &Path| {
            std::process::Command::new("/usr/bin/codesign")
                .args(["--verify", "--strict"])
                .arg(path)
                .status()
                .unwrap()
                .success()
        };
        assert_eq!(verify(&home.pinned()), verify(cargo()));
    }

    // An older thencee that npm starts leaves the copy as it is.
    let older = home.run_with(&home.path, &["--version"], &[NPM, as_version("0.1.0")[0]]);
    assert_eq!(older.code, 0, "{}", older.stderr);
    assert_eq!(older.stderr, "");
    assert_eq!(record(&home)["thencee"]["version"], "0.2.0");

    // A newer one replaces it, whole, and says so.
    let newer = variant(&home, "newer");
    let updated = home.run_program(&newer, &["--version"], &[NPM, as_version("0.3.0")[0]]);
    assert_eq!(updated.code, 0, "{}", updated.stderr);
    assert!(
        updated.stderr.contains("background sync run is now 0.3.0."),
        "{}",
        updated.stderr
    );
    assert_eq!(pinned_bytes(&home), fs::read(&newer).unwrap());
    assert_eq!(record(&home)["thencee"]["version"], "0.3.0");
    assert_eq!(
        record(&home)["thencee"]["sha256"],
        digest(&fs::read(&newer).unwrap())
    );
    assert_eq!(
        home.run_program(&home.pinned(), &["--version"], &[]).code,
        0
    );

    // A newer thencee that npm didn't start leaves it too, and status says
    // the copy is older.
    let status = home.run_with(&home.path, &["status", "--json"], &as_version("0.4.0"));
    let pinned = &status.json()["pinned"];
    assert_eq!(pinned["version"], "0.3.0");
    assert_eq!(pinned["running"], "0.4.0");
    assert_eq!(pinned["outdated"], true);
    assert_eq!(pinned["intact"], true);
    assert_eq!(pinned["path"], home.pinned().display().to_string());
    let text = home.run_with(&home.path, &["status"], &as_version("0.4.0"));
    assert!(
        text.stdout.contains(&format!(
            "Pinned copy: thencee 0.3.0 at {}. Run thencee install to update it to 0.4.0.",
            home.pinned().display()
        )),
        "{}",
        text.stdout
    );

    // `install` from an older thencee keeps the newer copy; --force doesn't.
    let kept = home.run_with(&home.path, &["install", "--json"], &as_version("0.1.0"));
    assert_eq!(kept.code, 0, "{}{}", kept.stdout, kept.stderr);
    assert_eq!(kept.json()["change"], Value::Null);
    assert_eq!(kept.json()["version"], "0.3.0");
    assert_eq!(pinned_bytes(&home), fs::read(&newer).unwrap());
    let forced = home.run_with(
        &home.path,
        &["install", "--force", "--json"],
        &as_version("0.1.0"),
    );
    assert_eq!(forced.code, 0, "{}{}", forced.stdout, forced.stderr);
    assert_eq!(forced.json()["change"], "replaced");
    assert_eq!(forced.json()["previous"], "0.3.0");
    assert_eq!(record(&home)["thencee"]["version"], "0.1.0");
    assert_eq!(pinned_bytes(&home), fs::read(cargo()).unwrap());
}

#[test]
fn the_full_package_pins_its_engine_beside_thencee() {
    let home = Home::new();
    let engine_name = if cfg!(windows) {
        "thencee-engine.exe"
    } else {
        "thencee-engine"
    };
    // @thencee/full keeps its engine beside thencee.
    let full = variant(&home, "full");
    let engine = full.with_file_name(engine_name);
    fs::write(&engine, "engine 0.2.0").unwrap();
    let installed = home.run_program(&full, &["install", "--json"], &as_version("0.2.0"));
    assert_eq!(
        installed.code, 0,
        "{}{}",
        installed.stdout, installed.stderr
    );
    assert_eq!(installed.json()["engine"], "0.2.0");
    assert_eq!(installed.json()["engineChange"], "installed");
    let pinned_engine = home.state("bin").join(engine_name);
    assert_eq!(fs::read(&pinned_engine).unwrap(), b"engine 0.2.0");
    assert_eq!(
        record(&home)["engine"],
        json!({"version":"0.2.0","sha256":digest(b"engine 0.2.0"),"size":12})
    );
    #[cfg(unix)]
    assert_eq!(mode(&pinned_engine), 0o755);

    // A newer thencee without an engine updates thencee and keeps the engine.
    let standard = home.run_with(&home.path, &["--version"], &[NPM, as_version("0.3.0")[0]]);
    assert!(
        standard.stderr.contains("is now 0.3.0."),
        "{}",
        standard.stderr
    );
    assert_eq!(record(&home)["thencee"]["version"], "0.3.0");
    assert_eq!(record(&home)["engine"]["version"], "0.2.0");
    assert_eq!(fs::read(&pinned_engine).unwrap(), b"engine 0.2.0");
    let status = home.run_with(&home.path, &["status"], &as_version("0.3.0"));
    assert!(
        status.stdout.contains(&format!(
            "Pinned copy: thencee 0.3.0 at {}, with the engine from thencee 0.2.0\n",
            home.pinned().display()
        )),
        "{}",
        status.stdout
    );

    // A newer full release replaces both.
    fs::write(&engine, "engine 0.4.0").unwrap();
    let both = home.run_program(&full, &["--version"], &[NPM, as_version("0.4.0")[0]]);
    assert!(both.stderr.contains("is now 0.4.0."), "{}", both.stderr);
    assert_eq!(record(&home)["thencee"]["version"], "0.4.0");
    assert_eq!(record(&home)["engine"]["version"], "0.4.0");
    assert_eq!(fs::read(&pinned_engine).unwrap(), b"engine 0.4.0");
    assert_eq!(pinned_bytes(&home), fs::read(&full).unwrap());

    // A damaged engine shows, with what replaces it: only @thencee/full
    // brings one.
    fs::write(&pinned_engine, "engine 9.9.9").unwrap();
    let damaged = home.run_with(&home.path, &["status", "--json"], &as_version("0.4.0"));
    assert_eq!(damaged.json()["pinned"]["intact"], false);
    let text = home.run_with(&home.path, &["status"], &as_version("0.4.0"));
    assert!(
        text.stdout.contains(&format!(
            "Pinned copy: thencee 0.4.0 at {}, with a damaged engine. Run thencee-full install with thencee 0.4.0 or later, or thencee-full install --force.\n",
            home.pinned().display()
        )),
        "{}",
        text.stdout
    );
    let repaired = home.run_program(&full, &["install", "--json"], &as_version("0.4.0"));
    assert_eq!(repaired.json()["engineChange"], "repaired");
    assert_eq!(fs::read(&pinned_engine).unwrap(), b"engine 0.4.0");
}

#[test]
fn the_same_version_repairs_a_damaged_copy_and_an_older_one_cannot() {
    let home = Home::new();
    assert_eq!(
        home.run_with(&home.path, &["install"], &as_version("0.2.0"))
            .code,
        0
    );
    fs::write(home.pinned(), "damaged").unwrap();
    let status = home.run_with(&home.path, &["status", "--json"], &as_version("0.2.0"));
    assert_eq!(status.json()["pinned"]["intact"], false);
    assert_eq!(status.json()["pinned"]["outdated"], false);
    let text = home.run_with(&home.path, &["status"], &as_version("0.2.0"));
    assert!(
        text.stdout.contains(&format!(
            "Pinned copy: thencee 0.2.0 at {}, damaged. Run thencee install.\n",
            home.pinned().display()
        )),
        "{}",
        text.stdout
    );

    // npm's runs notice a copy of the wrong size.
    let repaired = home.run_with(&home.path, &["--version"], &[NPM, as_version("0.2.0")[0]]);
    assert!(
        repaired.stderr.contains("is now 0.2.0."),
        "{}",
        repaired.stderr
    );
    assert_eq!(pinned_bytes(&home), fs::read(cargo()).unwrap());

    // `install` checks every byte.
    let mut bytes = pinned_bytes(&home);
    bytes[0] ^= 1;
    fs::write(home.pinned(), &bytes).unwrap();
    let quick = home.run_with(&home.path, &["--version"], &[NPM, as_version("0.2.0")[0]]);
    assert_eq!(quick.stderr, "");
    let install = home.run_with(&home.path, &["install", "--json"], &as_version("0.2.0"));
    assert_eq!(install.code, 0, "{}{}", install.stdout, install.stderr);
    assert_eq!(install.json()["change"], "repaired");
    assert_eq!(pinned_bytes(&home), fs::read(cargo()).unwrap());

    // An older thencee doesn't replace a missing copy without --force.
    fs::remove_file(home.pinned()).unwrap();
    let older = home.run_with(&home.path, &["install", "--json"], &as_version("0.1.0"));
    older.fails_with(
        "failed",
        &format!(
            "The pinned thencee 0.2.0 at {} is damaged. Run `thencee install` with thencee 0.2.0 or later, or `thencee install --force`.",
            home.pinned().display()
        ),
    );
    assert!(!home.pinned().exists());
    let forced = home.run_with(
        &home.path,
        &["install", "--force", "--json"],
        &as_version("0.1.0"),
    );
    assert_eq!(forced.code, 0, "{}{}", forced.stdout, forced.stderr);
    assert_eq!(pinned_bytes(&home), fs::read(cargo()).unwrap());
}

#[test]
fn npm_says_what_it_cant_repair_and_leaves_a_copy_without_its_record() {
    let home = Home::new();
    assert_eq!(
        home.run_with(&home.path, &["install"], &as_version("0.2.0"))
            .code,
        0
    );
    let users = "that prompt hooks and background sync run";
    let older = variant(&home, "older");

    // Only 0.2.0 or later repairs a damaged 0.2.0.
    fs::write(home.pinned(), "damaged").unwrap();
    let damaged = home.run_program(&older, &["--version"], &[NPM, as_version("0.1.0")[0]]);
    assert_eq!(damaged.code, 0, "{}", damaged.stderr);
    assert_eq!(
        damaged.stderr,
        format!(
            "thencee: the copy in {} {users} is damaged. Run thencee install with thencee 0.2.0 or later, or thencee install --force.\n",
            home.pinned().display()
        )
    );
    assert_eq!(pinned_bytes(&home), b"damaged");

    // Without its record nothing tells the copy's version, so npm's runs
    // leave it to `thencee install`, whatever their version.
    let install = home.run_with(&home.path, &["install"], &as_version("0.2.0"));
    assert_eq!(install.code, 0, "{}{}", install.stdout, install.stderr);
    fs::remove_file(home.state("bin/version.json")).unwrap();
    let unrecorded = home.run_program(&older, &["--version"], &[NPM, as_version("0.1.0")[0]]);
    assert_eq!(unrecorded.code, 0, "{}", unrecorded.stderr);
    assert_eq!(
        unrecorded.stderr,
        format!(
            "thencee: the copy in {} {users} has no record of its version. Run thencee install to pin this thencee there.\n",
            home.pinned().display()
        )
    );
    assert_eq!(pinned_bytes(&home), fs::read(cargo()).unwrap());
    assert!(!home.state("bin/version.json").exists());
    let status = home.run(&home.path, &["status"]);
    assert!(
        status.stdout.contains(&format!(
            "Pinned copy: at {}, with no record of its version. Run thencee install.\n",
            home.pinned().display()
        )),
        "{}",
        status.stdout
    );
    let pinned = home.run_program(&older, &["install"], &as_version("0.1.0"));
    assert_eq!(pinned.code, 0, "{}{}", pinned.stdout, pinned.stderr);
    assert_eq!(
        pinned.stdout,
        format!(
            "Pinned thencee 0.1.0 at {}, in place of a copy with no record of its version.\n",
            home.pinned().display()
        )
    );
    assert_eq!(pinned_bytes(&home), fs::read(&older).unwrap());
}

#[test]
fn the_pinned_copy_cant_repair_itself_and_says_how_to_pin_it_again() {
    let home = Home::new();
    assert_eq!(
        home.run_with(&home.path, &["install"], &as_version("0.2.0"))
            .code,
        0
    );
    // Its record no longer matches it.
    let mut recorded = record(&home);
    recorded["thencee"]["sha256"] = json!(digest(b"another build"));
    fs::write(home.state("bin/version.json"), recorded.to_string()).unwrap();
    let damaged = home.run_program(&home.pinned(), &["install", "--json"], &as_version("0.2.0"));
    damaged.fails_with(
        "failed",
        &format!(
            "The pinned thencee 0.2.0 at {} is damaged, and it can't replace itself. Pin thencee again from npm: npx thencee install.",
            home.pinned().display()
        ),
    );

    // Without its record, nothing says what it is.
    fs::remove_file(home.state("bin/version.json")).unwrap();
    let unrecorded = home.run_program(&home.pinned(), &["install", "--json"], &[]);
    unrecorded.fails_with(
        "failed",
        &format!(
            "{}, the record of the pinned thencee, is missing, and the pinned copy can't vouch for itself. Pin thencee again from npm: npx thencee install.",
            home.state("bin").join("version.json").display()
        ),
    );
    assert!(!home.state("bin/version.json").exists());
}

#[test]
fn pinning_needs_a_file_system_that_can_lock_files() {
    let home = Home::new();
    let refused = home.run_with(
        &home.path,
        &["install", "--json"],
        &[("THENCEE_TEST_LOCK_ERROR", &no_locks())],
    );
    refused.fails_with(
        "failed",
        "The pinned copy in ~/.thencee/bin needs a file system that supports locking.",
    );
    assert!(!home.pinned().exists());
}

#[test]
fn concurrent_installs_leave_a_whole_copy_and_its_record_while_it_keeps_running() {
    let home = Home::new();
    assert_eq!(
        home.run_with(&home.path, &["install"], &as_version("0.1.0"))
            .code,
        0
    );
    let other = variant(&home, "other");
    let done = Arc::new(AtomicBool::new(false));
    // A hook or a scheduled pass starts the pinned copy throughout.
    let starts = thread::spawn({
        let done = done.clone();
        let pinned = home.pinned();
        let home = home.path.clone();
        move || {
            let (mut started, mut missing) = (0, 0);
            while !done.load(Ordering::Relaxed) {
                let run = std::process::Command::new(&pinned)
                    .arg("--version")
                    .env("THENCEE_TEST_HOME", &home)
                    .env_remove("THENCEE_LAUNCHER")
                    .output();
                match run {
                    Ok(output) => {
                        assert!(output.status.success(), "{output:?}");
                        assert!(output.stdout.starts_with(b"thencee "), "{output:?}");
                        started += 1;
                    }
                    // Windows can't swap a running program in one step: for
                    // a moment there is none to start.
                    Err(error) if cfg!(windows) => {
                        assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
                        missing += 1;
                    }
                    Err(error) => panic!("{error}"),
                }
            }
            (started, missing)
        }
    });
    let installs: Vec<_> = (0..8)
        .map(|index| {
            let (program, version) = if index % 2 == 0 {
                (cargo(), "0.5.0")
            } else {
                (other.as_path(), "0.6.0")
            };
            home.program(
                program,
                &home.path,
                &["install", "--force", "--json"],
                &as_version(version),
            )
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
        })
        .collect();
    let mut pinned = 0;
    for install in installs {
        let output = install.wait_with_output().unwrap();
        if output.status.success() {
            pinned += 1;
            continue;
        }
        // On a slow machine an install can wait out the others' turns. It
        // changes nothing and says to try again.
        let error = serde_json::from_slice::<Value>(&output.stdout).unwrap();
        assert_eq!(
            error["error"]["message"],
            "Another thencee is updating the pinned copy in ~/.thencee/bin. Try again.",
            "{output:?}"
        );
    }
    assert!(pinned > 0);
    done.store(true, Ordering::Relaxed);
    let (started, missing) = starts.join().unwrap();
    assert!(started > 0, "{started} {missing}");

    let record = record(&home);
    let pinned = pinned_bytes(&home);
    assert_eq!(record["thencee"]["sha256"], digest(&pinned));
    let expected = match record["thencee"]["version"].as_str().unwrap() {
        "0.5.0" => fs::read(cargo()).unwrap(),
        "0.6.0" => fs::read(&other).unwrap(),
        version => panic!("{version}"),
    };
    assert_eq!(pinned, expected);
    let mut names: Vec<_> = fs::read_dir(home.state("bin"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| !name.ends_with(".old"))
        .collect();
    names.sort();
    let binary = if cfg!(windows) {
        "thencee.exe"
    } else {
        "thencee"
    };
    assert_eq!(names, [binary, "version.json"]);
}

/// A prompt hook that waits for its input runs the pinned copy while npm
/// starts a newer thencee. The new copy takes the old one's place, and the
/// old one runs on: it was never written to.
#[cfg(unix)]
#[test]
fn a_running_pinned_copy_runs_on_while_a_newer_one_takes_its_place() {
    use std::os::unix::fs::MetadataExt;
    let home = Home::new();
    assert_eq!(
        home.run_with(&home.path, &["install"], &as_version("0.1.0"))
            .code,
        0
    );
    let before = fs::metadata(home.pinned()).unwrap().ino();
    let mut running = home
        .program(
            &home.pinned(),
            &home.path,
            &[
                "--thencee-prompt-hook",
                "claude",
                "00000000-0000-4000-8000-000000000000",
                home.path.to_str().unwrap(),
            ],
            &[],
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    thread::sleep(Duration::from_millis(500));
    assert!(running.try_wait().unwrap().is_none());

    let newer = variant(&home, "newer");
    let updated = home.run_program(&newer, &["--version"], &[NPM, as_version("0.2.0")[0]]);
    assert!(
        updated.stderr.contains("is now 0.2.0."),
        "{}",
        updated.stderr
    );
    assert_ne!(fs::metadata(home.pinned()).unwrap().ino(), before);
    assert_eq!(pinned_bytes(&home), fs::read(&newer).unwrap());
    assert!(running.try_wait().unwrap().is_none());
    drop(running.stdin.take());
    let output = running.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"{}\n");
    assert_eq!(
        home.run_program(&home.pinned(), &["--version"], &[]).code,
        0
    );
}

/// An assistant's sandbox lets thencee read `~/.thencee` and not write it.
/// npm's runs check before they write, so a current copy gets nothing.
#[cfg(unix)]
#[test]
fn npm_writes_nothing_and_says_nothing_when_the_copy_is_current() {
    if root() {
        return;
    }
    let home = Home::new();
    assert_eq!(
        home.run_with(&home.path, &["install"], &as_version("0.2.0"))
            .code,
        0
    );
    fs::remove_file(home.state("bin.lock")).unwrap();
    set_mode(&home.state("bin"), 0o750);
    set_mode(&home.path.join(".thencee"), 0o500);
    let run = home.run_with(&home.path, &["--version"], &[NPM, as_version("0.2.0")[0]]);
    set_mode(&home.path.join(".thencee"), 0o700);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.stderr, "");
    assert!(!home.state("bin.lock").exists());
    assert_eq!(mode(&home.state("bin")), 0o750);
    // `thencee install` makes the folder only yours again, with nothing to
    // replace.
    let install = home.run_with(&home.path, &["install", "--json"], &as_version("0.2.0"));
    assert_eq!(install.json()["change"], Value::Null);
    assert_eq!(mode(&home.state("bin")), 0o700);
}

#[cfg(unix)]
#[test]
fn a_linked_bin_folder_is_refused_and_left_as_it_is() {
    let home = Home::new();
    let elsewhere = home.path.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    for name in ["notes.txt", ".tmp-notes", "thencee"] {
        fs::write(elsewhere.join(name), "yours").unwrap();
    }
    set_mode(&elsewhere, 0o755);
    fs::create_dir_all(home.path.join(".thencee")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, home.state("bin")).unwrap();
    let refusal = format!("{} is a symbolic link.", home.state("bin").display());
    for args in [["install", "--json"], ["uninstall", "--json"]] {
        home.run(&home.path, &args).fails_with("failed", &refusal);
    }
    let status = home.run(&home.path, &["status", "--json"]);
    assert!(
        status.json()["pinned"]["error"]
            .as_str()
            .is_some_and(|error| error.starts_with(&refusal)),
        "{}",
        status.stdout
    );
    let mut names: Vec<_> = fs::read_dir(&elsewhere)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, [".tmp-notes", "notes.txt", "thencee"]);
    assert_eq!(fs::read(elsewhere.join("thencee")).unwrap(), b"yours");
    assert_eq!(mode(&elsewhere), 0o755);
}

#[test]
fn install_waits_for_another_thencee_changing_the_copy() {
    let home = Home::new();
    fs::create_dir_all(home.state("bin")).unwrap();
    let held = fs::File::create(home.state("bin.lock")).unwrap();
    held.lock().unwrap();
    let mut install = home
        .command(&home.path, &["install", "--json"], &[])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    thread::sleep(Duration::from_millis(1500));
    assert!(install.try_wait().unwrap().is_none());
    assert!(!home.pinned().exists());
    // npm's runs don't wait: the thencee holding the lock updates the copy.
    let skipped = home.run_with(&home.path, &["--version"], &[NPM]);
    assert_eq!(skipped.code, 0);
    assert_eq!(skipped.stderr, "");

    held.unlock().unwrap();
    let output = install.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(pinned_bytes(&home), fs::read(cargo()).unwrap());
}

#[test]
fn uninstall_removes_the_pinned_copy_and_its_folder_only() {
    let server = Server::start(|_| reply(404, json!({"error":"Unexpected request"})));
    let home = Home::new();
    home.sign_in(&server.origin, json!({"projectIds":[]}));
    assert_eq!(home.run(&home.path, &["install"]).code, 0);
    assert!(home.pinned().is_file());

    let removed = home.run(&home.path, &["uninstall", "--json"]);
    assert_eq!(removed.code, 0, "{}{}", removed.stdout, removed.stderr);
    assert_eq!(removed.json()["removed"], true);
    assert_eq!(removed.json()["folderRemoved"], true);
    assert!(!home.state("bin").exists());
    for kept in ["config.json", "credentials.json"] {
        assert!(home.state(kept).is_file(), "{kept}");
    }
    let status = home.run(&home.path, &["status", "--json"]);
    assert_eq!(status.json()["pinned"], Value::Null);

    let again = home.run(&home.path, &["uninstall"]);
    assert_eq!(again.code, 0);
    assert!(
        again.stdout.starts_with("Nothing is pinned in "),
        "{}",
        again.stdout
    );
    // npm's runs never pin a copy that isn't there.
    let launched = home.run_with(&home.path, &["--version"], &[NPM]);
    assert_eq!(launched.stderr, "");
    assert!(!home.state("bin").exists());

    // A file of yours keeps the folder, and uninstall says so.
    assert_eq!(home.run(&home.path, &["install"]).code, 0);
    fs::write(home.state("bin/notes.txt"), "mine").unwrap();
    let kept = home.run(&home.path, &["uninstall"]);
    assert_eq!(kept.code, 0, "{}{}", kept.stdout, kept.stderr);
    assert_eq!(
        kept.stdout,
        format!(
            "Removed the pinned thencee from {}, which holds other files, so it stays.\n",
            home.state("bin").display()
        )
    );
    assert!(!home.pinned().exists());
    assert!(home.state("bin/notes.txt").is_file());
}

#[cfg(unix)]
mod hooks_and_background_sync {
    use super::*;
    use std::io::Write as _;

    const PROJECT: &str = "a3d3be24-437f-4d36-95f9-b662942a0762";
    const CLAUDE_FILE: &str = ".claude/settings.local.json";
    const MEMORY: &str = "Use the quartz notarization profile approved for releases.";

    /// A service whose project shares one memory, which prompt hooks deliver.
    fn service() -> Server {
        let hash = digest(MEMORY.as_bytes());
        Server::start(move |request| match request.path() {
            "/v2/projects" => reply(
                200,
                json!([{"id":PROJECT,"name":"Team","governed":true,"role":"owner","sources":[]}]),
            ),
            "/v2/cli/credential" => reply(
                200,
                json!({"accountId":ACCOUNT,"grant":{"projectIds":[PROJECT],"kinds":["memory"]}}),
            ),
            "/v2/sync/pull" => reply(
                200,
                json!({"reset":true,"events":[{"resource":{
                    "resourceId":"a1a1a1a1-0000-4000-8000-000000000000","kind":"memory","source":"shared",
                    "title":"Release","logicalPath":"release.md","revision":1,"deleted":false,
                    "memory":{"provider":"manual","scope":""},"access":{"mode":"read"},
                    "files":[{"path":"content.md","hash":hash,"size":MEMORY.len()}],
                }}],"cursor":1,"policyRevision":1,"hasMore":false,"governed":true,"heldMemoryIds":[]}),
            ),
            "/v2/instance" | "/v2/projects/capabilities" => reply(200, json!({})),
            path if path.starts_with("/v2/blobs/") && path.ends_with(&format!("/{hash}")) => {
                bytes(MEMORY.as_bytes())
            }
            _ => reply(404, json!({"error":"Unexpected request"})),
        })
    }

    /// Links `checkout` and installs its Claude prompt hook.
    fn hook(home: &Home, checkout: &Checkout) {
        let link = home.run(&checkout.root, &["link", "--project", PROJECT]);
        assert_eq!(link.code, 0, "{}{}", link.stdout, link.stderr);
        let hook = home.run(&checkout.root, &["hook", "install", "claude", "--json"]);
        assert_eq!(hook.code, 0, "{}{}", hook.stdout, hook.stderr);
    }

    /// A signed-in home with a linked checkout that pulled the memory, its
    /// Claude prompt hook and background sync, which run the pinned copy.
    fn installed() -> (Server, Home, Checkout) {
        let server = service();
        let home = Home::new();
        let checkout = Checkout::new("work", None);
        home.sign_in(
            &server.origin,
            json!({"projectIds":[PROJECT],"kinds":["memory"]}),
        );
        hook(&home, &checkout);
        let pull = home.run(&checkout.root, &["pull", "--json"]);
        assert_eq!(pull.code, 0, "{}{}", pull.stdout, pull.stderr);
        let daemon = home.run(&home.path, &["daemon", "enable", "--json"]);
        assert_eq!(daemon.code, 0, "{}{}", daemon.stdout, daemon.stderr);
        (server, home, checkout)
    }

    fn pinned(home: &Home) -> String {
        home.pinned().display().to_string()
    }

    fn npm() -> String {
        canonical(cargo()).display().to_string()
    }

    /// The record of the Claude prompt hook in the checkout at `root`.
    fn hook_record(home: &Home, root: &Path) -> PathBuf {
        let root = root.display().to_string();
        fs::read_dir(home.state("prompt-hooks"))
            .unwrap()
            .map(|entry| entry.unwrap().path().join("claude.json"))
            .find(|file| fs::read_to_string(file).is_ok_and(|text| text.contains(&root)))
            .unwrap()
    }

    fn job(home: &Home) -> PathBuf {
        home.path.join("scheduled-job")
    }

    /// What runs a thencee for `checkout`: its Claude settings, its hook's
    /// record, background sync's settings and its scheduler job.
    fn files(home: &Home, checkout: &Checkout) -> [PathBuf; 4] {
        [
            checkout.root.join(CLAUDE_FILE),
            hook_record(home, &checkout.root),
            home.state("daemon/setup.json"),
            job(home),
        ]
    }

    /// Points `files` that run `from` at `to`, as an earlier thencee that
    /// ran npm's copy left them.
    fn point(files: &[PathBuf], from: &str, to: &str) {
        for file in files {
            let text = fs::read_to_string(file).unwrap();
            fs::write(file, text.replace(from, to)).unwrap();
        }
    }

    fn hook_command(checkout: &Checkout) -> String {
        let settings: Value = serde_json::from_str(&checkout.read(CLAUDE_FILE)).unwrap();
        settings["hooks"]["UserPromptSubmit"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// Runs a hook command as Claude Code and Codex do, through a shell,
    /// in a session of its own.
    fn fire(
        home: &Home,
        checkout: &Checkout,
        command: &str,
        session: &str,
    ) -> std::process::Output {
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", command])
            .current_dir(&checkout.root)
            .env("THENCEE_TEST_HOME", &home.path)
            .env("HOME", &home.path)
            .env("PATH", "")
            .env_remove("THENCEE_TOKEN")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let input = json!({
            "hook_event_name":"UserPromptSubmit","cwd":checkout.root,"session_id":session,
            "prompt":"Which quartz notarization settings should I use?",
        });
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.to_string().as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    /// Fires `checkout`'s hook and checks it delivers the shared memory.
    fn delivers(home: &Home, checkout: &Checkout, command: &str, session: &str) {
        let output = fire(home, checkout, command, session);
        assert!(output.status.success(), "{output:?}");
        let answer: Value = serde_json::from_slice(&output.stdout).unwrap();
        let context = answer["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap_or_else(|| panic!("{command}: {answer}"));
        assert!(
            context.contains("profile approved for releases"),
            "{context}"
        );
    }

    #[test]
    fn hooks_and_background_sync_move_to_the_pinned_copy_and_hooks_fail_open_without_it() {
        let (_server, home, checkout) = installed();
        // A checkout that is deleted with its hook in it.
        let gone = Checkout::new("gone", None);
        hook(&home, &gone);
        let (pinned, npm) = (pinned(&home), npm());
        let files = files(&home, &checkout);
        assert!(hook_command(&checkout)
            .starts_with(&format!("'{pinned}' --thencee-prompt-hook claude ")));
        for file in files.iter().chain([&hook_record(&home, &gone.root)]) {
            assert!(
                fs::read_to_string(file).unwrap().contains(&pinned),
                "{file:?}"
            );
        }
        delivers(&home, &checkout, &hook_command(&checkout), "pinned");

        // What an earlier thencee set up: npm's own copy, which delivers too.
        let gone_record = hook_record(&home, &gone.root);
        point(&files, &pinned, &npm);
        point(
            &[gone.root.join(CLAUDE_FILE), gone_record.clone()],
            &pinned,
            &npm,
        );
        delivers(&home, &checkout, &hook_command(&checkout), "npm");
        fs::remove_dir_all(&gone.root).unwrap();
        let moved = home.run(&home.path, &["install", "--json"]);
        assert_eq!(moved.code, 0, "{}{}", moved.stdout, moved.stderr);
        let json = moved.json();
        assert_eq!(json["change"], Value::Null);
        assert_eq!(json["daemon"], "moved");
        assert_eq!(json["hooks"][0]["provider"], "claude");
        assert_eq!(
            json["hooks"][0]["checkout"],
            checkout.root.display().to_string()
        );
        assert_eq!(json["hooks"][0]["error"], Value::Null);
        // The deleted checkout's hook can't run, so it has nothing to move.
        assert_eq!(json["hooks"].as_array().unwrap().len(), 1);
        assert!(fs::read_to_string(&gone_record).unwrap().contains(&npm));
        // The hook's record keeps the command it replaced, so an interrupted
        // move can still tell what it owns.
        for file in [&files[0], &files[2], &files[3]] {
            let text = fs::read_to_string(file).unwrap();
            assert!(
                text.contains(&pinned) && !text.contains(&npm),
                "{file:?}: {text}"
            );
        }
        let registration: Value =
            serde_json::from_str(&fs::read_to_string(&files[1]).unwrap()).unwrap();
        assert_eq!(registration["executable"], pinned.as_str());
        let setup = home.read_state("daemon/setup.json");
        assert_eq!(setup["binary"], pinned.as_str());
        assert_eq!(setup.get("nextBinary"), None);
        let command = hook_command(&checkout);
        delivers(&home, &checkout, &command, "moved");
        // Nothing left to move.
        let again = home.run(&home.path, &["install", "--json"]);
        assert_eq!(again.json()["hooks"], json!([]));
        assert_eq!(again.json()["daemon"], "current");

        // Without the pinned copy, a hook fails open: it adds no context and
        // exits with neither 0 nor 2, which Claude Code and Codex log as a
        // hook error without blocking the prompt. The log names the copy.
        fs::remove_file(home.pinned()).unwrap();
        let missing = fire(&home, &checkout, &command, "missing");
        assert!(!matches!(missing.status.code(), Some(0 | 2)), "{missing:?}");
        assert!(missing.stdout.is_empty(), "{missing:?}");
        assert!(
            String::from_utf8_lossy(&missing.stderr).contains(&pinned),
            "{missing:?}"
        );
        // Installing again brings the copy back, and the hook with it.
        let repaired = home.run(&home.path, &["install", "--json"]);
        assert_eq!(repaired.json()["change"], "repaired");
        delivers(&home, &checkout, &command, "repaired");

        // Uninstall removes what runs the copy, then the copy. The deleted
        // checkout's hook can't run, even with a record that names the copy,
        // so it isn't mentioned.
        point(&[gone_record], &npm, &pinned);
        let removed = home.run(&home.path, &["uninstall"]);
        assert_eq!(removed.code, 0, "{}{}", removed.stdout, removed.stderr);
        assert_eq!(
            removed.stdout,
            format!(
                "Removed background sync, which ran the pinned copy.\n\
                 Removed the claude prompt hook in {}, which ran the pinned copy.\n\
                 Removed the pinned thencee and {}.\n",
                checkout.root.display(),
                home.state("bin").display()
            )
        );
        // The hook made Claude's settings file, so it goes with the hook.
        for file in &files {
            assert!(!file.exists(), "{file:?}");
        }
        assert!(!home.state("bin").exists());
        let again = home.run(&home.path, &["uninstall", "--json"]);
        assert_eq!(again.json()["daemon"], false);
        assert_eq!(again.json()["hooks"], json!([]));
        assert_eq!(again.json()["removed"], false);
    }

    /// A move that fails, here because Claude's folder can't be written,
    /// leaves the hook running npm's copy and answering as it, and the next
    /// `thencee install` finishes it. So does one an earlier thencee cut
    /// short after it recorded the pinned copy.
    #[test]
    fn a_hook_move_that_fails_keeps_the_hook_working_and_the_next_install_finishes_it() {
        if root() {
            return;
        }
        let (_server, home, checkout) = installed();
        let (pinned, npm) = (pinned(&home), npm());
        let files = files(&home, &checkout);
        point(&files, &pinned, &npm);
        let command = hook_command(&checkout);
        let claude = checkout.root.join(".claude");
        set_mode(&claude, 0o500);
        let failed = home.run(&home.path, &["install", "--json"]);
        set_mode(&claude, 0o700);
        assert_eq!(failed.code, 1, "{}{}", failed.stdout, failed.stderr);
        let json = failed.json();
        assert_eq!(json["ok"], false);
        assert_eq!(json["hooks"][0]["provider"], "claude");
        assert!(json["hooks"][0]["error"].is_string(), "{json}");
        assert_eq!(json["daemon"], "moved");
        assert_eq!(hook_command(&checkout), command);
        delivers(&home, &checkout, &command, "failed");

        let retried = home.run(&home.path, &["install", "--json"]);
        assert_eq!(retried.code, 0, "{}{}", retried.stdout, retried.stderr);
        assert_eq!(retried.json()["hooks"][0]["error"], Value::Null);
        let moved = hook_command(&checkout);
        assert!(moved.starts_with(&format!("'{pinned}' ")), "{moved}");
        delivers(&home, &checkout, &moved, "retried");

        // The record names the pinned copy; Claude's settings run npm's.
        point(&files[..1], &pinned, &npm);
        assert!(fs::read_to_string(&files[1])
            .unwrap()
            .contains(&format!("\"executable\": \"{pinned}\"")));
        let finished = home.run(&home.path, &["install", "--json"]);
        assert_eq!(finished.code, 0, "{}{}", finished.stdout, finished.stderr);
        assert_eq!(finished.json()["hooks"][0]["error"], Value::Null);
        assert_eq!(hook_command(&checkout), moved);
        delivers(&home, &checkout, &moved, "finished");
    }

    #[test]
    fn a_hook_removed_from_its_file_stays_removed() {
        let (_server, home, checkout) = installed();
        let files = files(&home, &checkout);
        point(&files, &pinned(&home), &npm());
        // You took the hook out of Claude's settings, and kept your own.
        checkout.write(CLAUDE_FILE, &json!({"model":"yours"}).to_string());
        let moved = home.run(&home.path, &["install", "--json"]);
        assert_eq!(moved.code, 0, "{}{}", moved.stdout, moved.stderr);
        assert_eq!(moved.json()["hooks"], json!([]));
        assert_eq!(
            checkout.read(CLAUDE_FILE),
            json!({"model":"yours"}).to_string()
        );
    }

    /// A hook that runs the pinned copy already has nothing to move, even
    /// when Git tracks its provider file. A hook whose checkout lost its Git
    /// folder doesn't run, and thencee can't move a hook whose provider file
    /// it can't read, such as a symbolic link it won't follow or a file that
    /// isn't JSON, whichever copy they run. `thencee install` leaves them
    /// alone, and succeeds.
    #[test]
    fn install_leaves_alone_a_hook_it_neednt_or_cant_move() {
        let (_server, home, checkout) = installed();
        let unmoved = |run: Run| {
            assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
            assert_eq!(run.json()["hooks"], json!([]));
        };
        git(&checkout.root, &["add", "--force", CLAUDE_FILE]);
        unmoved(home.run(&home.path, &["install", "--json"]));
        git(&checkout.root, &["rm", "--cached", "--quiet", CLAUDE_FILE]);

        let repository = checkout.root.join(".git");
        let aside = checkout.root.with_file_name("git-aside");
        fs::rename(&repository, &aside).unwrap();
        unmoved(home.run(&home.path, &["install", "--json"]));
        point(&files(&home, &checkout)[..2], &pinned(&home), &npm());
        let settings = checkout.read(CLAUDE_FILE);
        unmoved(home.run(&home.path, &["install", "--json"]));
        assert_eq!(checkout.read(CLAUDE_FILE), settings);
        point(&files(&home, &checkout)[..2], &npm(), &pinned(&home));
        fs::rename(&aside, &repository).unwrap();

        let file = checkout.root.join(CLAUDE_FILE);
        let linked = checkout.root.with_file_name("settings.json");
        point(&files(&home, &checkout)[..2], &pinned(&home), &npm());
        fs::rename(&file, &linked).unwrap();
        std::os::unix::fs::symlink(&linked, &file).unwrap();
        unmoved(home.run(&home.path, &["install", "--json"]));
        fs::remove_file(&file).unwrap();
        fs::rename(&linked, &file).unwrap();
        point(&files(&home, &checkout)[..2], &npm(), &pinned(&home));

        let settings = checkout.read(CLAUDE_FILE);
        for runs in [pinned(&home), npm()] {
            let broken = format!("{},", settings.replace(&pinned(&home), &runs));
            checkout.write(CLAUDE_FILE, &broken);
            unmoved(home.run(&home.path, &["install", "--json"]));
            assert_eq!(checkout.read(CLAUDE_FILE), broken);
        }

        // A linked worktree whose Git folder went with the main checkout's.
        git(
            &checkout.root,
            &["commit", "--quiet", "--allow-empty", "-m", "tree"],
        );
        let tree = checkout.root.with_file_name("tree");
        let path = tree.to_str().unwrap();
        git(
            &checkout.root,
            &["worktree", "add", "--quiet", "-b", "tree", path],
        );
        for words in [
            &["link", "--project", PROJECT][..],
            &["hook", "install", "claude", "--json"],
        ] {
            let run = home.run(&tree, words);
            assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        }
        let file = tree.join(CLAUDE_FILE);
        point(
            &[file.clone(), hook_record(&home, &tree)],
            &pinned(&home),
            &npm(),
        );
        let settings = fs::read_to_string(&file).unwrap();
        fs::rename(&repository, &aside).unwrap();
        unmoved(home.run(&home.path, &["install", "--json"]));
        assert_eq!(fs::read_to_string(&file).unwrap(), settings);
        fs::rename(&aside, &repository).unwrap();
    }

    /// `thencee install` doesn't move a hook that runs npm's copy from a
    /// provider file Git tracks, since that would change a file you commit.
    /// It says why and fails.
    #[test]
    fn install_wont_move_a_hook_in_a_file_git_tracks() {
        let (_server, home, checkout) = installed();
        point(&files(&home, &checkout)[..2], &pinned(&home), &npm());
        git(&checkout.root, &["add", "--force", CLAUDE_FILE]);
        let settings = checkout.read(CLAUDE_FILE);
        let failed = home.run(&home.path, &["install", "--json"]);
        assert_eq!(failed.code, 1, "{}{}", failed.stdout, failed.stderr);
        assert_eq!(
            failed.json()["hooks"][0]["error"],
            format!("{CLAUDE_FILE} is tracked by Git. Use a local provider hook file.")
        );
        assert_eq!(checkout.read(CLAUDE_FILE), settings);
    }

    /// A move of background sync killed after it saved its settings, before
    /// the scheduler changed, leaves the scheduler running npm's copy and the
    /// settings naming both copies. Passes that either one starts run, until
    /// `thencee install` finishes the move. A thencee from before the pinned
    /// copy checks only `binary`, so that names the copy the scheduler runs.
    /// This build stands in for npm's copy, so the test checks `binary`
    /// rather than running an older thencee.
    #[test]
    fn background_sync_whose_move_was_cut_short_runs_until_install_finishes_it() {
        let (_server, home, checkout) = installed();
        let (pinned, npm) = (pinned(&home), npm());
        point(&files(&home, &checkout)[2..], &pinned, &npm);
        let before = home.read_state("daemon/setup.json");
        let hold = home.path.join("hold");
        let made = std::process::Command::new("mkfifo")
            .arg(&hold)
            .status()
            .unwrap();
        assert!(made.success());
        let mut moving = home
            .command(
                &home.path,
                &["install", "--json"],
                &[("THENCEE_TEST_HOLD_JOB", hold.to_str().unwrap())],
            )
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let setup = home.state("daemon/setup.json");
        let settings = || -> Value {
            serde_json::from_str(&fs::read_to_string(&setup).unwrap()).unwrap_or_default()
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while settings() == before || settings().is_null() {
            assert!(moving.try_wait().unwrap().is_none(), "install ended");
            assert!(std::time::Instant::now() < deadline, "{}", settings());
            thread::sleep(Duration::from_millis(10));
        }
        moving.kill().unwrap();
        moving.wait().unwrap();
        assert_eq!(fs::read_to_string(job(&home)).unwrap(), format!("{npm}\n"));
        for program in [cargo().to_owned(), home.pinned()] {
            let pass = home.run_program(&program, &["daemon", "run", "--json"], &[]);
            assert_eq!(pass.code, 0, "{program:?}: {}{}", pass.stdout, pass.stderr);
            assert_eq!(pass.json()["projects"][0]["outcome"], "synced");
        }
        assert_eq!(settings()["binary"], npm.as_str());
        assert_eq!(settings()["nextBinary"], pinned.as_str());

        let finished = home.run(&home.path, &["install", "--json"]);
        assert_eq!(finished.code, 0, "{}{}", finished.stdout, finished.stderr);
        assert_eq!(finished.json()["daemon"], "moved");
        let saved = home.read_state("daemon/setup.json");
        assert_eq!(saved["binary"], pinned.as_str());
        assert_eq!(saved.get("nextBinary"), None);
        assert_eq!(
            fs::read_to_string(job(&home)).unwrap(),
            format!("{pinned}\n")
        );
        // npm's copy no longer counts.
        let stale = home.run(&home.path, &["daemon", "run", "--json"]);
        stale.fails_with(
            "failed",
            "Background sync was installed from a different executable.",
        );
    }

    /// A move of background sync whose scheduler fails after it changed the
    /// job leaves the settings naming both copies, since the scheduler may
    /// run either. Passes that either one starts run, and the next `thencee
    /// install` finishes the move. The test scheduler fails here as launchd
    /// does when it wrote the agent's file and can't load it.
    #[test]
    fn a_background_sync_move_that_fails_partway_runs_either_copy_until_install_finishes_it() {
        let (_server, home, checkout) = installed();
        let (pinned, npm) = (pinned(&home), npm());
        point(&files(&home, &checkout)[2..], &pinned, &npm);
        let failed = home.run_with(
            &home.path,
            &["install", "--json"],
            &[("THENCEE_TEST_JOB_ERROR", "1")],
        );
        assert_eq!(failed.code, 1, "{}{}", failed.stdout, failed.stderr);
        assert!(
            failed.json()["daemon"]["error"].is_string(),
            "{}",
            failed.stdout
        );
        assert_eq!(
            fs::read_to_string(job(&home)).unwrap(),
            format!("{pinned}\n")
        );
        for program in [home.pinned(), cargo().to_owned()] {
            let pass = home.run_program(&program, &["daemon", "run", "--json"], &[]);
            assert_eq!(pass.code, 0, "{program:?}: {}{}", pass.stdout, pass.stderr);
            assert_eq!(pass.json()["projects"][0]["outcome"], "synced");
        }
        let setup = home.read_state("daemon/setup.json");
        assert_eq!(setup["binary"], npm.as_str());
        assert_eq!(setup["nextBinary"], pinned.as_str());

        let finished = home.run(&home.path, &["install", "--json"]);
        assert_eq!(finished.code, 0, "{}{}", finished.stdout, finished.stderr);
        assert_eq!(finished.json()["daemon"], "moved");
        let saved = home.read_state("daemon/setup.json");
        assert_eq!(saved["binary"], pinned.as_str());
        assert_eq!(saved.get("nextBinary"), None);
    }

    /// While background sync moves to the pinned copy, the scheduler may run
    /// the copy already, so `thencee uninstall` removes background sync
    /// before the copy.
    #[test]
    fn uninstall_during_a_background_sync_move_removes_it_with_the_copy() {
        let (_server, home, checkout) = installed();
        point(&files(&home, &checkout)[2..], &pinned(&home), &npm());
        let failed = home.run_with(
            &home.path,
            &["install", "--json"],
            &[("THENCEE_TEST_JOB_ERROR", "1")],
        );
        assert_eq!(failed.code, 1, "{}{}", failed.stdout, failed.stderr);
        let removed = home.run(&home.path, &["uninstall", "--json"]);
        assert_eq!(removed.code, 0, "{}{}", removed.stdout, removed.stderr);
        assert_eq!(removed.json()["daemon"], true);
        assert!(!job(&home).exists());
        assert!(!home.state("daemon/setup.json").exists());
        assert!(!home.state("bin").exists());
    }

    /// A first `daemon enable` whose scheduler fails after it set up the
    /// job takes the job down again. `thencee uninstall` finds a job only
    /// through its settings, so it would remove the copy the job runs.
    #[test]
    fn a_first_daemon_enable_that_fails_partway_leaves_no_job() {
        let server = service();
        let home = Home::new();
        home.sign_in(
            &server.origin,
            json!({"projectIds":[PROJECT],"kinds":["memory"]}),
        );
        let failed = home.run_with(
            &home.path,
            &["daemon", "enable", "--json"],
            &[("THENCEE_TEST_JOB_ERROR", "1")],
        );
        assert_eq!(failed.code, 1, "{}{}", failed.stdout, failed.stderr);
        assert!(!job(&home).exists());
        assert!(!home.state("daemon/setup.json").exists());

        let enabled = home.run(&home.path, &["daemon", "enable", "--json"]);
        assert_eq!(enabled.code, 0, "{}{}", enabled.stdout, enabled.stderr);
        assert_eq!(
            fs::read_to_string(job(&home)).unwrap(),
            format!("{}\n", pinned(&home))
        );
    }

    #[test]
    fn background_sync_you_removed_stays_removed() {
        let (_server, home, checkout) = installed();
        let files = files(&home, &checkout);
        point(&files[2..], &pinned(&home), &npm());
        // As deleting the launch agent's file, `systemctl --user disable` or
        // deleting the task leaves it. A launch agent that launchd merely
        // unloaded still counts, since it loads again at the next login.
        fs::remove_file(job(&home)).unwrap();
        let kept = home.run(&home.path, &["install", "--json"]);
        assert_eq!(kept.code, 0, "{}{}", kept.stdout, kept.stderr);
        assert_eq!(kept.json()["daemon"], "inactive");
        assert!(!job(&home).exists());
        assert_eq!(home.read_state("daemon/setup.json")["binary"], npm());
        let text = home.run(&home.path, &["install"]);
        assert!(
            text.stdout.ends_with(
                "Background sync is turned off in its scheduler, so it stays as it is. thencee daemon enable turns it on with the pinned copy.\n"
            ),
            "{}",
            text.stdout
        );
    }

    #[test]
    fn with_the_desktop_app_installed_hooks_and_background_sync_stay_as_they_are() {
        let (_server, home, checkout) = installed();
        let files = files(&home, &checkout);
        point(&files, &pinned(&home), &npm());
        home.install_desktop();
        let kept = home.run(&home.path, &["install", "--json"]);
        assert_eq!(kept.code, 0, "{}{}", kept.stdout, kept.stderr);
        assert_eq!(kept.json()["daemon"], "desktop");
        assert_eq!(kept.json()["hooks"], json!([]));
        for file in &files {
            let text = fs::read_to_string(file).unwrap();
            assert!(
                text.contains(&npm()) && !text.contains(&pinned(&home)),
                "{file:?}: {text}"
            );
        }
    }

    #[test]
    fn a_background_sync_move_that_fails_keeps_the_rest_of_the_report() {
        let (_server, home, checkout) = installed();
        let files = files(&home, &checkout);
        point(&files, &pinned(&home), &npm());
        fs::write(home.state("daemon/setup.json"), "{").unwrap();
        let moved = home.run(&home.path, &["install", "--json"]);
        assert_eq!(moved.code, 1, "{}{}", moved.stdout, moved.stderr);
        let json = moved.json();
        assert_eq!(json["ok"], false);
        assert_eq!(json["version"], pin_version(&home));
        assert_eq!(json["hooks"][0]["provider"], "claude");
        assert_eq!(json["hooks"][0]["error"], Value::Null);
        assert!(json["daemon"]["error"].is_string(), "{json}");
        assert!(hook_command(&checkout).starts_with(&format!("'{}' ", pinned(&home))));
        let text = home.run(&home.path, &["install"]);
        assert!(
            text.stdout.contains("Couldn't move background sync: "),
            "{}",
            text.stdout
        );
    }

    /// A provider file thencee can't read may still run the pinned copy, so
    /// while the hook's record lists the copy, `thencee uninstall` keeps it
    /// and says why, and it finishes once the file is whole again. A hook
    /// whose record never listed the copy doesn't hold it.
    #[test]
    fn uninstall_keeps_the_copy_while_a_hook_it_cant_read_may_run_it() {
        let (_server, home, checkout) = installed();
        let settings = checkout.read(CLAUDE_FILE);
        checkout.write(CLAUDE_FILE, &format!("{settings},"));
        let npms = Checkout::new("npm", None);
        hook(&home, &npms);
        let npm_files = [npms.root.join(CLAUDE_FILE), hook_record(&home, &npms.root)];
        point(&npm_files, &pinned(&home), &npm());
        let npm_settings = npms.read(CLAUDE_FILE);
        npms.write(CLAUDE_FILE, &format!("{npm_settings},"));
        let kept = home.run(&home.path, &["uninstall", "--json"]);
        assert_eq!(kept.code, 1, "{}{}", kept.stdout, kept.stderr);
        let json = kept.json();
        assert_eq!(json["ok"], false);
        assert_eq!(json["daemon"], true);
        let checkout_path = checkout.root.display().to_string();
        assert_eq!(json["hooks"].as_array().unwrap().len(), 1, "{json}");
        assert_eq!(json["hooks"][0]["checkout"], checkout_path.as_str());
        assert_eq!(json["hooks"][0]["provider"], "claude");
        assert!(json["hooks"][0]["error"].is_string(), "{json}");
        assert_eq!(json.get("removed"), None);
        assert!(home.pinned().is_file());
        let again = home.run(&home.path, &["uninstall"]);
        assert_eq!(again.code, 1, "{}{}", again.stdout, again.stderr);
        assert_eq!(
            again.stdout,
            format!(
                "Couldn't remove the claude prompt hook in {checkout_path}: The provider's local hook file contains invalid JSON.\n\
                 The pinned copy stays while these run it. Run thencee uninstall again to finish.\n"
            )
        );

        checkout.write(CLAUDE_FILE, &settings);
        let finished = home.run(&home.path, &["uninstall", "--json"]);
        assert_eq!(finished.code, 0, "{}{}", finished.stdout, finished.stderr);
        assert_eq!(finished.json()["daemon"], false);
        assert_eq!(finished.json()["hooks"].as_array().unwrap().len(), 1);
        assert_eq!(finished.json()["hooks"][0]["error"], Value::Null);
        assert_eq!(finished.json()["removed"], true);
        assert!(!home.state("bin").exists());
        // npm's hook is left as it was.
        assert_eq!(npms.read(CLAUDE_FILE), format!("{npm_settings},"));
    }

    fn pin_version(home: &Home) -> Value {
        home.read_state("bin/version.json")["thencee"]["version"].clone()
    }

    #[test]
    fn hook_install_pins_nothing_when_it_refuses() {
        let server = service();
        let home = Home::new();
        let checkout = Checkout::new("work", None);
        home.sign_in(
            &server.origin,
            json!({"projectIds":[PROJECT],"kinds":["memory"]}),
        );
        let link = home.run(&checkout.root, &["link", "--project", PROJECT]);
        assert_eq!(link.code, 0, "{}{}", link.stdout, link.stderr);
        checkout.write(
            CLAUDE_FILE,
            &json!({"hooks":{"UserPromptSubmit":[{"hooks":[{"type":"command",
                "command":"'/Applications/Orka.app/Contents/MacOS/Orka' --orka-hook claude"}]}]}})
            .to_string(),
        );
        home.run(&checkout.root, &["hook", "install", "claude", "--json"])
            .fails_with(
                "failed",
                "Orka already manages the prompt hook in this checkout.",
            );
        assert!(!home.state("bin").exists());
    }
}
