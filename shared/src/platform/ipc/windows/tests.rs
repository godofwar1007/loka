use super::*;
use std::io::ErrorKind;
use std::process::{Child, Command, Stdio};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED;
use windows_sys::Win32::Security::{ImpersonateAnonymousToken, RevertToSelf};
use windows_sys::Win32::System::Threading::GetCurrentThread;

use crate::platform::windows::{file_dacl_sddl, handle_dacl_sddl, is_exact_private_dacl_sddl};

const ROLE: &str = "LOKA_IPC_ROLE";
const ROLE_PATH: &str = "LOKA_IPC_PATH";
const EXIT_RUNS: &str = "LOKA_IPC_EXIT_RUNS";
const BIG: usize = 5 * 1024 * 1024;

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
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    runtime.block_on(async {
        match role.as_str() {
            "reply and exit" => {
                let listener = step("bind", IpcListener::bind(&path));
                let (stream, _) = step("accept", listener.accept().await);
                let (reader, mut writer) = stream.into_split();
                let mut line = String::new();
                step("read", BufReader::new(reader).read_line(&mut line).await);
                step("write", writer.write_all(&payload(64 * 1024)).await);
                std::process::exit(0);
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
            "sleep" => tokio::time::sleep(Duration::from_secs(60)).await,
            other => panic!("unknown role {other}"),
        }
    });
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
}

async fn connect_error(path: &Path) -> io::Error {
    let started = Instant::now();
    let error = IpcStream::connect(path).await.unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(1), "took {:?}", started.elapsed());
    error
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
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_big_reply_survives_an_immediate_close() {
    let _heavy = HEAVY.read().await;
    let folder = Folder::new();
    let listener = IpcListener::bind(folder.socket()).unwrap();
    let body = std::sync::Arc::new(payload(BIG));
    let sent = body.clone();
    let server = tokio::spawn(async move {
        for _ in 0..50 {
            let (stream, _) = listener.accept().await.unwrap();
            let sent = sent.clone();
            tokio::spawn(async move {
                let (reader, mut writer) = stream.into_split();
                let mut line = String::new();
                BufReader::new(reader).read_line(&mut line).await.unwrap();
                writer.write_all(&sent).await.unwrap();
            });
        }
    });
    for round in 0..50 {
        let mut stream = IpcStream::connect(folder.socket()).await.unwrap();
        stream.write_all(b"go\n").await.unwrap();
        if round % 5 == 0 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let mut got = Vec::new();
        soon("read", stream.read_to_end(&mut got)).await.unwrap();
        assert!(got == body[..], "round {round}: {} of {BIG} bytes", got.len());
    }
    server.await.unwrap();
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
            let body = body.clone();
            running.spawn(async move {
                let mut server = Second::start("reply and exit", &socket);
                until("the server to listen", || socket.exists() || server.0.try_wait().unwrap().is_some()).await;
                let connected = IpcStream::connect(&socket).await;
                let sent = match connected {
                    Ok(mut stream) => stream.write_all(b"go\n").await.map(|_| stream),
                    Err(error) => Err(error),
                };
                let (code, said) = tokio::task::spawn_blocking(move || server.wait()).await.unwrap();
                if code != Some(0) {
                    return Err(format!("server ended with {code:?}: {said}"));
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
    assert!(soon("reply", slowly(&mut stream, BIG)).await == body);
    server.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_server_writes_5_mb_while_its_own_reader_waits() {
    let _alone = HEAVY.write().await;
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
    soon("read", stream.read_exact(&mut got)).await.unwrap();
    stream.write_all(b"ok").await.unwrap();
    let took = soon("server", server).await.unwrap();
    assert!(got == body);
    assert!(took < Duration::from_secs(1), "took {took:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn many_clients_at_once_are_all_answered() {
    let _heavy = HEAVY.read().await;
    let folder = Folder::new();
    let server = echo_lines(IpcListener::bind(folder.socket()).unwrap());
    let mut clients = tokio::task::JoinSet::new();
    for client in 0..64 {
        let socket = folder.socket();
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
    for _ in 0..500 {
        drop(IpcStream::connect(folder.socket()).await.unwrap());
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
    tokio::time::sleep(Duration::from_millis(100)).await;
    let server = echo_lines(listener);
    let mut second = soon("busy client", waiting).await.unwrap().unwrap();
    assert_eq!(soon("ask", ask(&mut second, "back")).await.unwrap(), "back");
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
