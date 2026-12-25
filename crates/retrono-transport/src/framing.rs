use retrono_core::{CoreError, CoreResult};
use serde::{Serialize, de::DeserializeOwned};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const MAX_FRAME_LEN: usize = 32 * 1024 * 1024;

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
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_LEN {
        return Err(CoreError::Backend(format!("invalid frame length: {len}")));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).await?;
    let val = postcard::from_bytes(&buf)
        .map_err(|e| CoreError::Backend(format!("postcard decode failed: {e}")))?;
    Ok(Some(val))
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
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_LEN {
        return Err(CoreError::Backend(format!("invalid frame length: {len}")));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    let val = postcard::from_bytes(&buf)
        .map_err(|e| CoreError::Backend(format!("postcard decode failed: {e}")))?;
    Ok(Some(val))
}
