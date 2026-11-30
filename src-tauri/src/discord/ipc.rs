use std::io;

use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf};

pub const OP_HANDSHAKE: u32 = 0;
pub const OP_FRAME: u32 = 1;
pub const OP_CLOSE: u32 = 2;
pub const OP_PING: u32 = 3;
pub const OP_PONG: u32 = 4;

const MAX_FRAME: usize = 1 << 20;

#[cfg(windows)]
pub type Stream = tokio::net::windows::named_pipe::NamedPipeClient;
#[cfg(unix)]
pub type Stream = tokio::net::UnixStream;

pub type Reader = ReadHalf<Stream>;
pub type Writer = WriteHalf<Stream>;

pub struct Connected {
    pub reader: Reader,
    pub writer: Writer,
    pub username: Option<String>,
}

pub async fn connect(client_id: &str) -> io::Result<Connected> {
    let mut stream = open().await?;
    write_frame(
        &mut stream,
        OP_HANDSHAKE,
        &json!({ "v": 1, "client_id": client_id }),
    )
    .await?;
    let username = loop {
        let (op, body) = read_frame(&mut stream).await?;
        match op {
            OP_FRAME if body["evt"] == "READY" => {
                break body["data"]["user"]["username"].as_str().map(str::to_owned);
            }
            OP_PING => write_frame(&mut stream, OP_PONG, &body).await?,
            OP_CLOSE => {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionRefused,
                    format!("handshake rejected: {}", body["message"]),
                ));
            }
            _ => {}
        }
    };
    let (reader, writer) = tokio::io::split(stream);
    Ok(Connected {
        reader,
        writer,
        username,
    })
}

pub async fn write_frame<W: AsyncWrite + Unpin>(
    w: &mut W,
    op: u32,
    body: &Value,
) -> io::Result<()> {
    let json = serde_json::to_vec(body)?;
    let len = u32::try_from(json.len()).map_err(|_| io::Error::other("frame too large"))?;
    let mut buf = Vec::with_capacity(8 + json.len());
    buf.extend_from_slice(&op.to_le_bytes());
    buf.extend_from_slice(&len.to_le_bytes());
    buf.extend_from_slice(&json);
    w.write_all(&buf).await?;
    w.flush().await
}

pub async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> io::Result<(u32, Value)> {
    let mut header = [0u8; 8];
    r.read_exact(&mut header).await?;
    let op = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    if len > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("frame of {len} bytes"),
        ));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).await?;
    Ok((op, serde_json::from_slice(&body)?))
}

#[cfg(windows)]
async fn open() -> io::Result<Stream> {
    use tokio::net::windows::named_pipe::ClientOptions;

    let mut last = io::Error::new(io::ErrorKind::NotFound, "Discord pipe not found");
    for i in 0..10 {
        match ClientOptions::new().open(format!(r"\\.\pipe\discord-ipc-{i}")) {
            Ok(client) => return Ok(client),
            Err(e) => last = e,
        }
    }
    Err(last)
}

#[cfg(unix)]
async fn open() -> io::Result<Stream> {
    use std::path::PathBuf;

    let mut bases: Vec<PathBuf> = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"]
        .iter()
        .filter_map(|k| std::env::var_os(k).map(PathBuf::from))
        .collect();
    bases.push(PathBuf::from("/tmp"));

    for base in bases {
        for sub in ["", "app/com.discordapp.Discord", "snap.discord"] {
            for i in 0..10 {
                let path = base.join(sub).join(format!("discord-ipc-{i}"));
                if let Ok(s) = tokio::net::UnixStream::connect(&path).await {
                    return Ok(s);
                }
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "Discord socket not found",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn frame_roundtrip() {
        let (mut a, mut b) = tokio::io::duplex(1024);
        let body = json!({ "cmd": "SET_ACTIVITY", "nonce": "1" });
        write_frame(&mut a, OP_FRAME, &body).await.unwrap();
        let (op, got) = read_frame(&mut b).await.unwrap();
        assert_eq!(op, OP_FRAME);
        assert_eq!(got, body);
    }

    #[tokio::test]
    async fn rejects_oversized_frame() {
        let (mut a, mut b) = tokio::io::duplex(64);
        let mut header = OP_FRAME.to_le_bytes().to_vec();
        header.extend_from_slice(&u32::MAX.to_le_bytes());
        a.write_all(&header).await.unwrap();
        let err = read_frame(&mut b).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }
}
