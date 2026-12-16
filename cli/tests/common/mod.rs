//! A local fake service and helpers to run the built `thencee` binary against it.

#![allow(dead_code)]

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

pub const CREDENTIAL: &str = "thencee_cli_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
pub const OTHER_CREDENTIAL: &str = "thencee_cli_BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
pub const TICKET: &str = "thencee_ticket_CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC";
pub const ACCOUNT: &str = "4e7d2c1b-0a9f-4e8d-b7c6-a5f4e3d2c1b0";

#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    pub target: String,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn path(&self) -> &str {
        self.target.split('?').next().unwrap_or_default()
    }

    pub fn query(&self, name: &str) -> Option<String> {
        self.target.split_once('?').and_then(|(_, query)| {
            query.split('&').find_map(|pair| {
                let (key, value) = pair.split_once('=')?;
                (key == name).then(|| value.to_owned())
            })
        })
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    pub fn bearer(&self) -> Option<&str> {
        self.headers
            .get("authorization")
            .and_then(|value| value.strip_prefix("Bearer "))
    }
}

pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
    /// Headers in place of the JSON content type.
    pub headers: Vec<(String, String)>,
}

impl Response {
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }
}

pub fn reply(status: u16, body: Value) -> Response {
    Response {
        status,
        body: body.to_string().into_bytes(),
        headers: Vec::new(),
    }
}

pub fn bytes(body: &[u8]) -> Response {
    Response {
        status: 200,
        body: body.to_vec(),
        headers: Vec::new(),
    }
}

type Handler = dyn Fn(&Request) -> Response + Send + Sync;

pub struct Server {
    pub origin: String,
    log: Arc<Mutex<Vec<Request>>>,
}

impl Server {
    pub fn start(handler: impl Fn(&Request) -> Response + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let log = Arc::new(Mutex::new(Vec::new()));
        let handler: Arc<Handler> = Arc::new(handler);
        let requests = log.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let handler = handler.clone();
                let requests = requests.clone();
                thread::spawn(move || serve(stream, handler.as_ref(), &requests));
            }
        });
        Self { origin, log }
    }

    pub fn requests(&self) -> Vec<Request> {
        self.log.lock().unwrap().clone()
    }

    pub fn find(&self, method: &str, path: &str) -> Vec<Request> {
        self.requests()
            .into_iter()
            .filter(|request| request.method == method && request.path() == path)
            .collect()
    }
}

fn serve(stream: TcpStream, handler: &Handler, log: &Mutex<Vec<Request>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let target = parts.next().unwrap_or_default().to_owned();
    let mut headers = HashMap::new();
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).unwrap();
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    let length = headers
        .get("content-length")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let request = Request {
        method,
        target,
        headers,
        body,
    };
    let response = handler(&request);
    log.lock().unwrap().push(request);
    let mut stream = stream;
    let headers: String = if response.headers.is_empty() {
        "Content-Type: application/json\r\n".into()
    } else {
        response
            .headers
            .iter()
            .map(|(name, value)| format!("{name}: {value}\r\n"))
            .collect()
    };
    let head = format!(
        "HTTP/1.1 {} Fake\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
        response.status,
        response.body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    // In pieces: Windows can refuse a single send of many megabytes, which
    // would cut the answer short.
    for piece in response.body.chunks(64 << 10) {
        if stream.write_all(piece).is_err() {
            return;
        }
    }
}

pub fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub struct Run {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Run {
    /// Checks a failure's `--json`: no `ok`, and the error's code and the
    /// start of its message.
    pub fn fails_with(&self, code: &str, message: &str) {
        let json = self.json();
        assert_eq!(json["ok"], false, "{json}");
        assert_eq!(json["error"]["code"], code, "{json}");
        assert!(
            json["error"]["message"]
                .as_str()
                .is_some_and(|text| text.starts_with(message)),
            "{json}"
        );
    }

    pub fn json(&self) -> Value {
        serde_json::from_str(&self.stdout)
            .unwrap_or_else(|_| panic!("not JSON: {}{}", self.stdout, self.stderr))
    }

    pub fn shows_no_secret(&self) {
        for secret in [CREDENTIAL, OTHER_CREDENTIAL] {
            assert!(!self.stdout.contains(secret), "{}", self.stdout);
            assert!(!self.stderr.contains(secret), "{}", self.stderr);
        }
    }
}

/// A canonical path in the form thencee uses: no `\\?\` prefix on Windows.
pub fn canonical(path: &Path) -> PathBuf {
    let path = fs::canonicalize(path).unwrap();
    match path.to_str().and_then(|text| text.strip_prefix(r"\\?\")) {
        Some(plain) if plain.as_bytes().get(1) == Some(&b':') => PathBuf::from(plain),
        _ => path,
    }
}

/// Variables that send every HTTPS request to a closed port on this machine,
/// so a run that reaches for Orka Cloud fails naming the address it tried,
/// and never leaves the machine.
pub const CLOSED_PROXY: [(&str, &str); 4] = [
    ("HTTPS_PROXY", "http://127.0.0.1:9"),
    ("https_proxy", "http://127.0.0.1:9"),
    ("NO_PROXY", ""),
    ("no_proxy", ""),
];

/// Keeps your proxy from a run of thencee, where it would stand between
/// thencee and the test's servers on this machine.
pub fn without_proxy(command: &mut Command) -> &mut Command {
    for proxy in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY"] {
        command.env_remove(proxy).env_remove(proxy.to_lowercase());
    }
    command
}

/// A throwaway home folder, used for `~`, `~/.thencee` and Git's own settings.
pub struct Home {
    pub path: PathBuf,
    _folder: tempfile::TempDir,
}

/// Stops each test before it runs anything when the thencee under test would
/// register background sync with the real launchd, systemd or Task Scheduler
/// and use your real home folder, as a release build or an older one does.
fn check_test_support() {
    static CHECKED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    CHECKED.get_or_init(|| {
        let home = tempfile::tempdir().unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_thencee"))
            .args(["daemon", "status", "--json"])
            .env("THENCEE_TEST_HOME", home.path())
            .env("HOME", home.path())
            .env("XDG_CONFIG_HOME", home.path().join(".config"))
            .env_remove("THENCEE_LAUNCHER")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let status: Value = serde_json::from_slice(&output.stdout).unwrap_or_default();
        assert_eq!(
            status["scheduler"], "recorded",
            "This thencee doesn't keep background sync in the test home: it would register it with your service manager. Run the tests with a debug build of this code.\n{output:?}"
        );
    });
}

impl Home {
    pub fn new() -> Self {
        check_test_support();
        let folder = tempfile::tempdir().unwrap();
        Self {
            path: canonical(folder.path()),
            _folder: folder,
        }
    }

    pub fn approve_fixture_script(
        &self,
        server: &str,
        project: &str,
        id: &str,
        path: &str,
        hash: &str,
        executable: bool,
    ) {
        let script = json!({(path):[hash, executable]});
        let fingerprint = digest(script.to_string().as_bytes());
        let key = json!([server, ACCOUNT, project, id, fingerprint, "approved"]);
        let dir = self.path.join(".thencee/skill-approvals");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(digest(key.to_string().as_bytes())), b"yes").unwrap();
    }

    pub fn run(&self, cwd: &Path, args: &[&str]) -> Run {
        self.run_with(cwd, args, &[])
    }

    /// thencee with `args` in `cwd`, with this home and none of your
    /// settings, and the `variables` set.
    pub fn command(&self, cwd: &Path, args: &[&str], variables: &[(&str, &str)]) -> Command {
        self.program(
            Path::new(env!("CARGO_BIN_EXE_thencee")),
            cwd,
            args,
            variables,
        )
    }

    /// As `command`, for another copy of thencee, such as the pinned one.
    pub fn program(
        &self,
        program: &Path,
        cwd: &Path,
        args: &[&str],
        variables: &[(&str, &str)],
    ) -> Command {
        let mut command = Command::new(program);
        command
            .args(args)
            .current_dir(cwd)
            .env("THENCEE_TEST_HOME", &self.path)
            .env("HOME", &self.path)
            .env("XDG_CONFIG_HOME", self.path.join(".config"))
            .env_remove("THENCEE_TOKEN")
            .env_remove("THENCEE_SERVER")
            .env_remove("THENCEE_TEST_LOCK_ERROR")
            .env_remove("THENCEE_TEST_STOP")
            .env_remove("THENCEE_TEST_MOVE")
            .env_remove("THENCEE_TEST_VERSION")
            .env_remove("THENCEE_TEST_HOLD_JOB")
            .env_remove("THENCEE_TEST_JOB_ERROR")
            .env_remove("THENCEE_LAUNCHER")
            .env_remove("CODEX_HOME")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CLAUDE_CODE_PROJECT_DIR_NAME");
        // The run gets none of your settings, and no browser of yours.
        command
            .env_remove("BROWSER")
            .env_remove("THENCEE_TEST_BROWSER")
            .env_remove("THENCEE_TEST_CREATE_ERROR");
        without_proxy(&mut command);
        for (name, value) in variables {
            command.env(name, value);
        }
        command
    }

    #[cfg(target_os = "linux")]
    pub fn run_terminal(&self, args: &[&str], input: &[u8]) -> Run {
        use std::{fs::File, os::fd::FromRawFd as _};

        let mut master = -1;
        let mut slave = -1;
        let opened = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        assert_eq!(opened, 0);
        let mut master = unsafe { File::from_raw_fd(master) };
        let slave = unsafe { File::from_raw_fd(slave) };
        let mut child = self
            .command(&self.path, args, &[])
            .stdin(Stdio::from(slave.try_clone().unwrap()))
            .stdout(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::from(slave))
            .spawn()
            .unwrap();
        master.write_all(input).unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() > deadline {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("thencee {args:?} didn't finish on the terminal");
            }
            thread::sleep(Duration::from_millis(10));
        };
        let mut output = String::new();
        // After the slave closes, a Linux pty can answer EIO instead of EOF.
        let _ = master.read_to_string(&mut output);
        Run {
            code: status.code().unwrap_or(1),
            stdout: output,
            stderr: String::new(),
        }
    }

    pub fn run_with(&self, cwd: &Path, args: &[&str], variables: &[(&str, &str)]) -> Run {
        finish(self.command(cwd, args, variables), args)
    }

    /// Runs `program`, another copy of thencee, as `run_with` runs thencee.
    pub fn run_program(&self, program: &Path, args: &[&str], variables: &[(&str, &str)]) -> Run {
        finish(self.program(program, &self.path, args, variables), args)
    }

    /// The pinned copy of thencee in this home.
    pub fn pinned(&self) -> PathBuf {
        self.state("bin").join(if cfg!(windows) {
            "thencee.exe"
        } else {
            "thencee"
        })
    }

    pub fn state(&self, name: &str) -> PathBuf {
        self.path.join(".thencee").join(name)
    }

    pub fn read_state(&self, name: &str) -> Value {
        serde_json::from_slice(&fs::read(self.state(name)).unwrap()).unwrap()
    }

    /// Signs in without a ticket: the state `thencee login` leaves behind.
    pub fn sign_in(&self, server: &str, grant: Value) {
        let folder = self.path.join(".thencee");
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join("config.json"),
            json!({"session":{"server":server,"accountId":ACCOUNT,"expiresAt":"2099-01-01T00:00:00Z","grant":grant,"store":"file","signedInAt":"2026-12-09T00:00:00Z"},"devices":{}}).to_string(),
        )
        .unwrap();
        fs::write(
            folder.join("credentials.json"),
            json!({"credential":CREDENTIAL,"server":server}).to_string(),
        )
        .unwrap();
    }

    /// Points the stored sign-in, credential and all, at another server.
    pub fn move_sign_in(&self, server: &str) {
        for (name, pointer) in [
            ("config.json", "/session/server"),
            ("credentials.json", "/server"),
        ] {
            let mut state = self.read_state(name);
            *state.pointer_mut(pointer).unwrap() = json!(server);
            fs::write(self.state(name), state.to_string()).unwrap();
        }
    }

    /// Makes the desktop app look installed.
    pub fn install_desktop(&self) {
        fs::create_dir_all(self.path.join("data/com.orka.v1")).unwrap();
    }
}

/// Waits for `command`, a run of thencee with `args`, and collects what it
/// printed. A run that blocks fails its test instead of hanging the suite.
fn finish(mut command: Command, args: &[&str]) -> Run {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let read = |mut pipe: Box<dyn Read + Send>| {
        thread::spawn(move || {
            let mut text = Vec::new();
            pipe.read_to_end(&mut text).unwrap();
            String::from_utf8_lossy(&text).into_owned()
        })
    };
    let stdout = read(Box::new(child.stdout.take().unwrap()));
    let stderr = read(Box::new(child.stderr.take().unwrap()));
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            child.kill().unwrap();
            panic!("thencee {args:?} didn't finish within a minute");
        }
        thread::sleep(Duration::from_millis(10));
    };
    Run {
        code: status.code().unwrap_or(-1),
        stdout: stdout.join().unwrap(),
        stderr: stderr.join().unwrap(),
    }
}

/// A Git checkout with an `origin` remote, in its own temporary folder.
pub struct Checkout {
    pub root: PathBuf,
    _folder: tempfile::TempDir,
}

impl Checkout {
    pub fn new(name: &str, remote: Option<&str>) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let root = canonical(folder.path()).join(name);
        fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "--quiet"]);
        if let Some(remote) = remote {
            git(&root, &["remote", "add", "origin", remote]);
        }
        Self {
            root,
            _folder: folder,
        }
    }

    pub fn write(&self, relative: &str, text: &str) {
        let path = self.root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    pub fn read(&self, relative: &str) -> String {
        fs::read_to_string(self.root.join(relative)).unwrap()
    }
}

/// Runs Git in `root` and returns what it printed.
pub fn git(root: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    let output = command
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

pub fn fixture(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

/// The desktop app's key for a Git remote (`discovery::key_for_remote`) for
/// already-normalized `host/path` text.
pub fn remote_key(normalized: &str) -> String {
    digest(format!("orka-remote-v1:{normalized}").as_bytes())
}
