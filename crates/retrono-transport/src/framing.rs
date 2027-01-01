use retrono_core::{CoreError, CoreResult};
use serde::{Serialize, de::DeserializeOwned};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const MAX_FRAME_LEN: usize = 32 * 1024 * 1024;
pub const MAX_CONTROL_FRAME_LEN: usize = 256 * 1024;
pub const MAX_COMMAND_FRAME_LEN: usize = 2 * 1024 * 1024;
const READ_CHUNK_LEN: usize = 64 * 1024;

pub async fn write_frame<W, T>(writer: &mut W, msg: &T) -> CoreResult<()>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let payload = postcard::to_stdvec(msg)
        .map_err(|e| CoreError::Backend(format!("postcard encode failed: {e}")))?;
    if payload.len() > MAX_FRAME_LEN {
        return Err(CoreError::Backend("frame exceeds max length".into()));
    }
    let len = payload.len() as u32;
    let mut frame = Vec::with_capacity(4 + payload.len());
    frame.extend_from_slice(&len.to_be_bytes());
    frame.extend_from_slice(&payload);
    writer.write_all(&frame).await?;
    writer.flush().await?;
    Ok(())
}

pub async fn read_frame<R, T>(reader: &mut R) -> CoreResult<Option<T>>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    read_frame_limited(reader, MAX_FRAME_LEN).await
}

pub async fn read_frame_limited<R, T>(reader: &mut R, max_len: usize) -> CoreResult<Option<T>>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    let cap_limit = max_len.min(MAX_FRAME_LEN);
    if len == 0 || len > cap_limit {
        return Err(CoreError::Backend(format!("invalid frame length: {len}")));
    }

    // Allocate and grow incrementally so a spoofed length header + stalled stream cannot OOM.
    let initial = len.min(READ_CHUNK_LEN);
    let mut buf = Vec::with_capacity(initial);
    let mut chunk = vec![0u8; initial];
    let mut limited = reader.take(len as u64);
    while buf.len() < len {
        let to_read = (len - buf.len()).min(chunk.len());
        let n = limited.read(&mut chunk[..to_read]).await?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "truncated frame payload",
            )
            .into());
        }
        buf.extend_from_slice(&chunk[..n]);
    }

    let val = postcard::from_bytes(&buf)
        .map_err(|e| CoreError::Backend(format!("postcard decode failed: {e}")))?;
    Ok(Some(val))
}

pub async fn read_frame_with_timeout<R, T>(
    reader: &mut R,
    max_len: usize,
    timeout: Duration,
) -> CoreResult<Option<T>>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    match tokio::time::timeout(timeout, read_frame_limited(reader, max_len)).await {
        Ok(res) => res,
        Err(_) => Err(CoreError::Backend("frame read timed out".into())),
    }
}

pub fn write_frame_sync<W, T>(writer: &mut W, msg: &T) -> CoreResult<()>
where
    W: std::io::Write,
    T: Serialize,
{
    let payload = postcard::to_stdvec(msg)
        .map_err(|e| CoreError::Backend(format!("postcard encode failed: {e}")))?;
    if payload.len() > MAX_FRAME_LEN {
        return Err(CoreError::Backend("frame exceeds max length".into()));
    }
    let len = payload.len() as u32;
    let mut frame = Vec::with_capacity(4 + payload.len());
    frame.extend_from_slice(&len.to_be_bytes());
    frame.extend_from_slice(&payload);
    writer.write_all(&frame)?;
    writer.flush()?;
    Ok(())
}

pub fn read_frame_sync<R, T>(reader: &mut R) -> CoreResult<Option<T>>
where
    R: std::io::Read,
    T: DeserializeOwned,
{
    read_frame_sync_limited(reader, MAX_FRAME_LEN)
}

pub fn read_frame_sync_limited<R, T>(reader: &mut R, max_len: usize) -> CoreResult<Option<T>>
where
    R: std::io::Read,
    T: DeserializeOwned,
{
    use std::io::Read;

    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    let cap_limit = max_len.min(MAX_FRAME_LEN);
    if len == 0 || len > cap_limit {
        return Err(CoreError::Backend(format!("invalid frame length: {len}")));
    }

    // Allocate and grow incrementally so a spoofed length header + stalled stream cannot OOM.
    let initial = len.min(READ_CHUNK_LEN);
    let mut buf = Vec::with_capacity(initial);
    let mut chunk = vec![0u8; initial];
    let mut limited = reader.take(len as u64);
    while buf.len() < len {
        let to_read = (len - buf.len()).min(chunk.len());
        let n = limited.read(&mut chunk[..to_read])?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "truncated frame payload",
            )
            .into());
        }
        buf.extend_from_slice(&chunk[..n]);
    }

    let val = postcard::from_bytes(&buf)
        .map_err(|e| CoreError::Backend(format!("postcard decode failed: {e}")))?;
    Ok(Some(val))
}
