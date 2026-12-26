use super::*;
use std::io::ErrorKind;
use std::process::{Child, Command, Stdio};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED;
use windows_sys::Win32::Security::{
    GetSecurityDescriptorOwner, GetTokenInformation, ImpersonateAnonymousToken, RevertToSelf, SecurityIdentification, TOKEN_QUERY,
    TokenImpersonationLevel,
};
use windows_sys::Win32::Storage::FileSystem::LockFile;
use windows_sys::Win32::System::Pipes::ImpersonateNamedPipeClient;
use windows_sys::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};

use crate::platform::open_files;
use crate::platform::windows::{file_dacl_sddl, handle_dacl_sddl, is_exact_private_dacl_sddl, sid_to_string};

const ROLE: &str = "LOKA_IPC_ROLE";
const ROLE_PATH: &str = "LOKA_IPC_PATH";
const EXIT_RUNS: &str = "LOKA_IPC_EXIT_RUNS";
const BIG: usize = 5 * 1024 * 1024;
const SLOW_MACHINE: Duration = Duration::from_secs(15);
const TRIES: usize = 5;
const NO_SUCH_PROCESS: u32 = 0x7fff_fffc;

static HEAVY: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let folder = std::env::temp_dir().join(format!("loka-ipc-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }

    fn socket(&self) -> PathBuf {
        self.0.join("a.sock")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Second(Child);

impl Second {
    fn start(role: &str, path: &Path) -> Self {
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "platform::ipc::windows::tests::second_process", "--ignored", "--nocapture"])
            .env(ROLE, role)
            .env(ROLE_PATH, path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Self(child)
    }

    fn wait(&mut self) -> (Option<i32>, String) {
        let mut said = String::new();
        self.0.stderr.take().unwrap().read_to_string(&mut said).unwrap();
        (self.0.wait().unwrap().code(), said)
    }
}

impl Drop for Second {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn step<T>(name: &str, result: io::Result<T>) -> T {
    result.unwrap_or_else(|error| {
        eprintln!("{name} failed: {error} (os {:?})", error.raw_os_error());
        std::process::exit(3)
    })
}

#[test]
#[ignore = "the other tests start this as a second process"]
fn second_process() {
    let role = std::env::var(ROLE).expect("started without a role");
    let path = PathBuf::from(std::env::var_os(ROLE_PATH).unwrap());
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    runtime.block_on(async {
        match role.as_str() {
            "reply and exit" | "reply and return" => {
                let listener = step("bind", IpcListener::bind(&path));
                let (stream, _) = step("accept", listener.accept().await);
                let (reader, mut writer) = stream.into_split();
                let mut line = String::new();
                step("read", BufReader::new(reader).read_line(&mut line).await);
                step("write", writer.write_all(&payload(64 * 1024)).await);
                if role == "reply and exit" {
                    std::process::exit(0);
                }
            }
            "listen" => {
                let _listener = step("bind", IpcListener::bind(&path));
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
            "claim the name" => {
                let claimed = create_instance(&path.to_string_lossy(), true);
                std::process::exit(claimed.map_or_else(|error| error.raw_os_error().unwrap_or(-1), |_| 0));
            }
            "hold the name" => {
                let _held = step("create", create_instance(&path.to_string_lossy(), true));
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
            "ask for my pid" => {
                let own = std::process::id().to_string();
                let mut stream = step("connect", IpcStream::connect(&path).await);
                assert_eq!(step("ask", ask(&mut stream, "who am I").await), own);
                let mut stream = step("connect", SyncIpcStream::connect(&path));
                step("write", stream.write_all(b"who am I\n"));
                let mut told = String::new();
                step("read", stream.read_to_string(&mut told));
                assert_eq!(told.trim_end(), own);
            }
            "time out" => time_out_and_go_on(&path),
            "sleep" => tokio::time::sleep(Duration::from_secs(60)).await,
            other => panic!("unknown role {other}"),
        }
    });
}

fn time_out_and_go_on(path: &Path) {
    let _server = echo_lines(step("bind", IpcListener::bind(path)));
    let mut stream = step("connect", SyncIpcStream::connect(path));
    let mut handles = 0;
    for round in 0..1000 {
        stream.set_read_timeout(Some(Duration::from_millis(1))).unwrap();
        let started = Instant::now();
        let error = stream.read(&mut [0u8; 8]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::TimedOut, "round {round}: {error}");
        assert!(started.elapsed() < Duration::from_secs(1), "round {round}: {:?}", started.elapsed());
        stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let text = format!("{round:07}\n");
        stream.write_all(text.as_bytes()).unwrap();
        let mut back = [0u8; 8];
        stream.read_exact(&mut back).unwrap();
        assert_eq!(back, text.as_bytes());
        if round == 20 {
            handles = open_files().unwrap();
        }
    }
    let now = open_files().unwrap();
    assert!(now <= handles + 3, "{handles} open handles became {now}");
}

fn payload(len: usize) -> Vec<u8> {
    (0..len).map(|i| ((i as u32).wrapping_mul(2_654_435_761) >> 24) as u8).collect()
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(20), "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn soon<T>(what: &str, work: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(20), work).await.unwrap_or_else(|_| panic!("timed out: {what}"))
}

fn in_time<T: Send + 'static>(what: &str, work: impl FnOnce() -> T + Send + 'static) -> T {
    let (done, result) = std::sync::mpsc::channel();
    std::thread::spawn(move || done.send(work()));
    result.recv_timeout(Duration::from_secs(20)).unwrap_or_else(|error| panic!("{what}: {error}"))
}

async fn in_some_try<T, F: std::future::Future<Output = T>>(what: &str, attempt: impl Fn() -> F) -> T {
    for _ in 0..TRIES {
        if let Ok(done) = tokio::time::timeout(Duration::from_secs(20), attempt()).await {
            return done;
        }
    }
    panic!("timed out {TRIES} times: {what}");
}

fn echo_lines(listener: IpcListener) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let (reader, mut writer) = stream.into_split();
                let mut lines = BufReader::new(reader);
                let mut line = String::new();
                while lines.read_line(&mut line).await.is_ok_and(|read| read > 0) {
                    if writer.write_all(line.as_bytes()).await.is_err() {
                        break;
                    }
                    line.clear();
                }
            });
        }
    })
}

async fn ask(stream: &mut IpcStream, text: &str) -> io::Result<String> {
    let (reader, mut writer) = stream.split();
    writer.write_all(format!("{text}\n").as_bytes()).await?;
    let mut line = String::new();
    BufReader::new(reader).read_line(&mut line).await?;
    Ok(line.trim_end().to_string())
}

async fn answers(path: &Path) {
    let mut stream = soon("connect", IpcStream::connect(path)).await.unwrap();
    assert_eq!(soon("ask", ask(&mut stream, "ping")).await.unwrap(), "ping");
    let path = path.to_path_buf();
    soon("blocking", tokio::task::spawn_blocking(move || ask_blocking(&path, "pong"))).await.unwrap();
}

async fn connect_error(path: &Path) -> io::Error {
    let started = Instant::now();
    let error = IpcStream::connect(path).await.unwrap_err();
    let blocking = SyncIpcStream::connect(path).unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(1), "took {:?}", started.elapsed());
    assert_eq!((blocking.kind(), blocking.to_string()), (error.kind(), error.to_string()));
    error
}

fn ask_blocking(path: &Path, text: &str) {
    let mut stream = SyncIpcStream::connect(path).unwrap();
    stream.write_all(format!("{text}\n").as_bytes()).unwrap();
    let mut line = String::new();
    io::BufRead::read_line(&mut io::BufReader::new(stream), &mut line).unwrap();
    assert_eq!(line.trim_end(), text);
}

fn as_nobody<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    let runtime = tokio::runtime::Handle::current();
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let _inside = runtime.enter();
                assert_ne!(unsafe { ImpersonateAnonymousToken(GetCurrentThread()) }, 0);
                let result = work();
                assert_ne!(unsafe { RevertToSelf() }, 0);
                result
            })
            .join()
            .unwrap()
    })
}

fn pipe_with(name: &str, sddl: &str, first: bool) -> io::Result<NamedPipeServer> {
    let descriptor = security_descriptor_from_sddl(sddl).unwrap();
    let mut attributes = pipe_attributes(&descriptor);
    unsafe {
        ServerOptions::new()
            .first_pipe_instance(first)
            .create_with_security_attributes_raw(name, (&mut attributes as *mut SECURITY_ATTRIBUTES).cast())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_and_its_reply_go_both_ways() {
    let folder = Folder::new();
    let server = echo_lines(IpcListener::bind(folder.socket()).unwrap());
    let mut stream = IpcStream::connect(folder.socket()).await.unwrap();
    for round in 0..100 {
        let text = format!("round {round}");
        assert_eq!(soon("ask", ask(&mut stream, &text)).await.unwrap(), text);
    }
    for _ in 0..100 {
        answers(&folder.socket()).await;
    }
    server.abort();

    let (mut one, mut two) = SyncIpcStream::pair().unwrap();
    for _ in 0..100 {
        let mut got = [0u8; 4];
        one.write_all(b"ping").unwrap();
        two.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"ping");
        two.write_all(b"pong").unwrap();
        one.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"pong");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_big_reply_survives_an_immediate_close() {
    let _heavy = HEAVY.read().await;
    let folder = Folder::new();
    let listener = IpcListener::bind(folder.socket()).unwrap();
    let body = std::sync::Arc::new(payload(BIG));
    let sent = body.clone();
    let server = tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let sent = sent.clone();
            tokio::spawn(async move {
                let (reader, mut writer) = stream.into_split();
                let mut line = String::new();
                BufReader::new(reader).read_line(&mut line).await.unwrap();
                let _ = writer.write_all(&sent).await;
            });
        }
    });
    for round in 0..50 {
        let got = in_some_try("a big reply", || async {
            let mut stream = IpcStream::connect(folder.socket()).await.unwrap();
            stream.write_all(b"go\n").await.unwrap();
            if round % 5 == 0 {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let mut got = Vec::new();
            stream.read_to_end(&mut got).await.unwrap();
            got
        })
        .await;
        assert!(got == body[..], "round {round}: {} of {BIG} bytes", got.len());
    }
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_64_kb_reply_survives_the_end_of_the_server_process() {
    let _heavy = HEAVY.read().await;
    let runs = std::env::var(EXIT_RUNS).ok().and_then(|runs| runs.parse().ok()).unwrap_or(100);
    let folder = Folder::new();
    let body = std::sync::Arc::new(payload(64 * 1024));
    let mut started = 0;
    let mut running = tokio::task::JoinSet::new();
    let mut failures = Vec::new();
    while started < runs || !running.is_empty() {
        while started < runs && running.len() < 8 {
            let socket = folder.0.join(format!("{started}.sock"));
            let role = if started % 2 == 0 { "reply and exit" } else { "reply and return" };
            let body = body.clone();
            running.spawn(async move {
                let mut server = Second::start(role, &socket);
                until("the server to listen", || socket.exists() || server.0.try_wait().unwrap().is_some()).await;
                let connected = IpcStream::connect(&socket).await;
                let sent = match connected {
                    Ok(mut stream) => stream.write_all(b"go\n").await.map(|_| stream),
                    Err(error) => Err(error),
                };
                let (code, said) = tokio::task::spawn_blocking(move || server.wait()).await.unwrap();
                if code != Some(0) {
                    return Err(format!("{role}: server ended with {code:?}: {said}"));
                }
                let mut stream = sent.map_err(|error| format!("client: {error}"))?;
                let mut got = Vec::new();
                soon("read", stream.read_to_end(&mut got)).await.map_err(|error| format!("read: {error}"))?;
                if got == body[..] { Ok(()) } else { Err(format!("{} of {} bytes", got.len(), body.len())) }
            });
            started += 1;
        }
        if let Err(failure) = running.join_next().await.unwrap().unwrap() {
            failures.push(failure);
        }
    }
    println!("{runs} runs, {} failures", failures.len());
    assert!(failures.is_empty(), "{} of {runs} failed: {failures:#?}", failures.len());
}

async fn slowly<R: AsyncRead + Unpin>(reader: &mut R, len: usize) -> Vec<u8> {
    let mut got = Vec::with_capacity(len);
    let mut buffer = vec![0u8; 256 * 1024];
    while got.len() < len {
        let read = reader.read(&mut buffer).await.unwrap();
        assert!(read > 0, "closed after {} of {len} bytes", got.len());
        got.extend_from_slice(&buffer[..read]);
        if got.len() % (512 * 1024) < read {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    got
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_big_request_and_reply_survive_slow_readers() {
    let _heavy = HEAVY.read().await;
    in_some_try("a big request and reply", big_request_and_reply).await;
}

async fn big_request_and_reply() {
    let folder = Folder::new();
    let listener = IpcListener::bind(folder.socket()).unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = stream.into_split();
        let got = slowly(&mut reader, BIG).await;
        writer.write_all(&got).await.unwrap();
    });
    let mut stream = IpcStream::connect(folder.socket()).await.unwrap();
    let body = payload(BIG);
    stream.write_all(&body).await.unwrap();
    assert!(slowly(&mut stream, BIG).await == body);
    server.await.unwrap();
}

async fn within<F: std::future::Future<Output = Duration>>(limit: Duration, attempt: impl Fn() -> F) {
    let mut slow = Vec::new();
    while slow.len() < TRIES {
        match tokio::time::timeout(Duration::from_secs(20), attempt()).await {
            Ok(took) if took < limit => return,
            took => slow.push(took.ok()),
        }
    }
    panic!("never within {limit:?}: {slow:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_server_writes_5_mb_while_its_own_reader_waits() {
    let _alone = HEAVY.write().await;
    within(SLOW_MACHINE, server_writes_while_it_reads).await;
}

async fn server_writes_while_it_reads() -> Duration {
    let body = payload(BIG);
    let sent = body.clone();
    let folder = Folder::new();
    let listener = IpcListener::bind(folder.socket()).unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = stream.into_split();
        let waiting = tokio::spawn(async move {
            let mut answer = [0u8; 2];
            reader.read_exact(&mut answer).await.unwrap();
            answer
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        let started = Instant::now();
        writer.write_all(&sent).await.unwrap();
        assert_eq!(&waiting.await.unwrap(), b"ok");
        started.elapsed()
    });
    let mut stream = IpcStream::connect(folder.socket()).await.unwrap();
    let mut got = vec![0u8; BIG];
    stream.read_exact(&mut got).await.unwrap();
    stream.write_all(b"ok").await.unwrap();
    let took = server.await.unwrap();
    assert!(got == body);
    took
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_blocking_client_writes_5_mb_while_its_own_reader_waits() {
    let _alone = HEAVY.write().await;
    within(SLOW_MACHINE, client_writes_while_it_reads).await;
}

async fn client_writes_while_it_reads() -> Duration {
    let body = payload(BIG);
    let expected = body.clone();
    let folder = Folder::new();
    let listener = IpcListener::bind(folder.socket()).unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut got = vec![0u8; BIG];
        stream.read_exact(&mut got).await.unwrap();
        stream.write_all(b"ok").await.unwrap();
        assert!(got == expected);
        let _ = stream.read(&mut got).await;
    });
    let socket = folder.socket();
    let client = tokio::task::spawn_blocking(move || {
        let stream = SyncIpcStream::connect(&socket).unwrap();
        let mut reader = stream.try_clone().unwrap();
        let waiting = std::thread::spawn(move || {
            let mut answer = [0u8; 2];
            reader.read_exact(&mut answer).unwrap();
            answer
        });
        std::thread::sleep(Duration::from_millis(50));
        let started = Instant::now();
        (&stream).write_all(&body).unwrap();
        assert_eq!(&waiting.join().unwrap(), b"ok");
        started.elapsed()
    });
    let took = client.await.unwrap();
    server.await.unwrap();
    took
}

#[test]
fn a_read_timeout_leaves_the_connection_usable() {
    let folder = Folder::new();
    let (code, said) = Second::start("time out", &folder.socket()).wait();
    assert_eq!(code, Some(0), "{said}");
}

#[test]
fn timeouts_are_checked_and_rounded_up() {
    let (stream, _other) = SyncIpcStream::pair().unwrap();
    assert_eq!(stream.set_read_timeout(Some(Duration::ZERO)).unwrap_err().kind(), ErrorKind::InvalidInput);
    assert_eq!(stream.set_write_timeout(Some(Duration::ZERO)).unwrap_err().kind(), ErrorKind::InvalidInput);
    assert_eq!(timeout_millis(None).unwrap(), INFINITE);
    assert_eq!(timeout_millis(Some(Duration::from_nanos(1))).unwrap(), 1);
    assert_eq!(timeout_millis(Some(Duration::from_micros(1500))).unwrap(), 2);
    assert_eq!(timeout_millis(Some(Duration::MAX)).unwrap(), INFINITE - 1);
    stream.set_write_timeout(Some(Duration::from_millis(50))).unwrap();
    assert_eq!((&stream).write_all(&payload(BIG)).unwrap_err().kind(), ErrorKind::TimedOut);
}

#[test]
fn shutdown_wakes_a_waiting_reader_and_ends_the_connection() {
    let _alone = HEAVY.blocking_write();
    for round in 0..50 {
        let limit = Duration::from_millis(100);
        let mut tries = (0..TRIES).map(|_| wake_a_waiting_reader());
        assert!(tries.any(|took| took < limit), "round {round}: never within {limit:?}");
    }
}

fn wake_a_waiting_reader() -> Duration {
    let (stream, mut other) = SyncIpcStream::pair().unwrap();
    assert_eq!(stream.shutdown(Shutdown::Write).unwrap_err().kind(), ErrorKind::Unsupported);
    assert_eq!(stream.shutdown(Shutdown::Read).unwrap_err().kind(), ErrorKind::Unsupported);
    let mut reader = stream.try_clone().unwrap();
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || tell.send((reader.read(&mut [0u8; 8]), Instant::now())));
    std::thread::sleep(Duration::from_millis(5));
    assert!(told.try_recv().is_err());
    let stopped = Instant::now();
    stream.shutdown(Shutdown::Both).unwrap();
    let (read, woke) = told.recv_timeout(Duration::from_secs(20)).expect("shutdown must wake the reader");
    assert_eq!(read.unwrap(), 0);
    assert_eq!((&stream).read(&mut [0u8; 8]).unwrap(), 0);
    assert_eq!((&stream).write(b"a").unwrap_err().kind(), ErrorKind::BrokenPipe);
    assert_eq!(other.read(&mut [0u8; 8]).unwrap(), 0);
    assert_eq!(other.write(b"a").unwrap_err().kind(), ErrorKind::BrokenPipe);
    woke - stopped
}

fn level_the_server_gets(server: &impl AsRawHandle) -> i32 {
    let mut level = -1;
    unsafe {
        assert_ne!(ImpersonateNamedPipeClient(server.as_raw_handle()), 0);
        let mut token = std::ptr::null_mut();
        let opened = OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token);
        assert_ne!(RevertToSelf(), 0);
        assert_ne!(opened, 0);
        let token = OwnedHandle::from_raw_handle(token);
        let mut len = 0;
        let level: *mut i32 = &mut level;
        assert_ne!(GetTokenInformation(token.as_raw_handle(), TokenImpersonationLevel, level.cast(), 4, &mut len), 0);
    }
    level
}

async fn assert_only_identified(listener: &IpcListener) {
    let (mut served, _) = listener.accept().await.unwrap();
    served.read_exact(&mut [0u8; 1]).await.unwrap();
    let Pipe::Server(server) = &served.pipe else { panic!("accepted a client") };
    assert_eq!(level_the_server_gets(server), SecurityIdentification);
}

#[tokio::test]
async fn a_server_can_only_identify_the_client() {
    let folder = Folder::new();
    let listener = IpcListener::bind(folder.socket()).unwrap();
    let mut client = IpcStream::connect(folder.socket()).await.unwrap();
    client.write_all(b"a").await.unwrap();
    assert_only_identified(&listener).await;
    let mut client = SyncIpcStream::connect(folder.socket()).unwrap();
    client.write_all(b"a").unwrap();
    assert_only_identified(&listener).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_server_sees_the_exact_process_and_user_of_each_client() {
    let folder = Folder::new();
    let listener = IpcListener::bind(folder.socket()).unwrap();
    let mut second = Second::start("ask for my pid", &folder.socket());
    for _ in 0..2 {
        let (mut stream, _) = soon("accept", listener.accept()).await.unwrap();
        let pid = stream.peer_cred().unwrap().pid().unwrap();
        assert_eq!(pid as u32, second.0.id());
        assert_ne!(pid as u32, std::process::id());
        assert!(is_same_user(&stream).unwrap());
        let (reader, mut writer) = stream.split();
        BufReader::new(reader).read_line(&mut String::new()).await.unwrap();
        writer.write_all(format!("{pid}\n").as_bytes()).await.unwrap();
    }
    let (code, said) = second.wait();
    assert_eq!(code, Some(0), "{said}");
}

#[tokio::test]
async fn an_unknown_or_different_user_is_not_the_same_user() {
    let folder = Folder::new();
    let listener = IpcListener::bind(folder.socket()).unwrap();
    let client = IpcStream::connect(folder.socket()).await.unwrap();
    assert_eq!(client.peer_cred().unwrap().pid(), None);
    assert!(!is_same_user(&client).unwrap());

    let (mut served, _) = listener.accept().await.unwrap();
    assert!(is_same_user(&served).unwrap());
    let us = current_user_sid().unwrap();
    let others: Vec<u32> = crate::platform::process::process_parents()
        .await
        .unwrap()
        .into_keys()
        .filter(|pid| process_user_sid(*pid).is_ok_and(|user| user != us))
        .collect();
    println!("{} running processes of other users can be checked", others.len());
    for pid in others.into_iter().chain([4, NO_SUCH_PROCESS]) {
        served.peer.pid = Some(pid as i32);
        assert!(!is_same_user(&served).unwrap(), "process {pid}");
    }
    served.peer.pid = None;
    assert!(!is_same_user(&served).unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn many_clients_at_once_are_all_answered() {
    let _heavy = HEAVY.read().await;
    let folder = Folder::new();
    let server = echo_lines(IpcListener::bind(folder.socket()).unwrap());
    let mut clients = tokio::task::JoinSet::new();
    for client in 0..64 {
        let socket = folder.socket();
        if client % 2 == 0 {
            clients.spawn_blocking(move || ask_blocking(&socket, &format!("client {client}")));
            continue;
        }
        clients.spawn(async move {
            let text = format!("client {client}");
            let mut stream = IpcStream::connect(&socket).await.unwrap();
            assert_eq!(ask(&mut stream, &text).await.unwrap(), text);
        });
    }
    soon("64 clients", clients.join_all()).await;
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clients_that_leave_at_once_do_not_stop_the_listener() {
    let _heavy = HEAVY.read().await;
    let folder = Folder::new();
    let server = echo_lines(IpcListener::bind(folder.socket()).unwrap());
    for client in 0..500 {
        if client % 2 == 0 {
            drop(SyncIpcStream::connect(folder.socket()).unwrap());
        } else {
            drop(IpcStream::connect(folder.socket()).await.unwrap());
        }
    }
    answers(&folder.socket()).await;
    assert!(!server.is_finished());
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_accept_does_not_lose_a_client() {
    let _heavy = HEAVY.read().await;
    let folder = Folder::new();
    let listener = IpcListener::bind(folder.socket()).unwrap();
    let server = tokio::spawn(async move {
        loop {
            tokio::select! {
                biased;
                accepted = listener.accept() => {
                    let (mut stream, _) = accepted.unwrap();
                    tokio::spawn(async move {
                        let mut byte = [0u8; 1];
                        stream.read_exact(&mut byte).await.unwrap();
                        stream.write_all(&byte).await.unwrap();
                    });
                }
                _ = tokio::task::yield_now() => {}
            }
        }
    });
    for client in 0..200u8 {
        let mut stream = soon("connect", IpcStream::connect(folder.socket())).await.unwrap();
        stream.write_all(&[client]).await.unwrap();
        let mut back = [0u8; 1];
        soon("reply", stream.read_exact(&mut back)).await.unwrap();
        assert_eq!(back, [client]);
    }
    server.abort();
}

async fn start_accepting(listener: &IpcListener) {
    tokio::select! {
        biased;
        _ = listener.accept() => panic!("nobody connected yet"),
        _ = std::future::ready(()) => {}
    }
}

#[tokio::test]
async fn a_client_that_connects_while_the_listener_closes_sees_the_end() {
    let folder = Folder::new();
    for round in 0..50 {
        let listener = IpcListener::bind(folder.socket()).unwrap();
        if round % 2 == 0 {
            start_accepting(&listener).await;
        }
        let mut client = IpcStream::connect(folder.socket()).await.unwrap();
        drop(listener);
        let end = soon("the end of the connection", client.read(&mut [0u8; 1])).await;
        assert!(!matches!(end, Ok(1..)), "round {round}: {end:?}");
    }
}

#[tokio::test]
async fn closing_the_listener_leaves_accepted_connections_alone() {
    let folder = Folder::new();
    for round in 0..50 {
        let listener = IpcListener::bind(folder.socket()).unwrap();
        let mut accepted = IpcStream::connect(folder.socket()).await.unwrap();
        let (mut served, _) = soon("accept", listener.accept()).await.unwrap();
        served.write_all(b"unread").await.unwrap();
        start_accepting(&listener).await;
        let mut waiting = IpcStream::connect(folder.socket()).await.unwrap();
        drop(listener);
        let end = soon("the end of the waiting one", waiting.read(&mut [0u8; 1])).await;
        assert!(!matches!(end, Ok(1..)), "round {round}: {end:?}");
        let mut got = [0u8; 6];
        soon("the reply", accepted.read_exact(&mut got)).await.unwrap();
        assert_eq!(&got, b"unread");
        assert_eq!(soon("ask", async {
            accepted.write_all(b"still here").await?;
            let mut back = [0u8; 10];
            served.read_exact(&mut back).await?;
            io::Result::Ok(back)
        }).await.unwrap(), *b"still here");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_next_instance_keeps_the_connection_and_is_tried_again() {
    let folder = Folder::new();
    let mut listener = IpcListener::bind(folder.socket()).unwrap();
    let name = std::mem::replace(&mut listener.name, "not a pipe".into());
    let mut first = IpcStream::connect(folder.socket()).await.unwrap();
    let (mut served, _) = listener.accept().await.unwrap();
    first.write_all(b"a").await.unwrap();
    let mut byte = [0u8; 1];
    served.read_exact(&mut byte).await.unwrap();
    assert_eq!(&byte, b"a");
    listener.accept().await.unwrap_err();

    listener.name = name;
    let socket = folder.socket();
    let waiting = tokio::spawn(async move { IpcStream::connect(&socket).await });
    let socket = folder.socket();
    let waiting_too = tokio::task::spawn_blocking(move || ask_blocking(&socket, "hello"));
    tokio::time::sleep(Duration::from_millis(100)).await;
    let server = echo_lines(listener);
    let mut second = soon("busy client", waiting).await.unwrap().unwrap();
    assert_eq!(soon("ask", ask(&mut second, "back")).await.unwrap(), "back");
    soon("busy blocking client", waiting_too).await.unwrap();
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_same_path_can_be_closed_and_opened_again() {
    let _heavy = HEAVY.read().await;
    let folder = Folder::new();
    let mut old = None;
    for round in 0..200 {
        if round % 2 == 0 {
            let _ = std::fs::remove_file(folder.socket());
        }
        let listener = IpcListener::bind(folder.socket()).unwrap();
        drop(old.take());
        let mut stream = IpcStream::connect(folder.socket()).await.unwrap();
        stream.write_all(b"a").await.unwrap();
        let (mut served, _) = soon("accept", listener.accept()).await.unwrap();
        let mut byte = [0u8; 1];
        served.read_exact(&mut byte).await.unwrap();
        assert_eq!(&byte, b"a");
        old = Some(listener);
    }
    drop(old);
    assert_eq!(connect_error(&folder.socket()).await.kind(), ErrorKind::NotFound);
}

#[tokio::test]
async fn an_old_listener_leaves_the_new_marker_alone() {
    let folder = Folder::new();
    let old = IpcListener::bind(folder.socket()).unwrap();
    let new = IpcListener::bind(folder.socket()).unwrap();
    let held = std::fs::read_to_string(folder.socket()).unwrap();
    assert_eq!(held, new.name);
    drop(old);
    assert_eq!(std::fs::read_to_string(folder.socket()).unwrap(), held);
    drop(new);
    assert!(!folder.socket().exists());
}

#[tokio::test]
async fn a_second_program_cannot_own_our_pipe_name() {
    let folder = Folder::new();
    let listener = IpcListener::bind(folder.socket()).unwrap();
    let (code, said) = Second::start("claim the name", Path::new(&listener.name)).wait();
    assert_eq!(code, Some(ERROR_ACCESS_DENIED as i32), "{said}");
    let joined = as_nobody(|| pipe_with(&listener.name, "D:(A;;FA;;;WD)", false).map(drop));
    assert_eq!(joined.unwrap_err().raw_os_error(), Some(ERROR_ACCESS_DENIED as i32));

    let name = new_pipe_name();
    let _holder = Second::start("hold the name", Path::new(&name));
    until("the second program to hold the name", || std::fs::exists(&name).unwrap_or(false)).await;
    let ours = create_instance(&name, true).map(drop);
    assert_eq!(ours.unwrap_err().raw_os_error(), Some(ERROR_ACCESS_DENIED as i32));
}

#[tokio::test]
async fn only_our_user_and_system_may_use_the_pipe_and_the_marker() {
    let folder = Folder::new();
    let listener = IpcListener::bind(folder.socket()).unwrap();
    assert!(is_exact_private_dacl_sddl(&file_dacl_sddl(&folder.socket()).unwrap()).unwrap());
    let us = current_user_sid().unwrap();
    for _ in 0..2 {
        let client = ClientOptions::new().open(&listener.name).unwrap();
        let (served, _) = listener.accept().await.unwrap();
        let Pipe::Server(server) = &served.pipe else { panic!("accepted a client") };
        for (owner, dacl) in [
            (pipe_owner(server).unwrap(), handle_dacl_sddl(server).unwrap()),
            (pipe_owner(&client).unwrap(), handle_dacl_sddl(&client).unwrap()),
        ] {
            assert_eq!(owner, us);
            assert!(is_exact_private_dacl_sddl(&dacl).unwrap(), "{dacl}");
        }
    }
    let (one, _two) = SyncIpcStream::pair().unwrap();
    let pipe = one.0.pipe.lock().unwrap().clone().unwrap();
    assert_eq!(pipe_owner(&*pipe).unwrap(), us);
    assert!(is_exact_private_dacl_sddl(&handle_dacl_sddl(&*pipe).unwrap()).unwrap());
    let stranger = as_nobody(|| ClientOptions::new().write(false).open(&listener.name).map(drop));
    assert_eq!(stranger.unwrap_err().raw_os_error(), Some(ERROR_ACCESS_DENIED as i32));
}

#[tokio::test]
async fn a_client_from_another_computer_is_refused() {
    let over_the_network = |name: &str| name.replacen(r"\\.\", r"\\localhost\", 1);
    let open = new_pipe_name();
    let _open = ServerOptions::new().reject_remote_clients(false).create(&open).unwrap();
    if let Err(error) = ClientOptions::new().open(over_the_network(&open)) {
        eprintln!("skipped: this computer cannot reach its own pipes over the network: {error}");
        return;
    }
    let ours = new_pipe_name();
    let _ours = create_instance(&ours, true).unwrap();
    ClientOptions::new().open(over_the_network(&ours)).unwrap_err();
    ClientOptions::new().open(&ours).unwrap();
}

#[tokio::test]
async fn a_marker_that_cannot_be_trusted_is_refused() {
    let folder = Folder::new();
    let socket = folder.socket();
    assert_eq!(connect_error(&socket).await.kind(), ErrorKind::NotFound);

    let name = new_pipe_name();
    let _server = create_instance(&name, true).unwrap();
    std::fs::write(&socket, &name).unwrap();
    IpcStream::connect(&socket).await.unwrap();
    let _next = create_instance(&name, false).unwrap();
    let random = "0123456789abcdef0123456789abcdef";
    for wrong in [
        String::new(),
        format!("{name}{}", " ".repeat(300)),
        format!("{name}\n"),
        format!("{name}0"),
        name.replacen("loka-", "other-", 1),
        name.replacen(r"\\.\", r"\\localhost\", 1),
        format!(r"\\.\pipe\loka-{random}"),
        format!(r"\\.\pipe\loka--{random}"),
        format!(r"\\.\pipe\loka-1-{}", random.to_uppercase()),
        format!(r"\\.\pipe\loka-1-{}", &random[1..]),
        format!(r"\\.\pipe\loka-+1-{random}"),
        r"C:\Windows\win.ini".to_string(),
    ] {
        std::fs::write(&socket, &wrong).unwrap();
        let error = connect_error(&socket).await;
        assert_eq!(error.to_string(), "the socket file does not name a Loka pipe", "{wrong:?}");
        assert_eq!(error.kind(), ErrorKind::ConnectionRefused);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_marker_that_another_program_holds_is_read_again_for_a_short_time() {
    let folder = Folder::new();
    let listener = IpcListener::bind(folder.socket()).unwrap();
    let hold = || std::fs::OpenOptions::new().read(true).share_mode(0).open(folder.socket()).unwrap();
    for blocking in [false, true] {
        let mut tries = 0;
        loop {
            let held = hold();
            let release = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(30));
                drop(held);
            });
            let connected = if blocking {
                SyncIpcStream::connect(folder.socket()).map(drop)
            } else {
                IpcStream::connect(folder.socket()).await.map(drop)
            };
            release.join().unwrap();
            tries += 1;
            match connected {
                Ok(()) => break,
                Err(error) if tries < TRIES && error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) => {}
                Err(error) => panic!("blocking {blocking}: {error}"),
            }
        }
        let (_served, _) = soon("accept", listener.accept()).await.unwrap();
    }
    let _held = hold();
    assert_eq!(connect_error(&folder.socket()).await.raw_os_error(), Some(ERROR_SHARING_VIOLATION as i32));
}

#[tokio::test]
async fn only_the_first_256_bytes_of_a_marker_are_read() {
    let folder = Folder::new();
    let socket = folder.socket();
    let limit = MARKER_LIMIT as u32;
    assert_eq!(limit, 256);
    std::fs::write(&socket, vec![b'a'; 2 * limit as usize]).unwrap();
    let file = std::fs::OpenOptions::new().read(true).write(true).open(&socket).unwrap();
    assert_ne!(unsafe { LockFile(file.as_raw_handle(), limit, 0, limit, 0) }, 0);
    std::fs::read(&socket).unwrap_err();
    assert_eq!(connect_error(&socket).await.to_string(), "the socket file does not name a Loka pipe");
    remove_marker(&socket, "another name").unwrap();
    assert!(socket.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pipe_that_stays_busy_is_given_up_on_after_5_seconds() {
    let folder = Folder::new();
    let _listener = IpcListener::bind(folder.socket()).unwrap();
    let _first = IpcStream::connect(folder.socket()).await.unwrap();
    let socket = folder.socket();
    let blocking = tokio::spawn(async move {
        let started = Instant::now();
        let error = in_time("the blocking client", move || SyncIpcStream::connect(socket).unwrap_err());
        (error, started.elapsed())
    });
    let started = Instant::now();
    let error = soon("the async client", IpcStream::connect(folder.socket())).await.unwrap_err();
    for (error, took) in [(error, started.elapsed()), blocking.await.unwrap()] {
        assert_eq!((error.kind(), error.to_string()), (ErrorKind::TimedOut, "the pipe stayed busy".to_string()));
        assert!((Duration::from_secs(5)..SLOW_MACHINE).contains(&took), "{took:?}");
    }
}

#[test]
fn the_pipe_is_created_for_our_own_user_even_when_windows_would_choose_another_owner() {
    let descriptor = pipe_descriptor().unwrap();
    let (mut owner, mut defaulted) = (std::ptr::null_mut(), 0);
    assert_ne!(unsafe { GetSecurityDescriptorOwner(descriptor.0, &mut owner, &mut defaulted) }, 0);
    assert!(!owner.is_null(), "Windows would choose the owner");
    assert_eq!(sid_to_string(owner).unwrap(), current_user_sid().unwrap());
}

#[tokio::test]
async fn writing_nothing_is_not_the_end_of_the_connection() {
    let folder = Folder::new();
    let listener = IpcListener::bind(folder.socket()).unwrap();
    let mut client = IpcStream::connect(folder.socket()).await.unwrap();
    let (mut served, _) = listener.accept().await.unwrap();
    for server_writes in [true, false] {
        let (from, to) = if server_writes { (&mut served, &mut client) } else { (&mut client, &mut served) };
        assert_eq!(soon("write nothing", from.write(b"")).await.unwrap(), 0);
        let mut got = [0u8; 1];
        let early = tokio::time::timeout(Duration::from_millis(100), to.read(&mut got)).await;
        assert!(early.is_err(), "the other side saw something: {early:?}");
        soon("write", from.write_all(b"a")).await.unwrap();
        assert_eq!(soon("read", to.read(&mut got)).await.unwrap(), 1);
        assert_eq!(&got, b"a");
    }
    served.write_all(&payload(BIG)).await.unwrap();
    let full = tokio::time::timeout(Duration::from_millis(100), served.write(b"a")).await;
    assert!(full.is_err(), "the pipe must be full: {full:?}");
    assert_eq!(soon("write nothing to a full pipe", served.write(b"")).await.unwrap(), 0);
}

#[tokio::test]
async fn a_caller_can_choose_how_long_it_waits_for_a_busy_pipe() {
    let folder = Folder::new();
    let _listener = IpcListener::bind(folder.socket()).unwrap();
    let _first = connect_within(folder.socket(), Duration::from_millis(500)).unwrap();
    let started = Instant::now();
    let error = connect_within(folder.socket(), Duration::from_millis(500)).unwrap_err();
    let took = started.elapsed();
    assert_eq!((error.kind(), error.to_string()), (ErrorKind::TimedOut, "the pipe stayed busy".to_string()));
    assert!((Duration::from_millis(500)..Duration::from_secs(3)).contains(&took), "{took:?}");
}

#[tokio::test]
async fn a_pipe_that_belongs_to_another_user_is_refused() {
    let theirs = ["wkssvc", "srvsvc", "lsass"]
        .iter()
        .find_map(|name| ClientOptions::new().open(format!(r"\\.\pipe\{name}")).ok())
        .expect("a pipe of Windows itself that we may open");
    assert_ne!(pipe_owner(&theirs).unwrap(), current_user_sid().unwrap());
    let error = opened(Ok(theirs)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionRefused);
    assert_eq!(error.to_string(), "the pipe belongs to another user");

    let folder = Folder::new();
    let name = new_pipe_name();
    let Ok(_server) = pipe_with(&name, "O:BAD:(A;;FA;;;WD)", true) else {
        eprintln!("skipped the second half: only an administrator can create a pipe for another owner");
        return;
    };
    let _next = pipe_with(&name, "O:BAD:(A;;FA;;;WD)", false).unwrap();
    std::fs::write(folder.socket(), &name).unwrap();
    assert_eq!(connect_error(&folder.socket()).await.to_string(), "the pipe belongs to another user");
}

#[tokio::test]
async fn the_marker_of_a_killed_process_is_refused_quickly() {
    let folder = Folder::new();
    let mut server = Second::start("listen", &folder.socket());
    until("the server to listen", || folder.socket().exists()).await;
    IpcStream::connect(folder.socket()).await.unwrap();
    server.0.kill().unwrap();
    server.0.wait().unwrap();
    assert!(folder.socket().exists());
    assert_eq!(connect_error(&folder.socket()).await.kind(), ErrorKind::ConnectionRefused);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unusual_paths_work() {
    let folder = Folder::new();
    let long = (0..6).fold(folder.0.clone(), |path, _| path.join("d".repeat(50)));
    assert!(long.as_os_str().len() > 300);
    for path in [folder.0.join("with a space"), folder.0.join("नमस्ते ünï 日本"), long] {
        let socket = path.join("a b.sock");
        let server = echo_lines(IpcListener::bind(&socket).unwrap());
        answers(&socket).await;
        server.abort();
        let _ = server.await;
        assert!(!std::fs::exists(&socket).unwrap(), "{}", socket.display());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_child_process_does_not_keep_a_connection_open() {
    let folder = Folder::new();
    let listener = IpcListener::bind(folder.socket()).unwrap();
    let (one, mut two) = SyncIpcStream::pair().unwrap();
    let mut child = Second::start("sleep", &folder.socket());
    drop(one);
    two.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
    assert_eq!(two.read(&mut [0u8; 1]).unwrap(), 0);
    assert!(child.0.try_wait().unwrap().is_none(), "the child must still run");
    for server_leaves in [true, false] {
        let mut client = IpcStream::connect(folder.socket()).await.unwrap();
        let (mut served, _) = listener.accept().await.unwrap();
        let mut child = Second::start("sleep", &folder.socket());
        let mut rest = Vec::new();
        let closed = Instant::now();
        if server_leaves {
            drop(served);
            soon("end", client.read_to_end(&mut rest)).await.unwrap();
        } else {
            drop(client);
            soon("end", served.read_to_end(&mut rest)).await.unwrap();
        }
        assert!(closed.elapsed() < Duration::from_secs(1));
        assert!(child.0.try_wait().unwrap().is_none(), "the child must still run");
    }
}

#[tokio::test]
async fn writing_to_a_closed_pipe_is_a_broken_pipe() {
    let folder = Folder::new();
    let listener = IpcListener::bind(folder.socket()).unwrap();
    for server_leaves in [true, false] {
        let client = IpcStream::connect(folder.socket()).await.unwrap();
        let (served, _) = listener.accept().await.unwrap();
        let (gone, mut left) = if server_leaves { (served, client) } else { (client, served) };
        drop(gone);
        let mut byte = [0u8; 1];
        assert_eq!(soon("end", left.read(&mut byte)).await.unwrap(), 0);
        let error = loop {
            if let Err(error) = left.write_all(&byte).await {
                break error;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        };
        assert_eq!(error.kind(), ErrorKind::BrokenPipe);
    }
}
