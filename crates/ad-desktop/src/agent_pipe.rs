//! ADR-0085: the agent channel's named pipe. One background thread owns the
//! pipe: it accepts one client at a time, frames and checks its messages
//! with `ad_agent::Session`, answers what it can at once and hands every
//! tool request to AD's own thread ([`Event::Request`]). AD's answers come
//! back through [`Channel::send`].
//!
//! The pipe is `\\.\pipe\AssetDoctorRTPT-agent-<pid>`: the current user
//! (and SYSTEM) only, remote clients rejected, the first instance of its
//! name (nobody can take the name before AD), one client at a time.
use ad_agent::{
    framing::{FrameReader, encode},
    rpc::Id,
    session::{Request, Session},
    tools::Registry,
};
use serde_json::Value;
use std::sync::{Arc, mpsc};

/// What the pipe thread tells AD.
#[derive(Debug)]
pub enum Event {
    /// A client finished `initialize` (its name is shown to the owner).
    Connected {
        conn: u64,
        client: String,
        version: String,
        pid: u32,
    },
    /// A checked request for AD to answer with [`Channel::send`].
    Request { conn: u64, id: Id, request: Request },
    /// The connection ended; the reason goes to the journal.
    Closed { conn: u64, reason: String },
    /// The channel stopped on an error (the pipe could not be served).
    Failed(String),
}

enum Command {
    Send(u64, Value),
    Kick,
}

/// The running channel; dropping it stops the thread and closes the pipe.
pub struct Channel {
    events: mpsc::Receiver<Event>,
    commands: mpsc::Sender<Command>,
    #[cfg(windows)]
    signals: Arc<win::Signals>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// The pipe name of this AD process.
pub fn pipe_name() -> String {
    format!(r"\\.\pipe\AssetDoctorRTPT-agent-{}", std::process::id())
}

impl Channel {
    /// Creates the pipe (refused if the name is taken) and starts serving.
    #[cfg(windows)]
    pub fn start(
        name: String,
        registry: Arc<Registry>,
        ad_version: String,
        session: String,
    ) -> Result<Self, String> {
        let signals = Arc::new(win::Signals::new()?);
        let pipe = win::create(&name, &win::user_sddl()?)?;
        let (event_tx, events) = mpsc::channel();
        let (commands, command_rx) = mpsc::channel();
        let thread_signals = signals.clone();
        let thread = std::thread::Builder::new()
            .name("ad-agent-pipe".into())
            .spawn(move || {
                let server = win::Server {
                    pipe,
                    signals: thread_signals,
                    events: event_tx,
                    commands: command_rx,
                    registry,
                    ad_version,
                    session,
                };
                server.run();
            })
            .map_err(|e| format!("the agent channel thread did not start: {e}"))?;
        Ok(Self {
            events,
            commands,
            signals,
            thread: Some(thread),
        })
    }
    #[cfg(not(windows))]
    pub fn start(
        _name: String,
        _registry: Arc<Registry>,
        _ad_version: String,
        _session: String,
    ) -> Result<Self, String> {
        Err("the agent channel needs Windows named pipes".into())
    }
    /// Everything the thread reported since the last call.
    pub fn poll(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }
    /// Writes a message to connection `conn` (dropped if it has ended).
    pub fn send(&self, conn: u64, message: Value) {
        if self.commands.send(Command::Send(conn, message)).is_ok() {
            self.wake();
        }
    }
    /// The owner's «Отключить»: ends the current connection.
    pub fn kick(&self) {
        if self.commands.send(Command::Kick).is_ok() {
            self.wake();
        }
    }
    fn wake(&self) {
        #[cfg(windows)]
        self.signals.wake();
    }
}
impl Drop for Channel {
    fn drop(&mut self) {
        #[cfg(windows)]
        self.signals.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Reads frames, answers through the session and reports what AD must do.
/// Returns the reason to close, if any.
struct Conversation {
    conn: u64,
    session: Session,
    reader: FrameReader,
    announced: bool,
    pid: u32,
}
impl Conversation {
    fn on_bytes(
        &mut self,
        bytes: &[u8],
        events: &mpsc::Sender<Event>,
        write: &mut dyn FnMut(&[u8]) -> Result<(), String>,
    ) -> Option<String> {
        self.reader.push(bytes);
        while let Some(frame) = self.reader.next_frame() {
            let outcome = self.session.on_frame(frame);
            if let Some(reply) = outcome.reply
                && let Err(error) = write(&encode(&reply))
            {
                return Some(error);
            }
            if !self.announced
                && let Some((client, version)) = self.session.client()
            {
                self.announced = true;
                let _ = events.send(Event::Connected {
                    conn: self.conn,
                    client: client.to_owned(),
                    version: version.to_owned(),
                    pid: self.pid,
                });
            }
            if let Some((id, request)) = outcome.dispatch {
                let _ = events.send(Event::Request {
                    conn: self.conn,
                    id,
                    request,
                });
            }
            if let Some(reason) = outcome.close {
                return Some(reason);
            }
        }
        None
    }
}

#[cfg(windows)]
mod win {
    use super::{Command, Conversation, Event};
    use ad_agent::{framing::FrameReader, session::Session, tools::Registry};
    use std::sync::{Arc, mpsc};
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, GetLastError, HANDLE,
        INVALID_HANDLE_VALUE, LocalFree, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX, ReadFile,
        WriteFile,
    };
    use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
        PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    use windows_sys::Win32::System::Threading::{
        CreateEventW, GetCurrentProcess, INFINITE, OpenProcessToken, SetEvent,
        WaitForMultipleObjects,
    };

    const BUFFER: usize = 64 << 10;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }
    fn last_error(what: &str) -> String {
        // SAFETY: GetLastError only reads this thread's error code.
        format!("{what}: Windows error {}", unsafe { GetLastError() })
    }

    /// A handle closed on drop.
    pub struct Owned(pub HANDLE);
    impl Drop for Owned {
        fn drop(&mut self) {
            if self.0 != 0 && self.0 != INVALID_HANDLE_VALUE {
                // SAFETY: the handle is owned here and closed exactly once.
                unsafe { CloseHandle(self.0) };
            }
        }
    }
    fn event(manual: bool) -> Result<Owned, String> {
        // SAFETY: no attributes, no name; the result is checked.
        let handle =
            unsafe { CreateEventW(std::ptr::null(), i32::from(manual), 0, std::ptr::null()) };
        if handle == 0 {
            return Err(last_error("CreateEventW"));
        }
        Ok(Owned(handle))
    }

    /// Stop (manual reset, stays set) and wake (auto reset: new commands).
    pub struct Signals {
        stop: Owned,
        wake: Owned,
    }
    impl Signals {
        pub fn new() -> Result<Self, String> {
            Ok(Self {
                stop: event(true)?,
                wake: event(false)?,
            })
        }
        pub fn stop(&self) {
            // SAFETY: a valid event handle owned by `self`.
            unsafe { SetEvent(self.stop.0) };
        }
        pub fn wake(&self) {
            // SAFETY: a valid event handle owned by `self`.
            unsafe { SetEvent(self.wake.0) };
        }
    }

    /// The DACL: full access for the current user and SYSTEM, nobody else.
    pub fn user_sddl() -> Result<String, String> {
        let mut token: HANDLE = 0;
        // SAFETY: the pseudo handle of this process; `token` receives a
        // handle that `Owned` closes.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(last_error("OpenProcessToken"));
        }
        let token = Owned(token);
        let mut length = 0u32;
        // SAFETY: a size query with no buffer; it fails and sets `length`.
        unsafe { GetTokenInformation(token.0, TokenUser, std::ptr::null_mut(), 0, &mut length) };
        if length == 0 {
            return Err(last_error("GetTokenInformation (size)"));
        }
        // u64 words keep the TOKEN_USER aligned.
        let mut buffer = vec![0u64; (length as usize).div_ceil(8)];
        // SAFETY: the buffer holds `length` bytes, the size Windows asked for.
        if unsafe {
            GetTokenInformation(
                token.0,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                length,
                &mut length,
            )
        } == 0
        {
            return Err(last_error("GetTokenInformation"));
        }
        // SAFETY: Windows filled the aligned buffer with a TOKEN_USER.
        let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        let mut text: *mut u16 = std::ptr::null_mut();
        // SAFETY: `sid` points into `buffer`, alive here; `text` receives a
        // LocalAlloc string freed below.
        if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 || text.is_null() {
            return Err(last_error("ConvertSidToStringSidW"));
        }
        // SAFETY: a NUL-terminated wide string from Windows.
        let sid = unsafe {
            let mut len = 0;
            while *text.add(len) != 0 {
                len += 1;
            }
            let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
            LocalFree(text.cast());
            sid
        };
        if !sid.starts_with("S-1-")
            || !sid
                .bytes()
                .all(|b| b.is_ascii_digit() || b == b'-' || b == b'S')
        {
            return Err(format!("unexpected user SID {sid:?}"));
        }
        Ok(format!("D:P(A;;GA;;;{sid})(A;;GA;;;SY)"))
    }

    /// The first (only) instance of `name`, overlapped, byte mode, local
    /// clients only, with the DACL `sddl`.
    pub fn create(name: &str, sddl: &str) -> Result<Owned, String> {
        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        let sddl = wide(sddl);
        // SAFETY: a NUL-terminated SDDL string; `descriptor` receives a
        // LocalAlloc block freed below.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(last_error(
                "ConvertStringSecurityDescriptorToSecurityDescriptorW",
            ));
        }
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let name = wide(name);
        // SAFETY: valid NUL-terminated name and attributes alive for the call.
        let handle = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                BUFFER as u32,
                BUFFER as u32,
                0,
                &attributes,
            )
        };
        let error = last_error("CreateNamedPipeW");
        // SAFETY: the descriptor block from the conversion above.
        unsafe { LocalFree(descriptor) };
        if handle == INVALID_HANDLE_VALUE {
            return Err(error);
        }
        Ok(Owned(handle))
    }

    /// One overlapped operation: its event and OVERLAPPED stay at one
    /// address while Windows uses them.
    struct Op {
        overlapped: Box<OVERLAPPED>,
        _event: Owned,
    }
    impl Op {
        fn new() -> Result<Self, String> {
            let event = event(true)?;
            // SAFETY: OVERLAPPED is plain data; zero is its initial state.
            let mut overlapped: Box<OVERLAPPED> = Box::new(unsafe { std::mem::zeroed() });
            overlapped.hEvent = event.0;
            Ok(Self {
                overlapped,
                _event: event,
            })
        }
        fn event(&self) -> HANDLE {
            self.overlapped.hEvent
        }
        fn reset(&mut self) {
            let event = self.overlapped.hEvent;
            // SAFETY: see `new`.
            *self.overlapped = unsafe { std::mem::zeroed() };
            self.overlapped.hEvent = event;
        }
        fn ptr(&mut self) -> *mut OVERLAPPED {
            &mut *self.overlapped
        }
    }

    enum Wake {
        Done,
        Stop,
        Commands,
    }
    fn wait(first: HANDLE, signals: &Signals) -> Wake {
        let handles = [first, signals.stop.0, signals.wake.0];
        // SAFETY: three valid handles, waiting without a timeout.
        let r = unsafe { WaitForMultipleObjects(3, handles.as_ptr(), 0, INFINITE) };
        match r.wrapping_sub(WAIT_OBJECT_0) {
            0 => Wake::Done,
            2 => Wake::Commands,
            _ => Wake::Stop,
        }
    }

    pub struct Server {
        pub pipe: Owned,
        pub signals: Arc<Signals>,
        pub events: mpsc::Sender<Event>,
        pub commands: mpsc::Receiver<Command>,
        pub registry: Arc<Registry>,
        pub ad_version: String,
        pub session: String,
    }
    impl Server {
        pub fn run(self) {
            let mut conn = 0u64;
            loop {
                match self.accept() {
                    Ok(true) => {}
                    Ok(false) => return,
                    Err(error) => {
                        let _ = self.events.send(Event::Failed(error));
                        return;
                    }
                }
                conn += 1;
                let reason = self.serve(conn);
                // SAFETY: the pipe handle owned by the server.
                unsafe { DisconnectNamedPipe(self.pipe.0) };
                let stopped = reason.is_none();
                let _ = self.events.send(Event::Closed {
                    conn,
                    reason: reason.unwrap_or_else(|| "AD closed the channel".into()),
                });
                if stopped {
                    return;
                }
            }
        }
        /// Commands without a connection: answers are dropped, a kick has
        /// nothing to end.
        fn drop_commands(&self) {
            while self.commands.try_recv().is_ok() {}
        }
        /// Waits for a client; false when AD stops the channel.
        fn accept(&self) -> Result<bool, String> {
            let mut op = Op::new()?;
            // SAFETY: the pipe and the boxed OVERLAPPED outlive the operation
            // (it is finished or cancelled before `op` drops).
            let ok = unsafe { ConnectNamedPipe(self.pipe.0, op.ptr()) };
            if ok == 0 {
                // SAFETY: reads this thread's error code.
                match unsafe { GetLastError() } {
                    ERROR_PIPE_CONNECTED => return Ok(true),
                    ERROR_IO_PENDING => {}
                    other => return Err(format!("ConnectNamedPipe: Windows error {other}")),
                }
            }
            loop {
                match wait(op.event(), &self.signals) {
                    Wake::Done => {
                        let mut n = 0;
                        // SAFETY: the operation has completed.
                        let ok = unsafe { GetOverlappedResult(self.pipe.0, op.ptr(), &mut n, 0) };
                        return if ok != 0 {
                            Ok(true)
                        } else {
                            Err(last_error("ConnectNamedPipe"))
                        };
                    }
                    Wake::Commands => self.drop_commands(),
                    Wake::Stop => {
                        self.cancel(&mut op);
                        return Ok(false);
                    }
                }
            }
        }
        fn cancel(&self, op: &mut Op) {
            let mut n = 0;
            // SAFETY: cancels the pending operation of `op` and waits until
            // Windows no longer uses its OVERLAPPED and buffer.
            unsafe {
                CancelIoEx(self.pipe.0, op.ptr());
                GetOverlappedResult(self.pipe.0, op.ptr(), &mut n, 1);
            }
        }
        /// Serves one client; None when AD stops the channel.
        fn serve(&self, conn: u64) -> Option<String> {
            let mut pid = 0;
            // SAFETY: the connected pipe; `pid` receives the client process.
            unsafe { GetNamedPipeClientProcessId(self.pipe.0, &mut pid) };
            let mut talk = Conversation {
                conn,
                session: Session::new(
                    self.ad_version.clone(),
                    self.session.clone(),
                    self.registry.clone(),
                ),
                reader: FrameReader::new(),
                announced: false,
                pid,
            };
            let (mut read, mut writer) = match (Op::new(), Op::new()) {
                (Ok(r), Ok(w)) => (r, w),
                (Err(e), _) | (_, Err(e)) => return Some(e),
            };
            let mut buffer = vec![0u8; BUFFER];
            self.drop_commands();
            loop {
                read.reset();
                // SAFETY: `buffer` and the boxed OVERLAPPED stay alive and
                // unmoved until the read completes or is cancelled.
                let ok = unsafe {
                    ReadFile(
                        self.pipe.0,
                        buffer.as_mut_ptr(),
                        BUFFER as u32,
                        std::ptr::null_mut(),
                        read.ptr(),
                    )
                };
                // SAFETY: reads this thread's error code.
                if ok == 0 && unsafe { GetLastError() } != ERROR_IO_PENDING {
                    return Some(last_error("the client closed the pipe"));
                }
                // Wait for the bytes; answers and kicks meanwhile.
                let received = loop {
                    match wait(read.event(), &self.signals) {
                        Wake::Done => {
                            let mut n = 0u32;
                            // SAFETY: the read has completed.
                            let ok =
                                unsafe { GetOverlappedResult(self.pipe.0, read.ptr(), &mut n, 0) };
                            if ok == 0 {
                                return Some(last_error("the client closed the pipe"));
                            }
                            break n as usize;
                        }
                        Wake::Stop => {
                            self.cancel(&mut read);
                            return None;
                        }
                        Wake::Commands => {
                            while let Ok(command) = self.commands.try_recv() {
                                match command {
                                    Command::Send(to, message) if to == conn => {
                                        let bytes = ad_agent::framing::encode(&message);
                                        if let Err(error) = self.write(&mut writer, &bytes) {
                                            self.cancel(&mut read);
                                            return Some(error);
                                        }
                                    }
                                    Command::Send(..) => {}
                                    Command::Kick => {
                                        self.cancel(&mut read);
                                        return Some("disconnected by the owner".into());
                                    }
                                }
                            }
                        }
                    }
                };
                let mut write = |bytes: &[u8]| self.write(&mut writer, bytes);
                if let Some(reason) = talk.on_bytes(&buffer[..received], &self.events, &mut write) {
                    return Some(reason);
                }
            }
        }
        /// Writes all of `bytes`; a client that stops reading is waited for
        /// until AD stops the channel.
        fn write(&self, op: &mut Op, mut bytes: &[u8]) -> Result<(), String> {
            while !bytes.is_empty() {
                op.reset();
                let chunk = bytes.len().min(u32::MAX as usize) as u32;
                // SAFETY: `bytes` and the boxed OVERLAPPED stay alive until
                // the write completes or is cancelled below.
                let ok = unsafe {
                    WriteFile(
                        self.pipe.0,
                        bytes.as_ptr(),
                        chunk,
                        std::ptr::null_mut(),
                        op.ptr(),
                    )
                };
                // SAFETY: reads this thread's error code.
                if ok == 0 && unsafe { GetLastError() } != ERROR_IO_PENDING {
                    return Err(last_error("write to the client"));
                }
                let handles = [op.event(), self.signals.stop.0];
                // SAFETY: two valid handles, no timeout.
                let r = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
                if r != WAIT_OBJECT_0 {
                    self.cancel(op);
                    return Err("AD closed the channel while writing".into());
                }
                let mut written = 0u32;
                // SAFETY: the write has completed.
                if unsafe { GetOverlappedResult(self.pipe.0, op.ptr(), &mut written, 0) } == 0 {
                    return Err(last_error("write to the client"));
                }
                bytes = &bytes[(written as usize).min(bytes.len())..];
            }
            Ok(())
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use ad_agent::tools::{Kind, Tool};
    use serde_json::json;
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    fn registry() -> Arc<Registry> {
        let mut registry = Registry::new();
        registry
            .add(Tool {
                name: "model_summary".into(),
                title: "Сводка".into(),
                description: "test".into(),
                kind: Kind::Read,
                input_schema: json!({"type": "object", "properties": {}}),
            })
            .unwrap();
        Arc::new(registry)
    }
    fn read_message(pipe: &mut std::fs::File) -> Value {
        let mut reader = FrameReader::new();
        let mut buffer = [0u8; 4096];
        loop {
            if let Some(frame) = reader.next_frame() {
                return frame.unwrap().unwrap();
            }
            let n = pipe.read(&mut buffer).unwrap();
            assert!(n > 0, "the pipe closed");
            reader.push(&buffer[..n]);
        }
    }
    fn wait_event(channel: &Channel, what: &str) -> Event {
        let start = Instant::now();
        loop {
            if let Some(event) = channel.poll().into_iter().next() {
                return event;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "no {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn the_pipe_serves_a_client_and_carries_answers_back() {
        let name = format!(
            r"\\.\pipe\AssetDoctorRTPT-agent-test-{}",
            std::process::id()
        );
        let channel =
            Channel::start(name.clone(), registry(), "2.21.0".into(), "1".into()).unwrap();
        // The name is AD's: a second server cannot take it.
        assert!(Channel::start(name.clone(), registry(), "x".into(), "2".into()).is_err());
        let mut pipe = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&name)
            .unwrap();
        // Before initialize: answered by the pipe thread itself.
        pipe.write_all(&encode(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
        ))
        .unwrap();
        assert_eq!(
            read_message(&mut pipe)["error"]["data"]["reason"],
            "not_initialized"
        );
        pipe.write_all(&encode(&json!({
            "jsonrpc": "2.0", "id": 2, "method": "initialize",
            "params": {"protocol": "ad.agent/1", "client": {"name": "test-client", "version": "1"}}
        })))
        .unwrap();
        assert_eq!(read_message(&mut pipe)["result"]["protocol"], "ad.agent/1");
        match wait_event(&channel, "connection") {
            Event::Connected { client, pid, .. } => {
                assert_eq!(client, "test-client");
                assert_eq!(pid, std::process::id());
            }
            other => panic!("{other:?}"),
        }
        // A tool call goes to AD's thread; AD's answer comes back.
        pipe.write_all(&encode(&json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {"name": "model_summary", "arguments": {"extra": 1}}
        })))
        .unwrap();
        let (conn, id) = match wait_event(&channel, "request") {
            Event::Request {
                conn,
                id,
                request: Request::Call(call),
            } => {
                assert_eq!(call.tool, "model_summary");
                assert_eq!(call.warnings.len(), 1, "the unknown argument is reported");
                (conn, id)
            }
            other => panic!("{other:?}"),
        };
        channel.send(
            conn,
            ad_agent::session::answer(&id, Ok(json!({"content": "ok"}))),
        );
        let answer = read_message(&mut pipe);
        assert_eq!(answer["id"], 3);
        assert_eq!(answer["result"]["content"], "ok");
        // Broken JSON is answered, the connection stays.
        pipe.write_all(b"Content-Length: 3\r\n\r\n{x}").unwrap();
        assert_eq!(read_message(&mut pipe)["error"]["code"], -32700);
        // The owner's «Отключить» ends the connection.
        channel.kick();
        match wait_event(&channel, "close") {
            Event::Closed { reason, .. } => assert!(reason.contains("owner"), "{reason}"),
            other => panic!("{other:?}"),
        }
        let mut rest = Vec::new();
        assert!(pipe.read_to_end(&mut rest).map_or(true, |n| n == 0));
        drop(pipe);
        // A new client can connect after that (once the pipe listens again).
        let start = Instant::now();
        let _again = loop {
            match std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&name)
            {
                Ok(pipe) => break pipe,
                Err(error) => {
                    assert!(start.elapsed() < Duration::from_secs(10), "{error}");
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        };
        drop(channel);
    }

    #[test]
    fn the_dacl_names_only_the_current_user_and_system() {
        let sddl = win::user_sddl().unwrap();
        assert!(sddl.starts_with("D:P(A;;GA;;;S-1-5-"), "{sddl}");
        assert!(sddl.ends_with(")(A;;GA;;;SY)"), "{sddl}");
        assert_eq!(sddl.matches("(A;").count(), 2, "{sddl}");
    }
}
