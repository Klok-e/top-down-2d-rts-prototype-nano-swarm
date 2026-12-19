//! The agent control transport. A game reads connection requests from its control FIFO. Each
//! request names a FIFO pair that the client created: the game reads newline-delimited JSON
//! requests from the first and writes responses to the second. FIFOs work where Unix sockets
//! and shared loopback networking are unavailable, such as between separately sandboxed
//! commands.

use std::{
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::{self, BufReader, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        io::AsRawFd,
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::RecvTimeoutError,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use bevy::prelude::*;
use serde::Deserialize;

use super::{
    AgentCommand, AgentControlCorePlugin, AgentControlHandle, AgentResponse,
    AgentScreenshotDirectory, AgentSubmitError, CONTROL_RESPONSE_POLL_DURATION,
    IncomingControlLine, MAX_CONTROL_LINE_DURATION, MAX_CONTROL_RESPONSE_DURATION,
    MAX_REQUEST_BYTES, ProtocolError, extract_request_id, parse_request_line, read_control_line,
};

/// Connection requests must fit in one atomic FIFO write so concurrent clients cannot interleave.
const MAX_CONNECT_REQUEST_BYTES: usize = libc::PIPE_BUF;
/// How long a client may take to open its response FIFO after sending its connection request.
const CLIENT_OPEN_DEADLINE: Duration = Duration::from_secs(5);
const CLIENT_IO_POLL_DURATION: Duration = Duration::from_millis(100);
/// How long a client may leave a response unread before the game disconnects it.
const RESPONSE_WRITE_DEADLINE: Duration = Duration::from_secs(30);
const IDLE_POLL_DURATION: Duration = Duration::from_millis(10);

#[derive(Debug, Clone)]
pub struct AgentControlConfig {
    pub control_path: PathBuf,
    pub screenshot_directory: PathBuf,
}

impl AgentControlConfig {
    pub fn at_control_path(control_path: PathBuf) -> Self {
        let screenshot_directory = control_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("screenshots");
        Self {
            control_path,
            screenshot_directory,
        }
    }

    pub fn from_environment() -> Result<Self, AgentControlServerError> {
        let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .ok_or(AgentControlServerError::MissingRuntimeDirectory)?;
        Ok(Self::at_control_path(
            runtime_dir.join("nano-swarm/control.fifo"),
        ))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AgentControlServerError {
    #[error("XDG_RUNTIME_DIR is required for the agent control interface")]
    MissingRuntimeDirectory,
    #[error("control FIFO path has no parent directory: {0}")]
    MissingParent(PathBuf),
    #[error("control FIFO parent is not a secure directory: {0}")]
    UnsafeParent(PathBuf),
    #[error("refusing to replace a control path that is not a FIFO: {0}")]
    UnexpectedControlPath(PathBuf),
    #[error("another nano-swarm control server is active at {0}")]
    ControlInUse(PathBuf),
    #[error("{action} {}: {source}", path.display())]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// Removes the control FIFO on drop unless another file has replaced it.
struct ControlFifoGuard {
    path: PathBuf,
    device: u64,
    inode: u64,
}

impl Drop for ControlFifoGuard {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.path).is_ok_and(|metadata| {
            metadata.file_type().is_fifo()
                && metadata.dev() == self.device
                && metadata.ino() == self.inode
        }) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// The server's end of the control FIFO. The game holds a writer of its own so reads report an
/// empty FIFO instead of end-of-file while no client is writing.
struct ControlFifo {
    reader: File,
    _writer: File,
}

pub struct AgentControlPlugin {
    control_fifo: Mutex<Option<ControlFifo>>,
    fifo_guard: Mutex<Option<ControlFifoGuard>>,
    lifecycle_lock: Mutex<Option<File>>,
    screenshot_directory: PathBuf,
}

impl AgentControlPlugin {
    pub fn bind(config: AgentControlConfig) -> Result<Self, AgentControlServerError> {
        let path = &config.control_path;
        prepare_control_parent(path)?;
        let lifecycle_lock = acquire_control_lock(path)?;
        // The FIFO is opened under a staging name and then renamed into place, so a client never
        // finds the control path before the game is reading it.
        let staging = staging_path(path);
        remove_stale_control_fifo(path)?;
        remove_stale_control_fifo(&staging)?;
        create_fifo(&staging)?;
        let staging = staging.as_path();
        let io_error = |action| {
            move |source| {
                let _ = fs::remove_file(staging);
                AgentControlServerError::Io {
                    action,
                    path: path.clone(),
                    source,
                }
            }
        };
        let reader =
            open_nonblocking(staging, libc::O_RDONLY).map_err(io_error("open control FIFO"))?;
        let writer = open_nonblocking(staging, libc::O_WRONLY)
            .map_err(io_error("hold control FIFO open"))?;
        let metadata = writer
            .metadata()
            .map_err(io_error("inspect control FIFO"))?;
        fs::rename(staging, path).map_err(io_error("publish control FIFO"))?;
        let fifo_guard = ControlFifoGuard {
            path: path.clone(),
            device: metadata.dev(),
            inode: metadata.ino(),
        };
        Ok(Self {
            control_fifo: Mutex::new(Some(ControlFifo {
                reader,
                _writer: writer,
            })),
            fifo_guard: Mutex::new(Some(fifo_guard)),
            lifecycle_lock: Mutex::new(Some(lifecycle_lock)),
            screenshot_directory: config.screenshot_directory,
        })
    }
}

impl Plugin for AgentControlPlugin {
    fn build(&self, app: &mut App) {
        let control_fifo = take_once(&self.control_fifo);
        let fifo_guard = take_once(&self.fifo_guard);
        let lifecycle_lock = take_once(&self.lifecycle_lock);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let (control, core_plugin) = AgentControlCorePlugin::channel(32);
        let worker = thread::Builder::new()
            .name("nano-swarm-agent-control".to_string())
            .spawn(move || run_control_worker(control_fifo, control, worker_stop))
            .expect("failed to spawn agent control worker");

        app.add_plugins(core_plugin)
            .insert_resource(AgentScreenshotDirectory(self.screenshot_directory.clone()))
            .insert_resource(AgentControlServer {
                stop,
                worker: Mutex::new(Some(worker)),
                _fifo_guard: fifo_guard,
                _lifecycle_lock: lifecycle_lock,
            });
    }
}

fn take_once<T>(slot: &Mutex<Option<T>>) -> T {
    slot.lock()
        .expect("agent control plugin state poisoned")
        .take()
        .expect("agent control plugin can only be added once")
}

#[derive(Resource)]
struct AgentControlServer {
    stop: Arc<AtomicBool>,
    worker: Mutex<Option<JoinHandle<()>>>,
    _fifo_guard: ControlFifoGuard,
    _lifecycle_lock: File,
}

impl Drop for AgentControlServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self
            .worker
            .lock()
            .expect("agent control worker lock poisoned")
            .take()
        {
            let _ = worker.join();
        }
    }
}

fn current_user() -> u32 {
    // SAFETY: `geteuid` has no preconditions and does not dereference pointers.
    unsafe { libc::geteuid() }
}

fn prepare_control_parent(control_path: &Path) -> Result<(), AgentControlServerError> {
    let parent = control_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| AgentControlServerError::MissingParent(control_path.to_path_buf()))?;
    let inspect_error = |source| AgentControlServerError::Io {
        action: "inspect control FIFO directory",
        path: parent.to_path_buf(),
        source,
    };
    match fs::symlink_metadata(parent) {
        Ok(_) => {}
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)
                .map_err(|source| AgentControlServerError::Io {
                    action: "create control FIFO directory",
                    path: parent.to_path_buf(),
                    source,
                })?;
        }
        Err(source) => return Err(inspect_error(source)),
    }
    let metadata = fs::symlink_metadata(parent).map_err(inspect_error)?;
    if metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || metadata.uid() != current_user()
        || metadata.permissions().mode() & 0o077 != 0
    {
        return Err(AgentControlServerError::UnsafeParent(parent.to_path_buf()));
    }
    Ok(())
}

/// A hidden, process-specific name beside the control FIFO, which no other server uses as its
/// control path.
fn staging_path(control_path: &Path) -> PathBuf {
    let name = control_path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    control_path.with_file_name(format!(".{name}.{}.staging", std::process::id()))
}

fn path_with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut extended = path.as_os_str().to_os_string();
    extended.push(suffix);
    PathBuf::from(extended)
}

fn acquire_control_lock(control_path: &Path) -> Result<File, AgentControlServerError> {
    let lock_path = path_with_suffix(control_path, ".lock");
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&lock_path)
        .map_err(|source| AgentControlServerError::Io {
            action: "open control lifecycle lock",
            path: lock_path.clone(),
            source,
        })?;
    fs::set_permissions(&lock_path, fs::Permissions::from_mode(0o600)).map_err(|source| {
        AgentControlServerError::Io {
            action: "set control lifecycle lock permissions",
            path: lock_path.clone(),
            source,
        }
    })?;
    // SAFETY: `file` owns a valid descriptor and `flock` does not dereference pointers.
    let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if result == 0 {
        return Ok(file);
    }
    let source = io::Error::last_os_error();
    if source.kind() == io::ErrorKind::WouldBlock {
        Err(AgentControlServerError::ControlInUse(
            control_path.to_path_buf(),
        ))
    } else {
        Err(AgentControlServerError::Io {
            action: "lock control lifecycle",
            path: lock_path,
            source,
        })
    }
}

/// Removes a FIFO left by a process that ended without cleanup. The caller holds the lifecycle
/// lock, so no live server owns it.
fn remove_stale_control_fifo(control_path: &Path) -> Result<(), AgentControlServerError> {
    let metadata = match fs::symlink_metadata(control_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(AgentControlServerError::Io {
                action: "inspect control FIFO",
                path: control_path.to_path_buf(),
                source,
            });
        }
    };
    if !metadata.file_type().is_fifo() {
        return Err(AgentControlServerError::UnexpectedControlPath(
            control_path.to_path_buf(),
        ));
    }
    fs::remove_file(control_path).map_err(|source| AgentControlServerError::Io {
        action: "remove stale control FIFO",
        path: control_path.to_path_buf(),
        source,
    })
}

fn create_fifo(path: &Path) -> Result<(), AgentControlServerError> {
    let error = |action, source| AgentControlServerError::Io {
        action,
        path: path.to_path_buf(),
        source,
    };
    let c_path = CString::new(path.as_os_str().as_bytes())
        .map_err(|source| error("create control FIFO", io::Error::other(source)))?;
    // SAFETY: `c_path` is a valid NUL-terminated string for the duration of the call.
    if unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) } != 0 {
        return Err(error("create control FIFO", io::Error::last_os_error()));
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|source| {
        let _ = fs::remove_file(path);
        error("set control FIFO permissions", source)
    })
}

fn open_nonblocking(path: &Path, access: libc::c_int) -> io::Result<File> {
    let mut options = OpenOptions::new();
    match access {
        libc::O_WRONLY => options.write(true),
        _ => options.read(true),
    };
    options
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
}

fn run_control_worker(
    control_fifo: ControlFifo,
    control: AgentControlHandle,
    stop: Arc<AtomicBool>,
) {
    let mut reader = control_fifo.reader;
    let mut pending = Vec::new();
    let mut buffer = [0u8; MAX_CONNECT_REQUEST_BYTES];
    while !stop.load(Ordering::Acquire) {
        let read = match reader.read(&mut buffer) {
            Ok(0) => {
                thread::sleep(IDLE_POLL_DURATION);
                continue;
            }
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(IDLE_POLL_DURATION);
                continue;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        pending.extend_from_slice(&buffer[..read]);
        while let Some(newline) = pending.iter().position(|byte| *byte == b'\n') {
            let line = pending.drain(..=newline).collect::<Vec<_>>();
            if stop.load(Ordering::Acquire) {
                break;
            }
            if let Some(client) = parse_connect_request(&line[..newline])
                .and_then(|paths| connect_client(paths, &stop))
            {
                serve_control_client(client, &control, &stop);
            }
        }
        // A whole connection request is at most this long, so older bytes cannot belong to one.
        if let Some(excess) = pending.len().checked_sub(MAX_CONNECT_REQUEST_BYTES) {
            pending.drain(..excess);
        }
    }
}

/// Parses the connection request on a line. A client that stopped partway through its write
/// leaves a fragment that precedes the next client's request on the same line, so parsing is
/// retried from each later `{`.
fn parse_connect_request(line: &[u8]) -> Option<ClientFifoPaths> {
    line.iter()
        .enumerate()
        .filter(|(_, byte)| **byte == b'{')
        .find_map(|(start, _)| serde_json::from_slice::<ConnectRequest>(&line[start..]).ok())
        .map(|request| request.connect)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConnectRequest {
    connect: ClientFifoPaths,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientFifoPaths {
    requests: PathBuf,
    responses: PathBuf,
}

/// One client's FIFO pair. Both ends are nonblocking; reads and writes wait in short polls.
struct ClientChannel {
    requests: TimedFifo,
    responses: TimedFifo,
}

/// Opens the client's FIFO pair. The client opens its request FIFO for writing before its
/// response FIFO for reading, so once the response FIFO opens, end-of-file on the request FIFO
/// means the client closed it.
fn connect_client(connect: ClientFifoPaths, stop: &AtomicBool) -> Option<ClientChannel> {
    let requests = open_client_fifo(&connect.requests, libc::O_RDONLY).ok()?;
    let deadline = Instant::now() + CLIENT_OPEN_DEADLINE;
    let responses = loop {
        match open_client_fifo(&connect.responses, libc::O_WRONLY) {
            Ok(file) => break file,
            Err(error)
                if error.raw_os_error() == Some(libc::ENXIO)
                    && Instant::now() < deadline
                    && !stop.load(Ordering::Acquire) =>
            {
                thread::sleep(IDLE_POLL_DURATION);
            }
            Err(_) => return None,
        }
    };
    Some(ClientChannel {
        requests: TimedFifo(requests),
        responses: TimedFifo(responses),
    })
}

/// Opens a client-named path only if it is a FIFO owned by the current user.
fn open_client_fifo(path: &Path, access: libc::c_int) -> io::Result<File> {
    let named = fs::symlink_metadata(path)?;
    let file = open_nonblocking(path, access)?;
    let opened = file.metadata()?;
    if !opened.file_type().is_fifo()
        || opened.uid() != current_user()
        || (opened.dev(), opened.ino()) != (named.dev(), named.ino())
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "client path is not a FIFO owned by the current user",
        ));
    }
    Ok(file)
}

/// A nonblocking FIFO end whose reads and writes wait at most one poll interval, like a socket
/// with read and write timeouts.
struct TimedFifo(File);

impl TimedFifo {
    fn wait(&self, events: libc::c_short) -> io::Result<()> {
        let mut descriptor = libc::pollfd {
            fd: self.0.as_raw_fd(),
            events,
            revents: 0,
        };
        let timeout = CLIENT_IO_POLL_DURATION.as_millis() as libc::c_int;
        // SAFETY: `descriptor` is valid for one entry for the duration of this call.
        match unsafe { libc::poll(&mut descriptor, 1, timeout) } {
            0 => Err(io::ErrorKind::TimedOut.into()),
            result if result < 0 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        }
    }

    /// Whether the client has closed its response FIFO. A client that only closed its request
    /// FIFO is still waiting for responses.
    fn reader_gone(&self) -> bool {
        let mut descriptor = libc::pollfd {
            fd: self.0.as_raw_fd(),
            events: libc::POLLOUT,
            revents: 0,
        };
        // SAFETY: `descriptor` is valid for one entry for the duration of this call.
        let result = unsafe { libc::poll(&mut descriptor, 1, 0) };
        if result < 0 {
            return io::Error::last_os_error().kind() != io::ErrorKind::Interrupted;
        }
        result > 0 && descriptor.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0
    }
}

impl Read for TimedFifo {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.wait(libc::POLLIN)?;
        self.0.read(buffer)
    }
}

impl TimedFifo {
    /// Writes all of `bytes`, waiting while the client drains the FIFO, until the client
    /// disconnects, the server stops, or `RESPONSE_WRITE_DEADLINE` passes.
    fn write_all_bounded(&mut self, mut bytes: &[u8], stop: &AtomicBool) -> io::Result<()> {
        let deadline = Instant::now() + RESPONSE_WRITE_DEADLINE;
        while !bytes.is_empty() {
            if Instant::now() >= deadline || stop.load(Ordering::Acquire) {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let written = self.wait(libc::POLLOUT).and_then(|()| self.0.write(bytes));
            match written {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(written) => bytes = &bytes[written..],
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::TimedOut
                            | io::ErrorKind::WouldBlock
                            | io::ErrorKind::Interrupted
                    ) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

fn serve_control_client(client: ClientChannel, control: &AgentControlHandle, stop: &AtomicBool) {
    let ClientChannel {
        requests,
        mut responses,
    } = client;
    let mut reader = BufReader::new(requests);

    while !stop.load(Ordering::Acquire) {
        let line = match read_control_line(
            &mut reader,
            stop,
            Instant::now() + MAX_CONTROL_LINE_DURATION,
            Instant::now,
        ) {
            Ok(IncomingControlLine::Data(line)) => line,
            Ok(IncomingControlLine::TooLarge) => {
                let error = ProtocolError::RequestTooLarge {
                    limit: MAX_REQUEST_BYTES,
                };
                let response = AgentResponse::failure_with_optional_id(
                    None,
                    control.clock(),
                    error.response_code(),
                    error.to_string(),
                );
                if write_control_response(&mut responses, &response, stop).is_err() {
                    return;
                }
                continue;
            }
            Ok(IncomingControlLine::Eof) | Err(_) => return,
        };
        let request = match parse_request_line(&line) {
            Ok(request) => request,
            Err(error) => {
                let response = AgentResponse::failure_with_optional_id(
                    extract_request_id(&line),
                    control.clock(),
                    error.response_code(),
                    error.to_string(),
                );
                if write_control_response(&mut responses, &response, stop).is_err() {
                    return;
                }
                continue;
            }
        };
        let request_id = request.id.clone();
        let cancellable = matches!(
            &request.command,
            AgentCommand::FrameWait { .. } | AgentCommand::ScreenshotCapture { .. }
        );
        let submitted = match control.submit_cancellable(request) {
            Ok(submitted) => submitted,
            Err(error) => {
                let code = match error {
                    AgentSubmitError::QueueFull => "queue_full",
                    AgentSubmitError::Disconnected => "runtime_unavailable",
                };
                let response = AgentResponse::failure_with_optional_id(
                    Some(request_id),
                    control.clock(),
                    code,
                    error.to_string(),
                );
                if write_control_response(&mut responses, &response, stop).is_err() {
                    return;
                }
                if matches!(error, AgentSubmitError::Disconnected) {
                    return;
                }
                continue;
            }
        };
        let response_started = Instant::now();
        let response = loop {
            match submitted
                .response
                .recv_timeout(CONTROL_RESPONSE_POLL_DURATION)
            {
                Ok(response) => break response,
                Err(RecvTimeoutError::Timeout) if stop.load(Ordering::Acquire) => return,
                Err(RecvTimeoutError::Timeout) if responses.reader_gone() => {
                    if cancellable {
                        submitted.cancellation.cancel();
                    }
                    return;
                }
                Err(RecvTimeoutError::Timeout)
                    if response_started.elapsed() >= MAX_CONTROL_RESPONSE_DURATION =>
                {
                    if cancellable {
                        submitted.cancellation.cancel();
                    }
                    break AgentResponse::failure_with_optional_id(
                        Some(request_id),
                        control.clock(),
                        "request_timeout",
                        "control request exceeded the server response deadline",
                    );
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        };
        if write_control_response(&mut responses, &response, stop).is_err() {
            return;
        }
    }
}

fn write_control_response(
    responses: &mut TimedFifo,
    response: &AgentResponse,
    stop: &AtomicBool,
) -> io::Result<()> {
    let mut line = serde_json::to_vec(response).map_err(io::Error::other)?;
    line.push(b'\n');
    responses.write_all_bounded(&line, stop)
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader, Write},
        sync::{
            atomic::{AtomicU64, Ordering},
            mpsc::sync_channel,
        },
        thread,
    };

    use super::*;
    use crate::agent_control::PendingWaits;

    static NEXT_TEST_DIRECTORY: AtomicU64 = AtomicU64::new(0);

    fn test_directory(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "ctl-{tag}-{}-{}",
            std::process::id(),
            NEXT_TEST_DIRECTORY.fetch_add(1, Ordering::Relaxed)
        ))
    }

    fn remove_test_directory(directory: &Path) {
        std::fs::remove_file(directory.join("control.fifo.lock")).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }

    fn mkfifo(path: &Path) {
        let c_path = CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: `c_path` is a valid NUL-terminated string for the duration of the call.
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
    }

    fn bind_app(control_path: &Path) -> App {
        let mut app = App::new();
        app.add_plugins(
            AgentControlPlugin::bind(AgentControlConfig::at_control_path(
                control_path.to_path_buf(),
            ))
            .unwrap(),
        );
        app
    }

    /// A test client following the same protocol as `scripts/nano_swarm_control.py`.
    struct TestClient {
        directory: PathBuf,
        requests: Option<File>,
        responses: BufReader<File>,
    }

    impl TestClient {
        fn connect(control_path: &Path) -> Self {
            let directory = test_directory("client");
            std::fs::create_dir(&directory).unwrap();
            let requests_path = directory.join("requests");
            let responses_path = directory.join("responses");
            mkfifo(&requests_path);
            mkfifo(&responses_path);
            let line = serde_json::json!({"connect": {
                "requests": requests_path, "responses": responses_path,
            }});
            OpenOptions::new()
                .write(true)
                .open(control_path)
                .unwrap()
                .write_all(format!("{line}\n").as_bytes())
                .unwrap();
            // Blocking opens: each waits for the server to open the other end.
            let requests = OpenOptions::new().write(true).open(&requests_path).unwrap();
            let responses = File::open(&responses_path).unwrap();
            Self {
                directory,
                requests: Some(requests),
                responses: BufReader::new(responses),
            }
        }

        fn send(&mut self, line: &str) {
            let requests = self.requests.as_mut().unwrap();
            requests.write_all(line.as_bytes()).unwrap();
        }

        fn close_requests(&mut self) {
            self.requests = None;
        }

        fn read_response(&mut self) -> serde_json::Value {
            let mut response = String::new();
            self.responses.read_line(&mut response).unwrap();
            serde_json::from_str(&response).unwrap()
        }
    }

    impl Drop for TestClient {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.directory);
        }
    }

    fn update_until(app: &mut App, done: impl Fn() -> bool, updates: usize) {
        for _ in 0..updates {
            app.update();
            if done() {
                return;
            }
            thread::yield_now();
        }
    }

    #[test]
    fn insecure_existing_parent_is_rejected_without_changing_permissions() {
        let directory = test_directory("p");
        std::fs::create_dir(&directory).unwrap();
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o755)).unwrap();

        let result = prepare_control_parent(&directory.join("control.fifo"));
        let mode = std::fs::metadata(&directory).unwrap().permissions().mode() & 0o777;
        std::fs::remove_dir(&directory).unwrap();

        assert!(
            matches!(
                &result,
                Err(AgentControlServerError::UnsafeParent(path)) if path == &directory
            ),
            "unexpected parent validation result: {result:?}"
        );
        assert_eq!(mode, 0o755);
    }

    #[test]
    fn control_fifo_is_owner_only_and_removed_with_the_app() {
        let directory = test_directory("c");
        let control_path = directory.join("control.fifo");
        {
            let _app = bind_app(&control_path);
            let metadata = std::fs::metadata(&control_path).unwrap();
            assert!(metadata.file_type().is_fifo());
            assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
        }

        assert!(!control_path.exists());
        remove_test_directory(&directory);
    }

    #[test]
    fn lifecycle_lock_serializes_stale_fifo_replacement() {
        let directory = test_directory("l");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
        let control_path = directory.join("control.fifo");
        mkfifo(&control_path);

        let first =
            AgentControlPlugin::bind(AgentControlConfig::at_control_path(control_path.clone()))
                .unwrap();
        let second =
            AgentControlPlugin::bind(AgentControlConfig::at_control_path(control_path.clone()));

        assert!(matches!(
            second,
            Err(AgentControlServerError::ControlInUse(path)) if path == control_path
        ));
        drop(first);
        assert!(!control_path.exists());
        remove_test_directory(&directory);
    }

    #[test]
    fn non_fifo_control_path_is_not_replaced() {
        let directory = test_directory("n");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
        let control_path = directory.join("control.fifo");
        std::fs::write(&control_path, b"keep").unwrap();

        let result =
            AgentControlPlugin::bind(AgentControlConfig::at_control_path(control_path.clone()));

        assert!(matches!(
            result,
            Err(AgentControlServerError::UnexpectedControlPath(path)) if path == control_path
        ));
        assert_eq!(std::fs::read(&control_path).unwrap(), b"keep");
        std::fs::remove_file(&control_path).unwrap();
        remove_test_directory(&directory);
    }

    #[test]
    fn shutdown_survives_unlinked_fifo_without_removing_replacement() {
        let directory = test_directory("r");
        let control_path = directory.join("control.fifo");
        let app = bind_app(&control_path);

        std::fs::remove_file(&control_path).unwrap();
        std::fs::write(&control_path, b"replacement").unwrap();
        drop(app);

        assert!(control_path.exists());
        std::fs::remove_file(&control_path).unwrap();
        remove_test_directory(&directory);
    }

    #[test]
    fn client_paths_must_be_fifos() {
        let directory = test_directory("f");
        std::fs::create_dir(&directory).unwrap();
        let regular = directory.join("regular");
        std::fs::write(&regular, b"").unwrap();

        let error = open_client_fifo(&regular, libc::O_WRONLY).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn fifo_pair_round_trips_ndjson_with_request_id_and_clock() {
        let directory = test_directory("rt");
        let control_path = directory.join("control.fifo");
        let mut app = bind_app(&control_path);

        let client_control = control_path.clone();
        let client = thread::spawn(move || {
            let mut client = TestClient::connect(&client_control);
            client.send("{\"id\":42,\"method\":\"session.hello\"}\n");
            client.read_response()
        });
        update_until(&mut app, || client.is_finished(), 10_000);
        assert!(client.is_finished(), "control response did not complete");
        let response = client.join().unwrap();

        assert_eq!(response["id"], 42);
        assert_eq!(response["ok"], true);
        assert!(response["frame"].is_u64());
        assert!(response["fixed_tick"].is_u64());
        assert_eq!(response["result"]["protocol_version"], 13);

        drop(app);
        remove_test_directory(&directory);
    }

    #[test]
    fn disconnected_wait_client_does_not_block_the_next_client() {
        let directory = test_directory("x");
        let control_path = directory.join("control.fifo");
        let mut app = bind_app(&control_path);

        let abandoned_control = control_path.clone();
        let abandoned = thread::spawn(move || {
            let mut client = TestClient::connect(&abandoned_control);
            let pipelined_id = "x".repeat(16 * 1024);
            client.send(&format!(
                "{{\"id\":51,\"method\":\"frame.wait\",\"params\":{{\"fixed_ticks\":10000}}}}\n{{\"id\":\"{pipelined_id}\",\"method\":\"session.hello\"}}\n"
            ));
        });
        update_until(&mut app, || abandoned.is_finished(), 10_000);
        abandoned.join().unwrap();

        let next_control = control_path.clone();
        let next_client = thread::spawn(move || {
            let mut client = TestClient::connect(&next_control);
            client.send("{\"id\":52,\"method\":\"session.hello\"}\n");
            client.read_response()
        });
        update_until(&mut app, || next_client.is_finished(), 20_000);
        assert!(next_client.is_finished(), "next client remained blocked");
        let response = next_client.join().unwrap();
        assert_eq!(response["id"], 52);
        assert_eq!(response["ok"], true);
        for _ in 0..3 {
            app.update();
        }
        assert!(app.world().resource::<PendingWaits>().0.is_empty());

        drop(app);
        remove_test_directory(&directory);
    }

    #[test]
    fn connect_request_after_an_abandoned_fragment_is_still_parsed() {
        let line =
            br#"{"connect":{"requests":"/a","resp{"connect":{"requests":"/b","responses":"/c"}}"#;

        let paths = parse_connect_request(line).unwrap();

        assert_eq!(paths.requests, Path::new("/b"));
        assert_eq!(paths.responses, Path::new("/c"));
        assert!(parse_connect_request(b"not a request").is_none());
        let spaced =
            parse_connect_request(br#" { "connect" : { "requests" : "/d", "responses" : "/e" } }"#)
                .unwrap();
        assert_eq!(spaced.requests, Path::new("/d"));
    }

    #[test]
    fn client_after_an_abandoned_fragment_is_served() {
        let directory = test_directory("ab");
        let control_path = directory.join("control.fifo");
        let mut app = bind_app(&control_path);
        OpenOptions::new()
            .write(true)
            .open(&control_path)
            .unwrap()
            .write_all(br#"{"connect":{"requests":"/nowhere"#)
            .unwrap();

        let client_control = control_path.clone();
        let client = thread::spawn(move || {
            let mut client = TestClient::connect(&client_control);
            client.send("{\"id\":54,\"method\":\"session.hello\"}\n");
            client.read_response()
        });
        update_until(&mut app, || client.is_finished(), 10_000);
        assert!(
            client.is_finished(),
            "client after a fragment remained blocked"
        );
        assert_eq!(client.join().unwrap()["id"], 54);

        drop(app);
        remove_test_directory(&directory);
    }

    #[test]
    fn response_larger_than_the_fifo_survives_a_paused_reader() {
        let directory = test_directory("w");
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("responses");
        mkfifo(&path);
        let reader = open_nonblocking(&path, libc::O_RDONLY).unwrap();
        let mut writer = TimedFifo(open_nonblocking(&path, libc::O_WRONLY).unwrap());
        let response = vec![b'x'; 1 << 20];

        let drain = thread::spawn(move || {
            thread::sleep(std::time::Duration::from_millis(300));
            let mut reader = TimedFifo(reader);
            let mut received = 0;
            let mut buffer = [0u8; 65536];
            while received < 1 << 20 {
                match reader.read(&mut buffer) {
                    Ok(read) => received += read,
                    Err(error) if error.kind() == io::ErrorKind::TimedOut => {}
                    Err(error) => panic!("{error}"),
                }
            }
            received
        });
        writer
            .write_all_bounded(&response, &AtomicBool::new(false))
            .unwrap();

        assert_eq!(drain.join().unwrap(), 1 << 20);
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn disconnect_probe_distinguishes_closed_requests_from_closed_responses() {
        let directory = test_directory("d");
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("responses");
        mkfifo(&path);

        let client_reader = open_nonblocking(&path, libc::O_RDONLY).unwrap();
        let server_writer = TimedFifo(open_nonblocking(&path, libc::O_WRONLY).unwrap());
        assert!(!server_writer.reader_gone());
        drop(client_reader);
        assert!(server_writer.reader_gone());

        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn client_that_closed_its_requests_receives_its_response() {
        let directory = test_directory("hc");
        let control_path = directory.join("control.fifo");
        let mut app = bind_app(&control_path);

        let (request_ready_tx, request_ready_rx) = sync_channel(0);
        let client_control = control_path.clone();
        let client = thread::spawn(move || {
            let mut client = TestClient::connect(&client_control);
            client.send("{\"id\":53,\"method\":\"frame.wait\",\"params\":{\"frames\":2}}\n");
            client.close_requests();
            request_ready_tx.send(()).unwrap();
            client.read_response()
        });
        update_until(&mut app, || request_ready_rx.try_recv().is_ok(), 10_000);
        update_until(&mut app, || client.is_finished(), 20_000);
        assert!(client.is_finished(), "client remained blocked");
        let response = client.join().expect("client thread panicked");
        assert_eq!(response["id"], 53);
        assert_eq!(response["ok"], true);

        drop(app);
        remove_test_directory(&directory);
    }
}
