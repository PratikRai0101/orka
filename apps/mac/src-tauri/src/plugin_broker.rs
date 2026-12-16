use crate::{
    db::{self, Result},
    plugin_connection, plugin_mcp,
    plugin_process::Peer,
};
use fs2::FileExt;
use serde_json::{json, Value};
use std::{
    fs,
    io::{ErrorKind, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

const RESPONSE_LIMIT: usize = 16_000_000;
pub(crate) const UNAVAILABLE: &str = "Thencee desktop is unavailable. Open Thencee and try again.";
/// The broker's answer when it already serves as many requests as it takes at
/// once. The helper tries again later.
pub(crate) const FULL: &str = "Thencee is busy with other assistant requests. Try again shortly.";
/// A connection that ended without an answer.
const CLOSED: &str = "Connector transport closed";

pub(crate) fn directory() -> Result<PathBuf> {
    let profile = db::root()?;
    Ok(PathBuf::from("/tmp").join(format!(
        "orka-connector-{}-{}",
        unsafe { libc::geteuid() },
        &db::digest(profile.to_string_lossy().as_bytes())[..24]
    )))
}
fn secure_directory(create: bool) -> Result<PathBuf> {
    let path = directory()?;
    if create {
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    let meta = fs::symlink_metadata(&path).map_err(|_| UNAVAILABLE)?;
    if !meta.is_dir()
        || meta.file_type().is_symlink()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o777 != 0o700
    {
        return Err("Unsafe Thencee connector directory".into());
    }
    Ok(path)
}
pub(crate) fn verify_peer(stream: &UnixStream) -> Result<()> {
    #[cfg(target_os = "macos")]
    let uid = {
        let (mut uid, mut gid) = (0, 0);
        if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } != 0 {
            return Err("Cannot verify connector peer".into());
        }
        uid
    };
    #[cfg(target_os = "linux")]
    let uid = {
        let mut credentials: libc::ucred = unsafe { std::mem::zeroed() };
        let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        if unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut credentials as *mut libc::ucred).cast(),
                &mut length,
            )
        } != 0
        {
            return Err("Cannot verify connector peer".into());
        }
        credentials.uid
    };
    if uid != unsafe { libc::geteuid() } {
        return Err("Connector peer belongs to another user".into());
    }
    Ok(())
}
fn read_frame(stream: &mut UnixStream, limit: usize) -> Result<(Value, usize)> {
    let mut header = [0u8; 4];
    stream.read_exact(&mut header).map_err(|_| CLOSED)?;
    let len = u32::from_be_bytes(header) as usize;
    if len == 0 || len > limit {
        return Err("Invalid connector frame size".into());
    }
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body).map_err(|_| CLOSED)?;
    serde_json::from_slice(&body)
        .map(|value| (value, len))
        .map_err(|_| "Invalid connector message".into())
}

fn request_limit(request: &Value) -> usize {
    let tool = if request["operation"] == "call" {
        request["name"].as_str()
    } else {
        None
    };
    plugin_mcp::request_limit(tool)
}

fn read_request(stream: &mut UnixStream) -> Result<Value> {
    let (request, size) = read_frame(stream, plugin_mcp::MAX_REQUEST_SIZE)?;
    if size > request_limit(&request) {
        return Err("Invalid connector frame size".into());
    }
    Ok(request)
}

#[cfg(test)]
#[test]
fn request_frame_accepts_larger_browser_handoffs_only() {
    let regular = plugin_mcp::request_limit(None);
    let handoff = plugin_mcp::MAX_REQUEST_SIZE;
    for (operation, name, size, accepted) in [
        ("call", "list_handoffs", regular, true),
        ("call", "list_handoffs", regular + 1, false),
        ("initialize", "create_handoff", regular + 1, false),
        ("call", "create_handoff", handoff, true),
        ("call", "create_handoff", handoff + 1, false),
    ] {
        let (mut client, mut broker) = UnixStream::pair().unwrap();
        let mut request = json!({"operation":operation,"name":name,"arguments":{"title":""}});
        let empty_len = request.to_string().len();
        request["arguments"]["title"] = json!("a".repeat(size - empty_len));
        let bytes = serde_json::to_vec(&request).unwrap();
        assert_eq!(bytes.len(), size);
        let writer = std::thread::spawn(move || {
            client.write_all(&(size as u32).to_be_bytes()).unwrap();
            let _ = client.write_all(&bytes);
        });
        assert_eq!(
            read_request(&mut broker).is_ok(),
            accepted,
            "{operation} {name} {size}"
        );
        drop(broker);
        writer.join().unwrap();
    }
}
/// Encodes a value as a frame: its length, then its JSON.
fn encode(value: &Value, limit: usize) -> Result<Vec<u8>> {
    let mut frame = vec![0; 4];
    serde_json::to_writer(&mut frame, value).map_err(|e| e.to_string())?;
    let size = frame.len() - 4;
    if size > limit {
        return Err("Connector response exceeds size limit".into());
    }
    frame[..4].copy_from_slice(&(size as u32).to_be_bytes());
    Ok(frame)
}
fn write_frame(stream: &mut UnixStream, value: &Value, limit: usize) -> Result<()> {
    stream
        .write_all(&encode(value, limit)?)
        .map_err(|_| CLOSED.into())
}

pub(crate) struct Broker {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    path: PathBuf,
    _lock: fs::File,
}
impl Drop for Broker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = fs::remove_file(&self.path);
    }
}
pub(crate) fn start() -> Result<Broker> {
    let dir = secure_directory(true)?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(dir.join("owner.lock"))
        .map_err(|e| e.to_string())?;
    lock.try_lock_exclusive()
        .map_err(|_| "The Thencee desktop connector is already running")?;
    let path = dir.join("broker.sock");
    if path.exists() {
        fs::remove_file(&path).map_err(|e| e.to_string())?;
    }
    let listener =
        UnixListener::bind(&path).map_err(|e| format!("Cannot start desktop connector: {e}"))?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let stop = Arc::new(AtomicBool::new(false));
    let stopping = stop.clone();
    let active = Arc::new(AtomicUsize::new(0));
    let thread = std::thread::spawn(move || {
        while !stopping.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    if active.load(Ordering::SeqCst) >= 16 {
                        // Say so without reading the request, so the helper
                        // knows to try again.
                        let _ = write_frame(&mut stream, &json!({"error":FULL}), RESPONSE_LIMIT);
                        continue;
                    }
                    let Ok(peer) = Peer::read(&stream) else {
                        continue;
                    };
                    active.fetch_add(1, Ordering::SeqCst);
                    let active = active.clone();
                    std::thread::spawn(move || {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(35)));
                        let result = read_request(&mut stream).and_then(|request| {
                            tokio::runtime::Runtime::new()
                                .map_err(|e| e.to_string())?
                                .block_on(dispatch(&request, &peer))
                        });
                        let response = match result {
                            Ok(value) => json!({"value":value}),
                            Err(error) => json!({"error":error}),
                        };
                        if write_frame(&mut stream, &response, RESPONSE_LIMIT).is_err() {
                            let _ = write_frame(
                                &mut stream,
                                &json!({"error":"Connector response exceeds the supported size limit"}),
                                RESPONSE_LIMIT,
                            );
                        }
                        active.fetch_sub(1, Ordering::SeqCst);
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(30))
                }
                Err(_) => break,
            }
        }
    });
    Ok(Broker {
        stop,
        thread: Some(thread),
        path,
        _lock: lock,
    })
}

async fn dispatch(request: &Value, peer: &Peer) -> Result<Value> {
    if request["version"] != 1 {
        return Err("Unsupported connector transport".into());
    }
    let id = request["sessionId"]
        .as_str()
        .ok_or("Missing connector session")?;
    let secret = request["secret"]
        .as_str()
        .ok_or("Missing connector credential")?;
    if matches!(
        request["operation"].as_str(),
        Some("close" | "tools" | "call")
    ) {
        plugin_connection::identify_session(id, secret, peer)?;
    }
    match request["operation"].as_str().unwrap_or("") {
        "initialize" => {
            let result = plugin_connection::initialize_session(
                id,
                secret,
                request["clientName"].as_str().unwrap_or("Assistant"),
                peer,
                peer.verified_app(),
            )?;
            if result["raiseConsent"] == true {
                if let Ok(root) = db::root() {
                    let _ = db::atomic(&root.join("connector-focus"), b"");
                }
            }
            Ok(result)
        }
        "close" => plugin_connection::close_session(id, secret).map(|_| json!({})),
        "tools" => {
            plugin_connection::session_status(id, secret)?;
            Ok(plugin_mcp::tools())
        }
        "call" => {
            let name = request["name"].as_str().unwrap_or("");
            let result = plugin_mcp::call_session(id, secret, name, &request["arguments"]).await;
            if result.as_ref().is_ok_and(|value| value["isError"] != true) {
                crate::onboarding::agent_called(
                    name,
                    plugin_mcp::writes(name, &request["arguments"]),
                );
            }
            result
        }
        _ => Err("Unknown connector transport operation".into()),
    }
}
pub(crate) fn exchange(request: &Value) -> Result<Value> {
    let dir = secure_directory(false)?;
    let path = dir.join("broker.sock");
    let meta = fs::symlink_metadata(&path).map_err(|_| UNAVAILABLE)?;
    use std::os::unix::fs::FileTypeExt;
    if !meta.file_type().is_socket()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o777 != 0o600
    {
        return Err("Unsafe Thencee connector socket".into());
    }
    let stream = UnixStream::connect(path).map_err(|_| UNAVAILABLE)?;
    verify_peer(&stream)?;
    send(stream, request)
}

/// Sends a request on a connection to the broker and returns its answer.
fn send(mut stream: UnixStream, request: &Value) -> Result<Value> {
    let frame = encode(request, request_limit(request))?;
    // A full broker answers without reading the request and closes the
    // connection. macOS then refuses these timeouts, and sending fails, but
    // the answer can still be read.
    let open = stream
        .set_read_timeout(Some(Duration::from_secs(90)))
        .is_ok()
        && stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .is_ok();
    if open {
        if let Err(error) = stream.write_all(&frame) {
            // Only a closed connection can still hold an answer. A desktop
            // that stopped reading, so that sending timed out, won't answer.
            if !matches!(
                error.kind(),
                ErrorKind::BrokenPipe | ErrorKind::ConnectionReset
            ) {
                return Err(CLOSED.into());
            }
        }
    }
    let (response, _) = read_frame(&mut stream, RESPONSE_LIMIT)?;
    if let Some(error) = response["error"].as_str() {
        return Err(error.into());
    }
    response
        .get("value")
        .cloned()
        .ok_or("Invalid desktop connector response".into())
}

#[cfg(test)]
#[test]
fn a_closed_connection_still_gives_the_broker_answer() {
    let request = json!({"version":1,"operation":"initialize"});
    // A broker that closed without answering.
    let (helper, broker) = UnixStream::pair().unwrap();
    drop(broker);
    assert_eq!(send(helper, &request).unwrap_err(), CLOSED);
    // A full broker that answered and closed before the helper sent anything.
    let (helper, mut broker) = UnixStream::pair().unwrap();
    write_frame(&mut broker, &json!({"error":FULL}), RESPONSE_LIMIT).unwrap();
    drop(broker);
    assert_eq!(send(helper, &request).unwrap_err(), FULL);
}

#[cfg(test)]
#[test]
fn a_request_the_desktop_does_not_take_fails_without_waiting_for_an_answer() {
    // A desktop that stops reading makes sending time out. On a non-blocking
    // connection sending fails the same way at once, and an answer already
    // waiting shows whether the helper still waited for one.
    let (helper, mut broker) = UnixStream::pair().unwrap();
    write_frame(&mut broker, &json!({"value":"answered"}), RESPONSE_LIMIT).unwrap();
    helper.set_nonblocking(true).unwrap();
    let request = json!({"version":1,"operation":"initialize","clientName":"a".repeat(1_900_000)});
    assert_eq!(send(helper, &request), Err(CLOSED.into()));
    drop(broker);
}
