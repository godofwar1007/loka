use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use futures_util::{SinkExt, StreamExt};
use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

use loka_shared::terminal::{login_shell, TerminalJob, TermFrame};

use crate::remote_runner::RunnerApi;

const OUT_READ_MAX: usize = 32 * 1024;
const OUT_QUEUE_CHUNKS: usize = 8;
const EXIT_DRAIN_IDLE: Duration = Duration::from_millis(100);
const PING_EVERY: Duration = Duration::from_secs(25);
pub const SHELLS_OFF_FILE: &str = "terminals.off";
pub const SHELLS_OFF_TEXT: &str = loka_shared::platform::SHELLS_OFF_TEXT;

pub fn shells_allowed(root: &Path) -> bool {
    loka_shared::platform::SUPPORTS_TERMINALS && std::fs::symlink_metadata(root.join(SHELLS_OFF_FILE)).is_err()
}

fn start_dir(root: &Path) -> PathBuf {
    let workspaces = root.join("workspaces");
    if workspaces.is_dir() {
        workspaces
    } else {
        root.to_path_buf()
    }
}

pub(crate) type ApiSocket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

pub(crate) async fn connect_api(api: &RunnerApi, session: uuid::Uuid) -> Result<ApiSocket> {
    let url = api.terminal_socket_url(session);
    let mut request = url.as_str().into_client_request().context("invalid terminal socket url")?;
    request.headers_mut().insert(
        "Authorization",
        format!("Runner {}", api.runner_token()).parse().context("invalid runner token")?,
    );
    let (socket, _) = tokio_tungstenite::connect_async_with_config(request, None, true)
        .await
        .context("terminal socket connect failed")?;
    Ok(socket)
}

pub async fn run_session(api: &RunnerApi, root: &Path, job: TerminalJob) -> Result<()> {
    if job.kind == loka_shared::terminal::BROWSER {
        return crate::browser_view::run_session(api, root, job).await;
    }
    let (mut ws_write, mut ws_read) = connect_api(api, job.id).await?.split();
    if !shells_allowed(root) {
        send_frame(&mut ws_write, &TermFrame::Error { message: SHELLS_OFF_TEXT.into() }).await?;
        send_frame(&mut ws_write, &TermFrame::Bye { reason: SHELLS_OFF_TEXT.into() }).await?;
        return Ok(());
    }
    let cwd = start_dir(root);
    let pair = native_pty_system()
        .openpty(PtySize { rows: (job.rows as u16).max(2), cols: (job.cols as u16).max(10), pixel_width: 0, pixel_height: 0 })
        .context("openpty failed")?;
    let shell = login_shell();
    let launch = crate::cli::job_std_command(&shell);
    let mut command = CommandBuilder::from_argv(
        std::iter::once(launch.get_program()).chain(launch.get_args()).map(ToOwned::to_owned).collect(),
    );
    command.args(["-l", "-i"]);
    command.cwd(&cwd);
    command.env_clear();
    for (key, value) in std::env::vars() {
        let keep = matches!(key.as_str(), "HOME" | "USER" | "LOGNAME" | "PATH" | "TMPDIR" | "SSH_AUTH_SOCK" | "LANG") || key.starts_with("LC_");
        if keep {
            command.env(key, value);
        }
    }
    for (key, value) in launch.get_envs() {
        if let Some(value) = value {
            command.env(key, value);
        }
    }
    #[cfg(unix)]
    if crate::cli::job_user().is_some() {
        command.umask(Some(crate::cli::JOB_UMASK));
    }
    if std::env::var("PATH").is_err() {
        command.env("PATH", "/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin");
    }
    command.env("SHELL", &shell);
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    command.env("TERM_PROGRAM", "Loka");
    let mut child = pair.slave.spawn_command(command).context("failed to start the login shell")?;
    drop(pair.slave);
    let mut killer = child.clone_killer();
    let mut reader = pair.master.try_clone_reader().context("pty reader failed")?;
    let mut writer = pair.master.take_writer().context("pty writer failed")?;
    let master = pair.master;
    let (out_tx, out_rx) = mpsc::channel::<Vec<u8>>(OUT_QUEUE_CHUNKS);
    std::thread::spawn(move || {
        let mut buffer = [0u8; OUT_READ_MAX];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if out_tx.blocking_send(buffer[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let (exit_tx, exit_rx) = mpsc::unbounded_channel::<Option<i32>>();
    std::thread::spawn(move || {
        let code = child.wait().ok().map(|status| status.exit_code() as i32);
        let _ = exit_tx.send(code);
    });
    if let Err(error) = send_frame(&mut ws_write, &TermFrame::Hello { cols: job.cols as u16, rows: job.rows as u16, cwd: cwd.display().to_string(), shell: loka_shared::terminal::shell_name(&shell) }).await {
        let _ = killer.kill();
        return Err(error);
    }
    let outgoing = pump_output(&mut ws_write, out_rx, exit_rx);
    let incoming = async move {
        loop {
            match ws_read.next().await {
                Some(Ok(Message::Text(text))) => {
                    let Ok(frame) = serde_json::from_str::<TermFrame>(text.as_str()) else { continue };
                    match frame {
                        TermFrame::In { data } => {
                            let _ = writer.write_all(data.as_bytes());
                            let _ = writer.flush();
                        }
                        TermFrame::Resize { cols, rows } => {
                            let _ = master.resize(PtySize { rows: rows.max(2), cols: cols.max(10), pixel_width: 0, pixel_height: 0 });
                        }
                        TermFrame::Close { .. } => break,
                        _ => {}
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                Some(Ok(_)) => {}
            }
        }
    };
    let result = tokio::select! {
        result = outgoing => result.map(Some),
        _ = incoming => Ok(None),
    };
    let _ = killer.kill();
    if let Ok(Some(reason)) = &result {
        tracing::debug!(%reason, "Terminal session ended");
    }
    result.map(|_| ())
}

async fn pump_output<W>(
    write: &mut W,
    mut output: mpsc::Receiver<Vec<u8>>,
    mut exit: mpsc::UnboundedReceiver<Option<i32>>,
) -> Result<String>
where
    W: futures_util::Sink<Message> + Unpin,
    W::Error: std::error::Error + Send + Sync + 'static,
{
    let mut ping = tokio::time::interval(PING_EVERY);
    ping.tick().await;
    let mut code: Option<Option<i32>> = None;
    let mut output_open = true;
    let drain = tokio::time::sleep(EXIT_DRAIN_IDLE);
    tokio::pin!(drain);
    loop {
        tokio::select! {
            chunk = output.recv(), if output_open => match chunk {
                Some(bytes) => {
                    send_frame(write, &TermFrame::Out { data: STANDARD.encode(bytes) }).await?;
                    if code.is_some() {
                        drain.as_mut().reset(tokio::time::Instant::now() + EXIT_DRAIN_IDLE);
                    }
                }
                None => {
                    output_open = false;
                    if let Some(code) = code {
                        return send_bye(write, code).await;
                    }
                }
            },
            received = exit.recv(), if code.is_none() => {
                let received = received.flatten();
                code = Some(received);
                if !output_open {
                    return send_bye(write, received).await;
                }
                drain.as_mut().reset(tokio::time::Instant::now() + EXIT_DRAIN_IDLE);
            },
            _ = &mut drain, if code.is_some() => {
                if output.is_empty() {
                    return send_bye(write, code.flatten()).await;
                }
                drain.as_mut().reset(tokio::time::Instant::now() + EXIT_DRAIN_IDLE);
            },
            _ = ping.tick() => {
                write.send(Message::Ping(Vec::new().into())).await?;
            }
        }
    }
}

async fn send_bye<W>(write: &mut W, code: Option<i32>) -> Result<String>
where
    W: futures_util::Sink<Message> + Unpin,
    W::Error: std::error::Error + Send + Sync + 'static,
{
    let reason = match code {
        Some(code) if code != 0 => format!("shell exited ({code})"),
        _ => "shell exited".to_string(),
    };
    send_frame(write, &TermFrame::Bye { reason: reason.clone() }).await?;
    Ok(reason)
}

pub(crate) async fn send_frame<W>(write: &mut W, frame: &TermFrame) -> Result<()>
where
    W: futures_util::Sink<Message> + Unpin,
    W::Error: std::error::Error + Send + Sync + 'static,
{
    let text = serde_json::to_string(frame)?;
    write.send(Message::Text(text.into())).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    #[derive(Default)]
    struct Messages(Vec<Message>);

    impl futures_util::Sink<Message> for Messages {
        type Error = std::io::Error;

        fn poll_ready(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn start_send(mut self: Pin<&mut Self>, item: Message) -> Result<(), Self::Error> {
            self.0.push(item);
            Ok(())
        }

        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn poll_close(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn output_is_bounded_and_drains_before_exit() {
        let (output_tx, output_rx) = mpsc::channel(OUT_QUEUE_CHUNKS);
        for byte in 0..OUT_QUEUE_CHUNKS {
            output_tx.try_send(vec![byte as u8]).unwrap();
        }
        assert!(matches!(output_tx.try_send(vec![255]), Err(mpsc::error::TrySendError::Full(_))));

        let (exit_tx, exit_rx) = mpsc::unbounded_channel();
        exit_tx.send(Some(3)).unwrap();
        drop(exit_tx);
        drop(output_tx);
        let mut sent = Messages::default();
        let reason = pump_output(&mut sent, output_rx, exit_rx).await.unwrap();

        let frames = sent
            .0
            .into_iter()
            .map(|message| match message {
                Message::Text(text) => serde_json::from_str::<TermFrame>(text.as_str()).unwrap(),
                _ => panic!("unexpected terminal message"),
            })
            .collect::<Vec<_>>();
        assert_eq!(reason, "shell exited (3)");
        assert_eq!(frames.len(), OUT_QUEUE_CHUNKS + 1);
        for (index, frame) in frames[..OUT_QUEUE_CHUNKS].iter().enumerate() {
            assert_eq!(frame, &TermFrame::Out { data: STANDARD.encode([index as u8]) });
        }
        assert_eq!(frames.last(), Some(&TermFrame::Bye { reason }));
    }

    #[tokio::test]
    async fn exit_waits_for_quiet_when_the_pty_stays_open() {
        let (_output_tx, output_rx) = mpsc::channel(OUT_QUEUE_CHUNKS);
        let (exit_tx, exit_rx) = mpsc::unbounded_channel();
        exit_tx.send(Some(0)).unwrap();
        drop(exit_tx);
        let mut sent = Messages::default();
        let pump = pump_output(&mut sent, output_rx, exit_rx);
        tokio::pin!(pump);

        assert!(tokio::time::timeout(EXIT_DRAIN_IDLE / 2, &mut pump).await.is_err());
        assert_eq!(tokio::time::timeout(EXIT_DRAIN_IDLE * 2, &mut pump).await.unwrap().unwrap(), "shell exited");
    }

    #[tokio::test]
    async fn output_that_arrives_after_exit_precedes_bye() {
        let (output_tx, output_rx) = mpsc::channel(OUT_QUEUE_CHUNKS);
        let (exit_tx, exit_rx) = mpsc::unbounded_channel();
        exit_tx.send(Some(0)).unwrap();
        drop(exit_tx);
        tokio::spawn(async move {
            tokio::time::sleep(EXIT_DRAIN_IDLE / 4).await;
            output_tx.send(b"last line".to_vec()).await.unwrap();
        });
        let mut sent = Messages::default();

        pump_output(&mut sent, output_rx, exit_rx).await.unwrap();

        assert_eq!(sent.0.len(), 2);
        let first = match &sent.0[0] {
            Message::Text(text) => serde_json::from_str::<TermFrame>(text.as_str()).unwrap(),
            _ => panic!("unexpected terminal message"),
        };
        assert_eq!(first, TermFrame::Out { data: STANDARD.encode(b"last line") });
        let last = match &sent.0[1] {
            Message::Text(text) => serde_json::from_str::<TermFrame>(text.as_str()).unwrap(),
            _ => panic!("unexpected terminal message"),
        };
        assert_eq!(last, TermFrame::Bye { reason: "shell exited".to_string() });
    }

    #[test]
    fn shells_allowed_and_off_text_match_platform() {
        let dir = std::env::temp_dir().join(format!("loka-term-allow-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        if cfg!(windows) {
            assert!(!shells_allowed(&dir));
            assert!(SHELLS_OFF_TEXT.contains("Windows"));
            assert!(!SHELLS_OFF_TEXT.contains("Mac"));
        } else {
            assert!(shells_allowed(&dir));
            std::fs::write(dir.join(SHELLS_OFF_FILE), b"").unwrap();
            assert!(!shells_allowed(&dir));
            assert!(SHELLS_OFF_TEXT.contains("Mac"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
