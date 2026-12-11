use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    Status,
    Reload,
    Shutdown,
    Wipe,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CollectorState {
    pub name: String,
    pub active: bool,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderState {
    pub path: String,
    pub active: bool,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Status {
    pub version: String,
    pub uptime_secs: u64,
    pub rss_kb: u64,
    pub collectors: Vec<CollectorState>,
    #[serde(default)]
    pub folders: Vec<FolderState>,
    pub db_size_bytes: u64,
    pub db_size_warning: bool,
    pub events_today: u64,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Response {
    Ok,
    Status(Status),
    Error { message: String },
}

#[derive(Debug)]
pub enum ClientError {
    NotRunning,
    Io(std::io::Error),
    BadReply(String),
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientError::NotRunning => write!(f, "service is not running"),
            ClientError::Io(e) => write!(f, "socket error: {e}"),
            ClientError::BadReply(e) => write!(f, "bad reply from service: {e}"),
        }
    }
}

impl std::error::Error for ClientError {}

pub fn send(socket: &Path, req: &Request) -> Result<Response, ClientError> {
    let mut stream = match UnixStream::connect(socket) {
        Ok(s) => s,
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Err(ClientError::NotRunning)
        }
        Err(e) => return Err(ClientError::Io(e)),
    };
    let timeout = Some(Duration::from_secs(10));
    let read_timeout = if matches!(req, Request::Wipe) {
        Some(Duration::from_secs(135))
    } else {
        timeout
    };
    stream
        .set_read_timeout(read_timeout)
        .map_err(ClientError::Io)?;
    stream.set_write_timeout(timeout).map_err(ClientError::Io)?;
    let mut line = serde_json::to_string(req).map_err(|e| ClientError::BadReply(e.to_string()))?;
    line.push('\n');
    stream.write_all(line.as_bytes()).map_err(ClientError::Io)?;
    let mut reply = String::new();
    BufReader::new(stream)
        .read_line(&mut reply)
        .map_err(ClientError::Io)?;
    serde_json::from_str(reply.trim()).map_err(|e| ClientError::BadReply(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_wire_format_is_stable() {
        assert_eq!(
            serde_json::to_string(&Request::Status).unwrap(),
            r#"{"cmd":"status"}"#
        );
        assert_eq!(
            serde_json::to_string(&Request::Wipe).unwrap(),
            r#"{"cmd":"wipe"}"#
        );
        let r: Request = serde_json::from_str(r#"{"cmd":"reload"}"#).unwrap();
        assert_eq!(r, Request::Reload);
    }

    #[test]
    fn unknown_command_is_rejected() {
        assert!(serde_json::from_str::<Request>(r#"{"cmd":"explode"}"#).is_err());
    }

    #[test]
    fn response_roundtrip() {
        let s = Response::Status(Status {
            version: "1".into(),
            ..Default::default()
        });
        let text = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<Response>(&text).unwrap(), s);
        let e = Response::Error {
            message: "x".into(),
        };
        assert_eq!(
            serde_json::from_str::<Response>(&serde_json::to_string(&e).unwrap()).unwrap(),
            e
        );
    }

    #[test]
    fn missing_socket_means_not_running() {
        let dir = tempfile::tempdir().unwrap();
        let err = send(&dir.path().join("no.sock"), &Request::Status).unwrap_err();
        assert!(matches!(err, ClientError::NotRunning));
    }
}
