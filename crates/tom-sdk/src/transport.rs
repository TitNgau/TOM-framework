//! Local request/reply transport for one continuously owned Project.
use crate::{Access, Error, Result, Session};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::{
        fs::{FileTypeExt, MetadataExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    time::Duration,
};

const LIMIT: u64 = 4 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(45);

pub struct Tokens {
    pub editor: String,
    pub reader: String,
    pub observer: String,
}
impl Tokens {
    fn access(&self, s: &str) -> Option<Access> {
        if s == self.editor {
            Some(Access::Full)
        } else if s == self.reader {
            Some(Access::Read)
        } else if s == self.observer {
            Some(Access::Query)
        } else {
            None
        }
    }
    fn valid(&self) -> bool {
        let values = [&self.editor, &self.reader, &self.observer];
        values.iter().all(|s| s.len() >= 16)
            && self.editor != self.reader
            && self.editor != self.observer
            && self.reader != self.observer
    }
}

struct SocketFile(PathBuf, (u64, u64));
impl Drop for SocketFile {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.0).is_ok_and(|meta| socket_identity(&meta) == Some(self.1)) {
            let _ = fs::remove_file(&self.0);
        }
    }
}
fn socket_identity(meta: &fs::Metadata) -> Option<(u64, u64)> {
    meta.file_type()
        .is_socket()
        .then(|| (meta.dev(), meta.ino()))
}

fn bind_local(path: &Path) -> Result<(UnixListener, SocketFile)> {
    let listener = match UnixListener::bind(path) {
        Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
            let identity = socket_identity(&fs::symlink_metadata(path)?);
            if identity.is_none()
                || !matches!(UnixStream::connect(path), Err(error)
                if error.kind() == io::ErrorKind::ConnectionRefused)
                || socket_identity(&fs::symlink_metadata(path)?) != identity
            {
                return Err(error.into());
            }
            fs::remove_file(path)?;
            UnixListener::bind(path)?
        }
        result => result?,
    };
    let metadata = fs::symlink_metadata(path)?;
    let identity = socket_identity(&metadata).ok_or_else(|| Error::invalid("socket identity"))?;
    Ok((listener, SocketFile(path.to_path_buf(), identity)))
}

fn configure(stream: &UnixStream) -> Result<()> {
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    Ok(())
}
fn receive(stream: &UnixStream) -> Result<Value> {
    let mut line = Vec::new();
    let mut reader = BufReader::new(stream).take(LIMIT + 1);
    reader.read_until(b'\n', &mut line)?;
    if line.len() as u64 > LIMIT || line.last() != Some(&b'\n') {
        return Err(Error::invalid("protocol frame"));
    }
    Ok(serde_json::from_slice(&line)?)
}
fn send(stream: &mut UnixStream, value: &Value) -> Result<()> {
    let mut bytes = serde_json::to_vec(value)?;
    bytes.push(b'\n');
    if bytes.len() as u64 > LIMIT {
        return Err(Error::invalid("response budget"));
    }
    stream.write_all(&bytes)?;
    Ok(())
}
pub fn serve(path: &Path, mut session: Session, tokens: &Tokens) -> Result<()> {
    if !tokens.valid() {
        return Err(Error::invalid(
            "distinct tokens of at least 16 characters required",
        ));
    }
    let parent = path
        .parent()
        .ok_or_else(|| Error::invalid("socket directory"))?;
    if fs::metadata(parent)?.permissions().mode() & 0o077 != 0 {
        return Err(Error::invalid("socket parent directory must be private"));
    }
    let (listener, _socket) = bind_local(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    for connection in listener.incoming() {
        let mut stream = connection?;
        configure(&stream)?;
        let mut stop = false;
        let reply = (|| {
            let request = receive(&stream)?;
            if request["protocol"] != "1" {
                return Err(Error::invalid("protocol version"));
            }
            let access = request["token"]
                .as_str()
                .and_then(|token| tokens.access(token))
                .ok_or(Error::Denied)?;
            if request["request"]["op"] == "stop" {
                if access != Access::Full {
                    return Err(Error::Denied);
                }
                stop = true;
                return Ok(json!({"stopping":true}));
            }
            session.call(access, &request["request"])
        })();
        let reply = match reply {
            Ok(result) => json!({"ok":true,"result":result}),
            Err(e) => json!({"ok":false,"code":e.code(),"error":e.to_string()}),
        };
        if let Err(error) = send(&mut stream, &reply) {
            let _ = send(
                &mut stream,
                &json!({"ok":false,"code":error.code(),"error":error.to_string()}),
            );
        }
        if stop {
            break;
        }
    }
    Ok(())
}
pub fn call(path: &Path, token: &str, request: Value) -> Result<Value> {
    let mut stream = UnixStream::connect(path)?;
    configure(&stream)?;
    send(
        &mut stream,
        &json!({"protocol":"1","token":token,"request":request}),
    )?;
    receive(&stream)
}
