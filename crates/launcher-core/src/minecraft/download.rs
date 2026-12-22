use crate::{LauncherError, Result};
use futures::{stream, StreamExt};
use reqwest::Client;
use sha1::{Digest, Sha1};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;

#[derive(Debug, Clone)]
pub struct DownloadTask {
    pub url: String,
    pub dest: PathBuf,
    pub sha1: Option<String>,
    pub label: String,
}

#[derive(Debug, Clone)]
pub struct ProgressEvent {
    pub stage: String,
    pub current: usize,
    pub total: usize,
    pub message: String,
}

pub fn verify_sha1(path: &Path, expected_hex: &str) -> Result<bool> {
    if !path.exists() {
        return Ok(false);
    }
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha1::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual = hex::encode(hasher.finalize());
    Ok(actual.eq_ignore_ascii_case(expected_hex))
}

pub async fn download_file(client: &Client, task: &DownloadTask) -> Result<()> {
    if task.dest.exists() {
        if let Some(expected) = &task.sha1 {
            if verify_sha1(&task.dest, expected)? {
                return Ok(());
            }
        } else if fs::metadata(&task.dest).map(|m| m.len() > 0).unwrap_or(false) {
            return Ok(());
        }
    }

    if let Some(parent) = task.dest.parent() {
        fs::create_dir_all(parent)?;
    }

    let bytes = client
        .get(&task.url)
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;

    if let Some(expected) = &task.sha1 {
        let actual = hex::encode(Sha1::digest(&bytes));
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(LauncherError::ChecksumMismatch {
                file: task.label.clone(),
                expected: expected.clone(),
                actual,
            });
        }
    }

    let tmp = task.dest.with_extension("part");
    fs::write(&tmp, &bytes)?;
    fs::rename(&tmp, &task.dest)?;
    Ok(())
}

pub async fn download_batch(
    client: &Client,
    tasks: Vec<DownloadTask>,
    concurrency: usize,
    stage: &str,
    progress_tx: Option<&UnboundedSender<ProgressEvent>>,
) -> Result<()> {
    let total = tasks.len();
    if total == 0 {
        return Ok(());
    }
    let done = Arc::new(AtomicUsize::new(0));
    let stage_str = stage.to_string();

    let results: Vec<Result<()>> = stream::iter(tasks)
        .map(|task| {
            let client = client.clone();
            let done = Arc::clone(&done);
            let stage_str = stage_str.clone();
            let tx = progress_tx.cloned();
            async move {
                download_file(&client, &task).await?;
                let c = done.fetch_add(1, Ordering::Relaxed) + 1;
                if let Some(tx) = tx {
                    let _ = tx.send(ProgressEvent {
                        stage: stage_str,
                        current: c,
                        total,
                        message: task.label,
                    });
                }
                Ok(())
            }
        })
        .buffer_unordered(concurrency.max(1))
        .collect()
        .await;

    for res in results {
        res?;
    }
    Ok(())
}

/// Extracts native shared libraries (.dll / .so / .dylib) from a JAR into `dest_dir`.
pub fn extract_natives(jar_path: &Path, dest_dir: &Path) -> Result<()> {
    fs::create_dir_all(dest_dir)?;
    let file = fs::File::open(jar_path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let name = entry.name().to_string();
        if entry.is_dir() || name.starts_with("META-INF/") {
            continue;
        }
        let out_path = dest_dir.join(&name);
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = fs::File::create(&out_path)?;
        std::io::copy(&mut entry, &mut out)?;
    }
    Ok(())
}
