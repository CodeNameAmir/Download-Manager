use std::io::SeekFrom;
use std::path::{Path, PathBuf};

use tokio::fs::{File, OpenOptions};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

use crate::domain::EngineError;

/// Asynchronous writer for `.part` temporary download files with atomic finalization.
pub struct PartFileWriter {
    file: File,
    part_path: PathBuf,
    bytes_written: u64,
}

impl PartFileWriter {
    /// Creates or truncates a `.part` file at `part_path` starting from byte 0.
    pub async fn create_fresh(part_path: PathBuf) -> Result<Self, EngineError> {
        ensure_parent_dir(&part_path).await?;
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&part_path)
            .await?;
        Ok(Self {
            file,
            part_path,
            bytes_written: 0,
        })
    }

    /// Opens an existing `.part` file and seeks to `offset` (truncating any trailing bytes
    /// beyond `offset` so resumed writes align cleanly).
    pub async fn open_append(part_path: PathBuf, offset: u64) -> Result<Self, EngineError> {
        ensure_parent_dir(&part_path).await?;
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&part_path)
            .await?;
        file.set_len(offset).await?;
        file.seek(SeekFrom::Start(offset)).await?;
        Ok(Self {
            file,
            part_path,
            bytes_written: offset,
        })
    }

    /// Writes a chunk of bytes to the `.part` file.
    pub async fn write_chunk(&mut self, data: &[u8]) -> Result<(), EngineError> {
        self.file.write_all(data).await?;
        self.bytes_written = self.bytes_written.saturating_add(data.len() as u64);
        Ok(())
    }

    /// Returns the total bytes currently written in the `.part` file.
    pub fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    /// Returns the `.part` file path.
    pub fn part_path(&self) -> &Path {
        &self.part_path
    }

    /// Flushes buffered data and syncs file data to disk.
    pub async fn flush(&mut self) -> Result<(), EngineError> {
        self.file.flush().await?;
        self.file.sync_data().await?;
        Ok(())
    }

    /// Flushes, closes, and atomically renames the `.part` file to `final_path`.
    pub async fn finalize(mut self, final_path: &Path) -> Result<(), EngineError> {
        self.flush().await?;
        drop(self.file);
        if let Some(parent) = final_path.parent() {
            if !parent.as_os_str().is_empty() {
                tokio::fs::create_dir_all(parent).await?;
            }
        }
        tokio::fs::rename(&self.part_path, final_path).await?;
        Ok(())
    }
}

async fn ensure_parent_dir(path: &Path) -> Result<(), EngineError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            tokio::fs::create_dir_all(parent).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[tokio::test]
    async fn create_fresh_write_and_finalize() {
        let dir = tempdir().unwrap();
        let part_path = dir.path().join("file.bin.part");
        let final_path = dir.path().join("file.bin");

        let mut writer = PartFileWriter::create_fresh(part_path.clone())
            .await
            .unwrap();
        writer.write_chunk(b"hello ").await.unwrap();
        writer.write_chunk(b"world").await.unwrap();
        assert_eq!(writer.bytes_written(), 11);

        writer.finalize(&final_path).await.unwrap();
        assert!(!part_path.exists());
        assert_eq!(tokio::fs::read(&final_path).await.unwrap(), b"hello world");
    }

    #[tokio::test]
    async fn open_append_resumes_at_offset_and_truncates_trailing() {
        let dir = tempdir().unwrap();
        let part_path = dir.path().join("resume.bin.part");
        let final_path = dir.path().join("resume.bin");

        tokio::fs::write(&part_path, b"abcdefGARBAGE")
            .await
            .unwrap();

        let mut writer = PartFileWriter::open_append(part_path.clone(), 6)
            .await
            .unwrap();
        assert_eq!(writer.bytes_written(), 6);
        writer.write_chunk(b"ghij").await.unwrap();
        assert_eq!(writer.bytes_written(), 10);

        writer.finalize(&final_path).await.unwrap();
        assert_eq!(tokio::fs::read(&final_path).await.unwrap(), b"abcdefghij");
    }
}
