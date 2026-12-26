//! Legacy clients consume a single JSON array. Encode the CSV one record at
//! a time before sending response headers so that a malformed last record,
//! full disk or failed settings transaction still produces an HTTP error.
use super::{ApiError, ApiResult, App, Store, blocking};
use crate::files;
use anyhow::Result;
use axum::{
    body::Body,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use std::io::{self, BufWriter, Seek, Write};
use tempfile::{SpooledData, SpooledTempFile};
use tokio::sync::OwnedSemaphorePermit;
use tokio_util::{io::ReaderStream, sync::CancellationToken};

const BUFFER: usize = 64 * 1024;
const MEMORY: usize = 2 * BUFFER;

struct Spool {
    data: SpooledTempFile,
    cancel: CancellationToken,
}

impl Spool {
    fn active(&self) -> io::Result<()> {
        if self.cancel.is_cancelled() {
            Err(io::ErrorKind::ConnectionAborted.into())
        } else {
            Ok(())
        }
    }
}

impl Write for Spool {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.active()?;
        self.data.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.active()?;
        self.data.flush()
    }
}

fn response(data: SpooledData, slot: OwnedSemaphorePermit) -> io::Result<Response> {
    let (size, body) = match data {
        SpooledData::InMemory(cursor) => {
            let bytes = cursor.into_inner();
            (bytes.len() as u64, Body::from(bytes))
        }
        SpooledData::OnDisk(mut file) => {
            let size = file.stream_position()?;
            file.rewind()?;
            // Hold the permit for the lifetime of the HTTP body. A client
            // that stops reading cannot accumulate unbounded disk handles.
            let chunks = async_stream::stream! {
                let _slot = slot;
                let mut reader = ReaderStream::with_capacity(tokio::fs::File::from_std(file), BUFFER);
                while let Some(chunk) = reader.next().await { yield chunk; }
            };
            (size, Body::from_stream(chunks))
        }
    };
    Ok((
        [
            (header::CONTENT_TYPE, "application/json".to_owned()),
            (header::CONTENT_LENGTH, size.to_string()),
            (header::CACHE_CONTROL, "private, no-store".to_owned()),
        ],
        body,
    )
        .into_response())
}

pub(super) async fn legacy(
    app: App,
    encode: impl FnOnce(&mut Store, &mut dyn Write) -> Result<()> + Send + 'static,
) -> ApiResult<Response> {
    let slot = app
        .glossary_streams
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::conflict("正在读取完整术语表，请稍后再试或改用分页查询。"))?;
    // Dropping the handler signals a blocking encoder even if the future is
    // aborted before the first response byte. Settings flush before commit.
    let cancel = app.stop.child_token();
    let _disconnect = cancel.clone().drop_guard();
    blocking(move || {
        let dir = files::owned(&app.home, &app.home.join("tmp"))?;
        // Spill only into an anonymous (Windows delete-on-close) temporary
        // file. OS handle cleanup also applies if this process is killed.
        let mut spool = Spool {
            data: tempfile::spooled_tempfile_in(MEMORY, dir),
            cancel,
        };
        {
            let mut store = app.store();
            spool.active()?;
            let mut buffer = BufWriter::with_capacity(BUFFER, &mut spool);
            if let Err(error) = encode(&mut store, &mut buffer) {
                if error.is::<io::Error>()
                    || error
                        .downcast_ref::<serde_json::Error>()
                        .is_some_and(serde_json::Error::is_io)
                {
                    return Err(ApiError::new(
                        StatusCode::INSUFFICIENT_STORAGE,
                        "无法生成完整术语表，请检查临时目录权限、磁盘空间或改用分页查询。",
                    ));
                }
                return Err(error.into());
            }
            // The settings transaction flushes before commit. A later
            // cancellation must not retroactively turn success into failure.
            debug_assert!(buffer.buffer().is_empty());
        }
        Ok(response(spool.data.into_inner(), slot)?)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tokio::sync::Semaphore;

    #[tokio::test]
    async fn slow_reader_holds_one_slot_and_drop_releases_anonymous_file() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let slots = Arc::new(Semaphore::new(1));
        let mut output = tempfile::spooled_tempfile_in(MEMORY, tmp.path());
        output.write_all(&vec![b'x'; MEMORY + 1])?;
        assert!(output.is_rolled());
        let reply = response(output.into_inner(), slots.clone().try_acquire_owned()?)?;
        assert_eq!(slots.available_permits(), 0);
        drop(reply);
        assert_eq!(slots.available_permits(), 1);
        assert_eq!(tmp.path().read_dir()?.count(), 0);
        Ok(())
    }

    #[test]
    fn cancellation_interrupts_encoding_before_commit() -> Result<()> {
        let token = CancellationToken::new();
        let mut output = Spool {
            data: tempfile::spooled_tempfile(MEMORY),
            cancel: token.clone(),
        };
        let mut writer = BufWriter::new(&mut output);
        writer.write_all(b"[")?;
        token.cancel();
        assert_eq!(
            writer.flush().unwrap_err().kind(),
            io::ErrorKind::ConnectionAborted
        );
        Ok(())
    }
}
