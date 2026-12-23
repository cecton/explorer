//! Frames between an attached client and the daemon: one type byte, a big-endian `u32`
//! length, then the payload.

const MAX_PAYLOAD: usize = 16 * 1024 * 1024;

// A client and a daemon of different builds meet in the handshake, so `Hello`, `Welcome` and
// `Refused` keep their tag and layout forever: the numbers and byte orders below must not
// change for them, whatever else the protocol does.
const TO_DAEMON_HELLO: u8 = 1;
const TO_DAEMON_INPUT: u8 = 2;
const TO_DAEMON_RESIZE: u8 = 3;

const TO_CLIENT_WELCOME: u8 = 1;
const TO_CLIENT_REFUSED: u8 = 2;
const TO_CLIENT_OUTPUT: u8 = 3;
const TO_CLIENT_DETACHED: u8 = 4;
const TO_CLIENT_EXITED: u8 = 5;
const TO_CLIENT_LOADING: u8 = 6;
const TO_CLIENT_LOADED: u8 = 7;

const DETACHED_VOLUNTARY: u8 = 1;
const DETACHED_SWITCH: u8 = 2;

const REFUSED_OTHER_BUILD: u8 = 0;
const REFUSED_ENDING: u8 = 1;
const REFUSED_OTHER_BUILD_UNKNOWN_PID: u8 = 2;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ToDaemon {
    /// Its layout must never change: see the tags above.
    Hello {
        cols: u16,
        rows: u16,
        build_id: String,
    },
    Input(Vec<u8>),
    Resize {
        cols: u16,
        rows: u16,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// `pid` is the app's; `None` when the daemon does not know it.
    OtherBuild { pid: Option<u32> },
    /// The app has exited and the session is only draining: a retry starts a new one.
    Ending,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DetachReason {
    Taken,
    Voluntary,
    /// The app asked the client to leave for the session of this root.
    Switch(camino::Utf8PathBuf),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ToClient {
    /// Its layout must never change: see the tags above.
    Welcome,
    /// Its layout must never change: see the tags above.
    Refused {
        reason: Refusal,
        message: String,
    },
    Output(Vec<u8>),
    Detached(DetachReason),
    /// `tail` is the end of what the app printed, kept only for a non-zero `code`: a crash
    /// message written on the alternate screen is gone once the client leaves it.
    Exited {
        code: i32,
        tail: Vec<u8>,
    },
    /// The environment is taking long to load: the client leaves the app's screen, so what the
    /// source prints, a prompt included, shows as it would in a shell.
    Loading,
    /// The environment is done loading, or was given up: the client goes back to the app's
    /// screen.
    Loaded,
}

fn write_frame(out: &mut impl std::io::Write, kind: u8, payload: &[u8]) -> std::io::Result<()> {
    let mut frame = Vec::with_capacity(5 + payload.len());
    frame.push(kind);
    frame.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    frame.extend_from_slice(payload);
    out.write_all(&frame)?;
    out.flush()
}

fn read_frame(input: &mut impl std::io::Read) -> std::io::Result<(u8, Vec<u8>)> {
    let mut head = [0u8; 5];
    input.read_exact(&mut head)?;
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > MAX_PAYLOAD {
        return Err(invalid("frame too large"));
    }
    let mut payload = vec![0u8; len];
    input.read_exact(&mut payload)?;
    Ok((head[0], payload))
}

fn invalid(message: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, message.to_string())
}

fn put_size(payload: &mut Vec<u8>, cols: u16, rows: u16) {
    payload.extend_from_slice(&cols.to_be_bytes());
    payload.extend_from_slice(&rows.to_be_bytes());
}

fn size(payload: &[u8]) -> std::io::Result<(u16, u16)> {
    match payload {
        [c0, c1, r0, r1, ..] => Ok((
            u16::from_be_bytes([*c0, *c1]),
            u16::from_be_bytes([*r0, *r1]),
        )),
        _ => Err(invalid("short size")),
    }
}

impl ToDaemon {
    pub(crate) fn write(&self, out: &mut impl std::io::Write) -> std::io::Result<()> {
        match self {
            Self::Hello {
                cols,
                rows,
                build_id,
            } => {
                let mut payload = Vec::new();
                put_size(&mut payload, *cols, *rows);
                payload.extend_from_slice(build_id.as_bytes());
                write_frame(out, TO_DAEMON_HELLO, &payload)
            }
            Self::Input(bytes) => write_frame(out, TO_DAEMON_INPUT, bytes),
            Self::Resize { cols, rows } => {
                let mut payload = Vec::new();
                put_size(&mut payload, *cols, *rows);
                write_frame(out, TO_DAEMON_RESIZE, &payload)
            }
        }
    }

    pub(crate) fn read(input: &mut impl std::io::Read) -> std::io::Result<Self> {
        let (kind, payload) = read_frame(input)?;
        match kind {
            TO_DAEMON_HELLO => {
                let (cols, rows) = size(&payload)?;
                let build_id = String::from_utf8_lossy(&payload[4..]).into_owned();
                Ok(Self::Hello {
                    cols,
                    rows,
                    build_id,
                })
            }
            TO_DAEMON_INPUT => Ok(Self::Input(payload)),
            TO_DAEMON_RESIZE => {
                let (cols, rows) = size(&payload)?;
                Ok(Self::Resize { cols, rows })
            }
            _ => Err(invalid("unknown client frame")),
        }
    }
}

impl ToClient {
    pub(crate) fn write(&self, out: &mut impl std::io::Write) -> std::io::Result<()> {
        match self {
            Self::Welcome => write_frame(out, TO_CLIENT_WELCOME, &[]),
            Self::Refused { reason, message } => {
                let mut payload = Vec::new();
                match reason {
                    Refusal::OtherBuild { pid: Some(pid) } => {
                        payload.push(REFUSED_OTHER_BUILD);
                        payload.extend_from_slice(&pid.to_be_bytes());
                    }
                    Refusal::OtherBuild { pid: None } => {
                        payload.push(REFUSED_OTHER_BUILD_UNKNOWN_PID);
                    }
                    Refusal::Ending => payload.push(REFUSED_ENDING),
                }
                payload.extend_from_slice(message.as_bytes());
                write_frame(out, TO_CLIENT_REFUSED, &payload)
            }
            Self::Output(bytes) => write_frame(out, TO_CLIENT_OUTPUT, bytes),
            Self::Detached(DetachReason::Taken) => write_frame(out, TO_CLIENT_DETACHED, &[]),
            Self::Detached(DetachReason::Voluntary) => {
                write_frame(out, TO_CLIENT_DETACHED, &[DETACHED_VOLUNTARY])
            }
            Self::Detached(DetachReason::Switch(root)) => {
                let mut payload = vec![DETACHED_SWITCH];
                payload.extend_from_slice(root.as_str().as_bytes());
                write_frame(out, TO_CLIENT_DETACHED, &payload)
            }
            Self::Exited { code, tail } => {
                let mut payload = code.to_be_bytes().to_vec();
                payload.extend_from_slice(tail);
                write_frame(out, TO_CLIENT_EXITED, &payload)
            }
            Self::Loading => write_frame(out, TO_CLIENT_LOADING, &[]),
            Self::Loaded => write_frame(out, TO_CLIENT_LOADED, &[]),
        }
    }

    pub(crate) fn read(input: &mut impl std::io::Read) -> std::io::Result<Self> {
        let (kind, payload) = read_frame(input)?;
        match kind {
            TO_CLIENT_WELCOME => Ok(Self::Welcome),
            TO_CLIENT_REFUSED => {
                let (reason, message) = match payload.as_slice() {
                    [REFUSED_OTHER_BUILD, p0, p1, p2, p3, message @ ..] => (
                        Refusal::OtherBuild {
                            pid: Some(u32::from_be_bytes([*p0, *p1, *p2, *p3])),
                        },
                        message,
                    ),
                    [REFUSED_ENDING, message @ ..] => (Refusal::Ending, message),
                    [REFUSED_OTHER_BUILD_UNKNOWN_PID, message @ ..] => {
                        (Refusal::OtherBuild { pid: None }, message)
                    }
                    [] | [REFUSED_OTHER_BUILD, ..] => return Err(invalid("short refusal")),
                    _ => return Err(invalid("unknown refusal")),
                };
                Ok(Self::Refused {
                    reason,
                    message: String::from_utf8_lossy(message).into_owned(),
                })
            }
            TO_CLIENT_OUTPUT => Ok(Self::Output(payload)),
            TO_CLIENT_DETACHED => Ok(Self::Detached(match payload.as_slice() {
                [DETACHED_VOLUNTARY, ..] => DetachReason::Voluntary,
                [DETACHED_SWITCH, root @ ..] => {
                    DetachReason::Switch(String::from_utf8_lossy(root).into_owned().into())
                }
                _ => DetachReason::Taken,
            })),
            TO_CLIENT_EXITED => {
                let [c0, c1, c2, c3, tail @ ..] = payload.as_slice() else {
                    return Err(invalid("short exit code"));
                };
                Ok(Self::Exited {
                    code: i32::from_be_bytes([*c0, *c1, *c2, *c3]),
                    tail: tail.to_vec(),
                })
            }
            TO_CLIENT_LOADING => Ok(Self::Loading),
            TO_CLIENT_LOADED => Ok(Self::Loaded),
            _ => Err(invalid("unknown daemon frame")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        let mut buffer = Vec::new();
        let hello = ToDaemon::Hello {
            cols: 120,
            rows: 40,
            build_id: "/bin/explorer:7".into(),
        };
        hello.write(&mut buffer).unwrap();
        ToDaemon::Input(b"ls\n".to_vec())
            .write(&mut buffer)
            .unwrap();
        ToDaemon::Resize { cols: 80, rows: 24 }
            .write(&mut buffer)
            .unwrap();
        let mut reader = buffer.as_slice();
        assert_eq!(ToDaemon::read(&mut reader).unwrap(), hello);
        assert_eq!(
            ToDaemon::read(&mut reader).unwrap(),
            ToDaemon::Input(b"ls\n".to_vec())
        );
        assert_eq!(
            ToDaemon::read(&mut reader).unwrap(),
            ToDaemon::Resize { cols: 80, rows: 24 }
        );

        let mut buffer = Vec::new();
        for frame in [
            ToClient::Welcome,
            ToClient::Refused {
                reason: Refusal::OtherBuild { pid: Some(42) },
                message: "no".into(),
            },
            ToClient::Refused {
                reason: Refusal::OtherBuild { pid: None },
                message: "unknown".into(),
            },
            ToClient::Refused {
                reason: Refusal::Ending,
                message: "over".into(),
            },
            ToClient::Output(vec![0, 255]),
            ToClient::Detached(DetachReason::Taken),
            ToClient::Detached(DetachReason::Voluntary),
            ToClient::Detached(DetachReason::Switch("/repos/other".into())),
            ToClient::Exited {
                code: -3,
                tail: b"boom".to_vec(),
            },
            ToClient::Loading,
            ToClient::Loaded,
        ] {
            frame.write(&mut buffer).unwrap();
        }
        let mut reader = buffer.as_slice();
        assert_eq!(ToClient::read(&mut reader).unwrap(), ToClient::Welcome);
        assert_eq!(
            ToClient::read(&mut reader).unwrap(),
            ToClient::Refused {
                reason: Refusal::OtherBuild { pid: Some(42) },
                message: "no".into(),
            }
        );
        assert_eq!(
            ToClient::read(&mut reader).unwrap(),
            ToClient::Refused {
                reason: Refusal::OtherBuild { pid: None },
                message: "unknown".into(),
            }
        );
        assert_eq!(
            ToClient::read(&mut reader).unwrap(),
            ToClient::Refused {
                reason: Refusal::Ending,
                message: "over".into(),
            }
        );
        assert_eq!(
            ToClient::read(&mut reader).unwrap(),
            ToClient::Output(vec![0, 255])
        );
        assert_eq!(
            ToClient::read(&mut reader).unwrap(),
            ToClient::Detached(DetachReason::Taken)
        );
        assert_eq!(
            ToClient::read(&mut reader).unwrap(),
            ToClient::Detached(DetachReason::Voluntary)
        );
        assert_eq!(
            ToClient::read(&mut reader).unwrap(),
            ToClient::Detached(DetachReason::Switch("/repos/other".into()))
        );
        assert_eq!(
            ToClient::read(&mut reader).unwrap(),
            ToClient::Exited {
                code: -3,
                tail: b"boom".to_vec(),
            }
        );
        assert_eq!(ToClient::read(&mut reader).unwrap(), ToClient::Loading);
        assert_eq!(ToClient::read(&mut reader).unwrap(), ToClient::Loaded);
    }

    #[test]
    fn oversized_frames_are_refused() {
        let mut frame = vec![TO_CLIENT_OUTPUT];
        frame.extend_from_slice(&u32::MAX.to_be_bytes());
        assert!(ToClient::read(&mut frame.as_slice()).is_err());
    }
}
