//! Finished muse.ai videos on disk: `<data>/muse-videos/` plus a JSON
//! sidecar per video; first-frame images are read from `<data>/muse-inputs/`.

use std::path::PathBuf;

use crate::application::errors::ProxyError;
use crate::application::ports::{RenderedVideo, SavedVideo, VideoFiles};

pub struct FsVideoFiles {
    data_dir: PathBuf,
}

impl FsVideoFiles {
    /// `data_dir` is the folder holding `proxy.db`. Creates both subfolders.
    pub fn new(data_dir: PathBuf) -> std::io::Result<Self> {
        let files = Self { data_dir };
        std::fs::create_dir_all(files.videos_dir())?;
        std::fs::create_dir_all(files.inputs_dir())?;
        Ok(files)
    }
}

/// File extension for a video MIME type.
pub fn video_extension(mime: &str) -> &'static str {
    match mime.split(';').next().unwrap_or("").trim() {
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        _ => "bin",
    }
}

/// `<YYYYMMDD-HHMMSS>-<first 8 chars of the job id>` (UTC).
pub fn video_stem(job_id: &str, created_at_ms: i64) -> String {
    let at = chrono::DateTime::from_timestamp_millis(created_at_ms).unwrap_or_default();
    let short: String = job_id.chars().take(8).collect();
    format!("{}-{short}", at.format("%Y%m%d-%H%M%S"))
}

impl VideoFiles for FsVideoFiles {
    fn save(
        &self,
        job_id: &str,
        created_at_ms: i64,
        video: &RenderedVideo,
        prompt: &str,
    ) -> Result<SavedVideo, ProxyError> {
        let stem = video_stem(job_id, created_at_ms);
        let file_name = format!("{stem}.{}", video_extension(&video.mime));
        let path = self.videos_dir().join(&file_name);
        std::fs::write(&path, &video.bytes)?;
        let sidecar = serde_json::json!({
            "job_id": job_id,
            "created_at_ms": created_at_ms,
            "prompt": prompt,
            "reply_text": video.reply_text,
            "mime": video.mime,
            "file": file_name,
        });
        std::fs::write(
            self.videos_dir().join(format!("{stem}.json")),
            serde_json::to_vec_pretty(&sidecar).unwrap_or_default(),
        )?;
        Ok(SavedVideo { path, file_name })
    }

    fn videos_dir(&self) -> PathBuf {
        self.data_dir.join("muse-videos")
    }

    fn inputs_dir(&self) -> PathBuf {
        self.data_dir.join("muse-inputs")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_name_format() {
        // 2026-12-14 09:30:00 UTC
        let ms = 1_797_240_600_000;
        assert_eq!(video_stem("abcd1234ffff", ms), "20261214-093000-abcd1234");
        assert_eq!(video_extension("video/mp4"), "mp4");
        assert_eq!(video_extension("video/webm; codecs=vp9"), "webm");
        assert_eq!(video_extension("application/octet-stream"), "bin");
    }

    #[test]
    fn save_writes_video_and_sidecar() {
        let dir = std::env::temp_dir().join(format!("muse-files-{}", uuid::Uuid::new_v4()));
        let files = FsVideoFiles::new(dir.clone()).unwrap();
        assert!(dir.join("muse-inputs").is_dir());
        let video = RenderedVideo {
            mime: "video/mp4".into(),
            bytes: vec![1, 2, 3],
            reply_text: "Here it is".into(),
        };
        let saved = files
            .save("abcd1234ffff", 1_797_240_600_000, &video, "a cat")
            .unwrap();
        assert_eq!(saved.file_name, "20261214-093000-abcd1234.mp4");
        assert_eq!(std::fs::read(&saved.path).unwrap(), vec![1, 2, 3]);
        let side: serde_json::Value = serde_json::from_slice(
            &std::fs::read(dir.join("muse-videos/20261214-093000-abcd1234.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(side["prompt"], "a cat");
        assert_eq!(side["reply_text"], "Here it is");
    }
}
