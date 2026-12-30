//! The turn's side of `explorer agent`: starts the process, applies every event it writes
//! to the turn's recorder (which stays the only writer of the node), and feeds it what the
//! user sends while it works. A run stops the process and its group before it returns.

use std::sync::OnceLock;
use std::time::Duration;

/// How long a cancelled run's output is still read, for what it wrote before it stopped.
pub(crate) const DRAIN: Duration = Duration::from_secs(1);

/// Where the parent logs, passed on to the agent processes it starts.
static LOG: OnceLock<(String, tracing_core::LevelFilter)> = OnceLock::new();

/// Records where the parent logs, so the agent processes it starts log to the same file.
pub fn set_log(file: &str, level: tracing_core::LevelFilter) {
    // Absolute: the agent runs in its turn's copy, where a relative path is another file.
    let file = std::path::absolute(file)
        .ok()
        .and_then(|path| camino::Utf8PathBuf::from_path_buf(path).ok())
        .map_or_else(|| file.to_string(), camino::Utf8PathBuf::into_string);
    let _ = LOG.set((file, level));
}

/// The file [`set_log`] was given.
pub fn log_file() -> Option<&'static camino::Utf8Path> {
    LOG.get().map(|(file, _)| camino::Utf8Path::new(file))
}

/// The command that starts `explorer agent`.
fn command(
    sandbox: Option<&crate::agent::workspace::Sandbox>,
    socket: Option<&camino::Utf8Path>,
) -> tokio::process::Command {
    // The program of this process, even if the file was replaced since it started.
    #[cfg(not(test))]
    let (program, args) = (std::path::PathBuf::from("/proc/self/exe"), ["agent"]);
    // A test binary is not `explorer`: it runs the one test that stands in for it.
    #[cfg(test)]
    let (program, args) = (
        std::env::current_exe().expect("the test binary has a path"),
        ["--exact", "agent::child::tests::as_agent", "--nocapture"],
    );
    let mut command = match sandbox {
        Some(sandbox) => sandbox.command(&program, socket),
        None => tokio::process::Command::new(&program),
    };
    command.args(args);
    #[cfg(test)]
    command.env(crate::agent::child::AS_AGENT, "1");
    if let Some((file, level)) = LOG.get() {
        command.args([
            "--log-file",
            file,
            "--log-level",
            &level.to_string().to_lowercase(),
        ]);
    }
    command
}

/// The error of a run that stopped because its turn was cancelled.
pub(crate) const CANCELLED: &str = crate::conversation::CANCELLED_ERROR;

/// What the turn asks of a run besides what it records.
pub struct Closing<'a> {
    pub sandbox: Option<&'a crate::agent::workspace::Sandbox>,
    /// A commit turn: the repository to ask for a commit while its tree is dirty.
    pub commit_root: Option<&'a camino::Utf8Path>,
    /// Set by the turn to cancel the run.
    pub cancel: tokio::sync::watch::Receiver<bool>,
}

/// Runs `start` in a child process, recording into `recorder`; the process is gone on return.
pub async fn run(
    start: &crate::agent::wire::Start,
    closing: Closing<'_>,
    recorder: &mut crate::agent::turn::live::Recorder,
) -> Result<(), String> {
    // A turn cancelled before its run started starts none.
    if *closing.cancel.borrow() {
        return Err(CANCELLED.to_string());
    }
    let mut child = crate::util::process::ChildGuard::spawn_piped(
        &mut command(closing.sandbox, start.socket.as_deref()),
        |e| format!("failed to start the agent process: {e}"),
    )?;
    let result = drive(&mut child, start, closing, recorder).await;
    let _ = child.stop().await;
    result
}

/// Feeds the process `start`, then applies what it reports until it finishes.
async fn drive(
    child: &mut crate::util::process::ChildGuard,
    start: &crate::agent::wire::Start,
    closing: Closing<'_>,
    recorder: &mut crate::agent::turn::live::Recorder,
) -> Result<(), String> {
    use crate::agent::wire::{Command, Event, Report};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
    let injector = recorder.injector();
    // The recorder may come from a run that closed it when it finished.
    injector.open();
    let mut stdin = child
        .child_mut()
        .stdin
        .take()
        .expect("spawn_piped pipes the child's stdin");
    let stdout = child
        .child_mut()
        .stdout
        .take()
        .expect("spawn_piped pipes the child's stdout");
    let stderr = child.child_mut().stderr.take().map(|mut stderr| {
        tokio::spawn(async move {
            let mut text = String::new();
            let _ = stderr.read_to_string(&mut text).await;
            text
        })
    });
    // A child that refuses its start says why on stderr, which is the reason reported.
    let start_failed = stdin
        .write_all(crate::agent::wire::line(start).as_bytes())
        .await
        .err();

    let mut lines = tokio::io::BufReader::new(stdout).split(b'\n');
    let mut cancel = closing.cancel;
    // Set once cancelled: the process is stopped, and its output is read until then.
    let mut drain_until: Option<tokio::time::Instant> = None;
    let mut nudges = 0;
    // Whether an answer is streaming: its text is recorded once the child says so.
    let mut streaming = false;
    let mut finished: Option<Option<String>> = None;
    // A JSON line that is no event: the child may wait for a reply to it, so the run fails.
    let mut garbled: Option<String> = None;
    while start_failed.is_none() && finished.is_none() {
        let next = match drain_until {
            Some(deadline) => match tokio::time::timeout_at(deadline, lines.next_segment()).await {
                Ok(next) => next,
                Err(_) => break,
            },
            None => tokio::select! {
                biased;
                _ = cancel.wait_for(|cancelled| *cancelled) => {
                    crate::util::process::kill_group(child.pid(), libc::SIGTERM);
                    drain_until = Some(tokio::time::Instant::now() + DRAIN);
                    continue;
                }
                next = lines.next_segment() => next,
            },
        };
        let Ok(Some(line)) = next else {
            break;
        };
        let event = match serde_json::from_slice::<Event>(&line) {
            Ok(event) => event,
            Err(error) if line.first() == Some(&b'{') => {
                garbled = Some(format!("the agent process wrote a bad event: {error}"));
                break;
            }
            // Other output, like a test harness's, is no business of this turn.
            Err(_) => continue,
        };
        let reply = match event {
            Event::Report { report } => {
                match report {
                    Report::BeginAnswer => streaming = true,
                    Report::Message { .. }
                    | Report::FlushPartialAnswer
                    | Report::AnswerCallsTools => streaming = false,
                    _ => {}
                }
                recorder.apply(report);
                None
            }
            // A cancelled run starts no round and asks for no commit.
            Event::Poll | Event::Settle if drain_until.is_some() => None,
            // The child reports what it read, so the queue gives it up only once read.
            Event::Poll => Some(Command::Messages {
                contents: injector.queued(),
            }),
            Event::Injected { content } => {
                injector.wrote(&content);
                None
            }
            Event::Settle => {
                // Looked for before the turn closes; a message sent meanwhile drops it.
                let nudge = match closing.commit_root {
                    Some(root) if injector.queued().is_empty() => {
                        crate::agent::context::next_commit_nudge(root, nudges).await?
                    }
                    _ => None,
                };
                // A cancel that landed during the wait above still asks for no commit.
                if *cancel.borrow() {
                    return Err(CANCELLED.to_string());
                }
                // Looked at and closed under one lock, so no message slips in between.
                match injector.settle(nudge.is_none()) {
                    Some(contents) => Some(Command::Messages { contents }),
                    None => Some(match nudge {
                        Some(message) => {
                            nudges += 1;
                            recorder.message(&message);
                            Command::Note { message }
                        }
                        None => Command::Finish,
                    }),
                }
            }
            Event::Finished { error } => {
                finished = Some(error);
                None
            }
        };
        if let Some(reply) = reply {
            // A child that is gone shows as the end of its output.
            if stdin
                .write_all(crate::agent::wire::line(&reply).as_bytes())
                .await
                .is_err()
            {
                break;
            }
            let _ = stdin.flush().await;
        }
    }
    // Only `streaming` holds text the transcript lacks: a recorded answer is not repeated.
    if streaming {
        recorder.flush_partial_answer();
    }
    // A line cut short by the stop is no bad event, so the cancel is checked first.
    if drain_until.is_some() {
        return Err(CANCELLED.to_string());
    }
    if let Some(error) = garbled {
        // The child may have said why on stderr (a panic, say): that reason comes first.
        drop(stdin);
        let _ = child.stop().await;
        let stderr = match stderr {
            Some(reader) => tokio::time::timeout(DRAIN, reader)
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default(),
            None => String::new(),
        };
        return Err(crate::util::process::stderr_reason(&stderr).map_or(error, str::to_string));
    }
    // Closes the child's input: it has nothing more to wait for.
    drop(stdin);
    let status = child.finish().await;
    let stderr = match stderr {
        Some(reader) => reader.await.unwrap_or_default(),
        None => String::new(),
    };
    match finished {
        Some(None) => Ok(()),
        Some(Some(error)) => Err(error),
        None => Err(
            match (
                crate::util::process::stderr_reason(&stderr),
                start_failed,
                status,
            ) {
                (Some(reason), _, _) => reason.to_string(),
                (None, Some(error), _) => {
                    format!("the agent process did not take its start: {error}")
                }
                (None, None, Ok(status)) => {
                    format!("the agent process ended without a result ({status})")
                }
                (None, None, Err(e)) => {
                    format!("the agent process could not be waited for: {e}")
                }
            },
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(system: &str) -> crate::agent::wire::Start {
        use crate::agent::llm::LlmTarget;
        use crate::agent::wire::Start;
        use crate::knowledge::Access;
        use crate::model_spec::Effort;
        Start {
            target: LlmTarget {
                url: "http://127.0.0.1:1".to_string(),
                token: String::new(),
                model: "model".to_string(),
                effort: Effort::Default,
            },
            session: "root".to_string(),
            system: system.to_string(),
            messages: Vec::new(),
            root: camino::Utf8PathBuf::from("/"),
            node: "n".to_string(),
            node_dir: camino::Utf8PathBuf::from("/"),
            mcp: Vec::new(),
            socket: None,
            agents: None,
            repeat_limit: 0,
            compact: false,
            knowledge: Access::Write,
        }
    }

    fn recorder() -> crate::agent::turn::live::Recorder {
        use crate::agent::turn::live::{LiveTurn, Recorder};
        let live = std::sync::Arc::new(parking_lot::Mutex::new(LiveTurn::new()));
        Recorder::new(live, camino::Utf8PathBuf::from("/"))
    }

    #[tokio::test]
    async fn a_run_cancelled_before_it_starts_starts_nothing() {
        let mut recorder = recorder();
        recorder.live.lock().closed = true;
        let (_tx, cancel) = tokio::sync::watch::channel(true);
        let closing = Closing {
            sandbox: None,
            commit_root: None,
            cancel,
        };
        let result = run(&start(""), closing, &mut recorder).await;
        assert_eq!(result.err().as_deref(), Some(CANCELLED));
        // Starting a run reopens the turn, so a closed one never started.
        assert!(recorder.live.lock().closed);
    }

    #[tokio::test]
    async fn a_garbled_event_fails_the_run_with_the_reason_the_child_gave() {
        for (stderr, expected) in [
            ("", "the agent process wrote a bad event"),
            ("it panicked: boom", "it panicked: boom"),
        ] {
            let mut recorder = recorder();
            let (_tx, cancel) = tokio::sync::watch::channel(false);
            let closing = Closing {
                sandbox: None,
                commit_root: None,
                cancel,
            };
            let system = format!("{}{stderr}", crate::agent::child::GARBLE);
            let result = run(&start(&system), closing, &mut recorder).await;
            let error = result.expect_err("a garbled line fails the run");
            assert!(error.starts_with(expected), "{error}");
        }
    }
}
