//! `BridgeHub`: the one connected Chrome extension session and the render
//! queue in front of it.
//!
//! The WebSocket handler calls `connect` / `on_message` / `disconnect`; jobs
//! call `render`. One render runs at a time (a fair tokio mutex keeps them in
//! arrival order). A new session replaces the old one.

use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::protocol::{FrameB64, FromExtension, ToExtension};
use crate::application::ports::{
    BridgeStatus, RenderFailure, RenderedVideo, TabState, VideoBridge, VideoSpec,
};

/// Largest video accepted from the extension.
pub const MAX_VIDEO_BYTES: u64 = 300 * 1024 * 1024;
/// A progress note this recent means the page is still working, which earns
/// a timed-out job one extension.
const RECENT_PROGRESS: Duration = Duration::from_secs(60);

enum JobEvent {
    Progress(String),
    Begin { mime: String, size: u64 },
    Chunk { seq: u64, data_b64: String },
    End { reply_text: String },
    Failed(RenderFailure),
    Gone(&'static str),
}

struct Session {
    id: u64,
    version: String,
    tab: TabState,
    generating: bool,
    tx: UnboundedSender<ToExtension>,
}

struct ActiveJob {
    job: String,
    session: u64,
    events: UnboundedSender<JobEvent>,
}

#[derive(Default)]
struct Inner {
    next_session: u64,
    session: Option<Session>,
    active: Option<ActiveJob>,
    waiting: usize,
    last_error: Option<String>,
}

#[derive(Default)]
pub struct BridgeHub {
    inner: Mutex<Inner>,
    slot: tokio::sync::Mutex<()>,
}

impl BridgeHub {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().expect("bridge hub lock")
    }

    /// Register a session; returns its id and the frames to send to it. Any
    /// existing session is dropped and its running job fails.
    pub fn connect(&self, version: String, tab: TabState) -> (u64, UnboundedReceiver<ToExtension>) {
        let (tx, rx) = unbounded_channel();
        let mut inner = self.lock();
        inner.next_session += 1;
        let id = inner.next_session;
        if let Some(old) = inner.session.take() {
            fail_active_on(&mut inner, old.id, "bridge_replaced");
        }
        inner.session = Some(Session {
            id,
            version,
            tab,
            generating: false,
            tx,
        });
        (id, rx)
    }

    pub fn disconnect(&self, session: u64) {
        let mut inner = self.lock();
        if inner.session.as_ref().is_some_and(|s| s.id == session) {
            inner.session = None;
            fail_active_on(&mut inner, session, "bridge_disconnected");
        }
    }

    /// Drop whichever session is connected (after a token rotation).
    pub fn disconnect_current(&self) {
        let id = self.lock().session.as_ref().map(|s| s.id);
        if let Some(id) = id {
            self.disconnect(id);
        }
    }

    pub fn on_message(&self, session: u64, msg: FromExtension) {
        let mut inner = self.lock();
        let Some(s) = inner.session.as_mut().filter(|s| s.id == session) else {
            return;
        };
        let (job, event) = match msg {
            FromExtension::Hello { version, tab } => {
                s.version = version;
                s.tab = tab;
                return;
            }
            FromExtension::Status { tab, generating } => {
                s.tab = tab;
                s.generating = generating;
                return;
            }
            FromExtension::Pong => return,
            FromExtension::Progress { job, note } => (job, JobEvent::Progress(note)),
            FromExtension::VideoBegin { job, mime, size } => (job, JobEvent::Begin { mime, size }),
            FromExtension::VideoChunk { job, seq, data_b64 } => {
                (job, JobEvent::Chunk { seq, data_b64 })
            }
            FromExtension::VideoEnd { job, reply_text } => (job, JobEvent::End { reply_text }),
            FromExtension::Failed {
                job,
                code,
                message,
                reply_text,
            } => (
                job,
                JobEvent::Failed(RenderFailure {
                    code,
                    message,
                    reply_text,
                }),
            ),
        };
        if let Some(active) = inner
            .active
            .as_ref()
            .filter(|a| a.job == job && a.session == session)
        {
            let _ = active.events.send(event);
        }
    }

    fn send(&self, frame: ToExtension) {
        if let Some(s) = self.lock().session.as_ref() {
            let _ = s.tx.send(frame);
        }
    }

    fn session_generating(&self) -> bool {
        self.lock().session.as_ref().is_some_and(|s| s.generating)
    }

    fn finish(&self, job: &str, failure: Option<&RenderFailure>) {
        let mut inner = self.lock();
        if inner.active.as_ref().is_some_and(|a| a.job == job) {
            inner.active = None;
        }
        if let Some(f) = failure {
            inner.last_error = Some(format!("{}: {}", f.code, f.message));
        }
    }

    async fn run_job(
        &self,
        spec: VideoSpec,
        progress: UnboundedSender<String>,
        cancel: CancellationToken,
    ) -> Result<RenderedVideo, RenderFailure> {
        let job = uuid::Uuid::new_v4().simple().to_string();
        let (events_tx, mut events) = unbounded_channel();
        {
            let mut inner = self.lock();
            let Some(session) = inner.session.as_ref() else {
                return Err(unavailable());
            };
            let frame = ToExtension::Job {
                job: job.clone(),
                prompt: spec.prompt.clone(),
                aspect_ratio: spec.aspect_ratio.clone(),
                duration_seconds: spec.duration_seconds,
                first_frame: spec.first_frame.as_ref().map(|f| FrameB64 {
                    mime: f.mime.clone(),
                    data_b64: base64::engine::general_purpose::STANDARD.encode(&f.bytes),
                }),
                timeout_ms: spec.timeout.as_millis() as u64,
            };
            if session.tx.send(frame).is_err() {
                return Err(unavailable());
            }
            let session = session.id;
            inner.active = Some(ActiveJob {
                job: job.clone(),
                session,
                events: events_tx,
            });
        }

        let mut deadline = Instant::now() + spec.timeout;
        let mut extended = false;
        let mut last_progress: Option<Instant> = None;
        let mut video: Option<(String, u64, Vec<u8>, u64)> = None; // mime, size, bytes, next seq

        let result = loop {
            tokio::select! {
                ev = events.recv() => {
                    let Some(ev) = ev else { break Err(RenderFailure::new("internal", "job channel closed")) };
                    match ev {
                        JobEvent::Progress(note) => {
                            last_progress = Some(Instant::now());
                            let _ = progress.send(note);
                        }
                        JobEvent::Begin { mime, size } => {
                            if size > MAX_VIDEO_BYTES {
                                self.send(ToExtension::Cancel { job: job.clone() });
                                break Err(RenderFailure::new("internal", format!(
                                    "video is {size} bytes; the limit is {MAX_VIDEO_BYTES}"
                                )));
                            }
                            video = Some((mime, size, Vec::with_capacity(size as usize), 0));
                        }
                        JobEvent::Chunk { seq, data_b64 } => {
                            let Some((_, size, bytes, next)) = video.as_mut() else {
                                break Err(RenderFailure::new("internal", "video chunk before video_begin"));
                            };
                            if seq != *next {
                                break Err(RenderFailure::new("internal", format!(
                                    "video chunk {seq} arrived, expected {next}"
                                )));
                            }
                            let Ok(data) = base64::engine::general_purpose::STANDARD.decode(&data_b64) else {
                                break Err(RenderFailure::new("internal", format!("video chunk {seq} is not valid base64")));
                            };
                            if bytes.len() as u64 + data.len() as u64 > *size {
                                break Err(RenderFailure::new("internal", "video is larger than announced"));
                            }
                            bytes.extend_from_slice(&data);
                            *next += 1;
                        }
                        JobEvent::End { reply_text } => {
                            let Some((mime, size, bytes, _)) = video.take() else {
                                break Err(RenderFailure::new("internal", "video_end before video_begin"));
                            };
                            if bytes.len() as u64 != size {
                                break Err(RenderFailure::new("internal", format!(
                                    "video has {} of {size} bytes", bytes.len()
                                )));
                            }
                            break Ok(RenderedVideo { mime, bytes, reply_text });
                        }
                        JobEvent::Failed(f) => break Err(f),
                        JobEvent::Gone(code) => break Err(RenderFailure::new(code, match code {
                            "bridge_replaced" => "another extension session connected while the video was rendering",
                            _ => "the Chrome extension disconnected while the video was rendering",
                        })),
                    }
                }
                _ = tokio::time::sleep_until(deadline) => {
                    let busy = self.session_generating()
                        || last_progress.is_some_and(|t| t.elapsed() < RECENT_PROGRESS);
                    if !extended && busy {
                        extended = true;
                        deadline += spec.timeout / 2;
                        continue;
                    }
                    self.send(ToExtension::Cancel { job: job.clone() });
                    break Err(RenderFailure::new("timeout", format!(
                        "muse.ai did not deliver a video within {}s", spec.timeout.as_secs()
                    )));
                }
                _ = cancel.cancelled() => {
                    self.send(ToExtension::Cancel { job: job.clone() });
                    break Err(RenderFailure::new("cancelled", "the job was cancelled"));
                }
            }
        };
        self.finish(&job, result.as_ref().err());
        result
    }
}

fn unavailable() -> RenderFailure {
    RenderFailure::new(
        "bridge_unavailable",
        "the cli-router Muse Chrome extension is not connected",
    )
}

fn fail_active_on(inner: &mut Inner, session: u64, code: &'static str) {
    if let Some(active) = inner.active.as_ref().filter(|a| a.session == session) {
        let _ = active.events.send(JobEvent::Gone(code));
    }
}

#[async_trait]
impl VideoBridge for BridgeHub {
    fn status(&self) -> BridgeStatus {
        let inner = self.lock();
        BridgeStatus {
            connected: inner.session.is_some(),
            extension_version: inner.session.as_ref().map(|s| s.version.clone()),
            tab: inner.session.as_ref().map(|s| s.tab),
            busy: inner.active.is_some(),
            queue_len: inner.waiting,
            last_error: inner.last_error.clone(),
        }
    }

    async fn render(
        &self,
        spec: VideoSpec,
        progress: UnboundedSender<String>,
        cancel: CancellationToken,
    ) -> Result<RenderedVideo, RenderFailure> {
        if self.lock().session.is_none() {
            return Err(unavailable());
        }
        self.lock().waiting += 1;
        let guard = tokio::select! {
            g = self.slot.lock() => Some(g),
            _ = cancel.cancelled() => None,
        };
        self.lock().waiting -= 1;
        let Some(_guard) = guard else {
            return Err(RenderFailure::new("cancelled", "the job was cancelled"));
        };
        self.run_job(spec, progress, cancel).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn spec(timeout_secs: u64) -> VideoSpec {
        VideoSpec {
            prompt: "a cat".into(),
            aspect_ratio: None,
            duration_seconds: None,
            first_frame: None,
            timeout: Duration::from_secs(timeout_secs),
        }
    }

    type Render = tokio::task::JoinHandle<Result<RenderedVideo, RenderFailure>>;

    fn start(
        hub: &Arc<BridgeHub>,
        timeout_secs: u64,
    ) -> (Render, UnboundedReceiver<String>, CancellationToken) {
        let (ptx, prx) = unbounded_channel();
        let cancel = CancellationToken::new();
        let h = hub.clone();
        let c = cancel.clone();
        let task = tokio::spawn(async move { h.render(spec(timeout_secs), ptx, c).await });
        (task, prx, cancel)
    }

    async fn next_job(rx: &mut UnboundedReceiver<ToExtension>) -> String {
        match rx.recv().await.expect("frame") {
            ToExtension::Job { job, .. } => job,
            other => panic!("expected job, got {other:?}"),
        }
    }

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    fn deliver(hub: &BridgeHub, session: u64, job: &str, chunks: &[&[u8]]) {
        let size: usize = chunks.iter().map(|c| c.len()).sum();
        hub.on_message(
            session,
            FromExtension::VideoBegin {
                job: job.into(),
                mime: "video/mp4".into(),
                size: size as u64,
            },
        );
        for (i, c) in chunks.iter().enumerate() {
            hub.on_message(
                session,
                FromExtension::VideoChunk {
                    job: job.into(),
                    seq: i as u64,
                    data_b64: b64(c),
                },
            );
        }
        hub.on_message(
            session,
            FromExtension::VideoEnd {
                job: job.into(),
                reply_text: "Here you go".into(),
            },
        );
    }

    #[tokio::test]
    async fn render_without_session_is_bridge_unavailable() {
        let hub = Arc::new(BridgeHub::new());
        let (task, _, _) = start(&hub, 60);
        assert_eq!(task.await.unwrap().unwrap_err().code, "bridge_unavailable");
    }

    #[tokio::test]
    async fn render_reassembles_chunks_and_returns_video() {
        let hub = Arc::new(BridgeHub::new());
        let (sid, mut rx) = hub.connect("0.1.0".into(), TabState::Ready);
        let (task, _, _) = start(&hub, 60);
        let job = next_job(&mut rx).await;
        deliver(&hub, sid, &job, &[b"abc", b"de"]);
        let video = task.await.unwrap().unwrap();
        assert_eq!(video.bytes, b"abcde");
        assert_eq!(video.mime, "video/mp4");
        assert_eq!(video.reply_text, "Here you go");
        assert!(!hub.status().busy);
    }

    #[tokio::test]
    async fn progress_notes_are_forwarded() {
        let hub = Arc::new(BridgeHub::new());
        let (sid, mut rx) = hub.connect("0.1.0".into(), TabState::Ready);
        let (task, mut prx, _) = start(&hub, 60);
        let job = next_job(&mut rx).await;
        hub.on_message(
            sid,
            FromExtension::Progress {
                job: job.clone(),
                note: "rendering".into(),
            },
        );
        assert_eq!(prx.recv().await.unwrap(), "rendering");
        deliver(&hub, sid, &job, &[b"x"]);
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn jobs_run_one_at_a_time_in_order() {
        let hub = Arc::new(BridgeHub::new());
        let (sid, mut rx) = hub.connect("0.1.0".into(), TabState::Ready);
        let (first, _, _) = start(&hub, 60);
        let job1 = next_job(&mut rx).await;
        let (second, _, _) = start(&hub, 60);
        tokio::task::yield_now().await;
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(rx.try_recv().is_err(), "second job must wait");
        assert_eq!(hub.status().queue_len, 1);
        deliver(&hub, sid, &job1, &[b"1"]);
        first.await.unwrap().unwrap();
        let job2 = next_job(&mut rx).await;
        assert_ne!(job1, job2);
        deliver(&hub, sid, &job2, &[b"2"]);
        assert_eq!(second.await.unwrap().unwrap().bytes, b"2");
    }

    #[tokio::test]
    async fn failed_message_maps_to_render_failure() {
        let hub = Arc::new(BridgeHub::new());
        let (sid, mut rx) = hub.connect("0.1.0".into(), TabState::Ready);
        let (task, _, _) = start(&hub, 60);
        let job = next_job(&mut rx).await;
        hub.on_message(
            sid,
            FromExtension::Failed {
                job,
                code: "quota".into(),
                message: "usage limit reached".into(),
                reply_text: Some("sorry".into()),
            },
        );
        let err = task.await.unwrap().unwrap_err();
        assert_eq!(err.code, "quota");
        assert_eq!(err.reply_text.as_deref(), Some("sorry"));
        assert_eq!(
            hub.status().last_error.as_deref(),
            Some("quota: usage limit reached")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn timeout_sends_cancel_and_fails() {
        let hub = Arc::new(BridgeHub::new());
        let (_sid, mut rx) = hub.connect("0.1.0".into(), TabState::Ready);
        let (task, _, _) = start(&hub, 60);
        let job = next_job(&mut rx).await;
        let err = task.await.unwrap().unwrap_err();
        assert_eq!(err.code, "timeout");
        assert_eq!(rx.recv().await.unwrap(), ToExtension::Cancel { job });
    }

    #[tokio::test(start_paused = true)]
    async fn timeout_extends_once_while_generating() {
        let hub = Arc::new(BridgeHub::new());
        let (sid, mut rx) = hub.connect("0.1.0".into(), TabState::Ready);
        let (task, _, _) = start(&hub, 60);
        let job = next_job(&mut rx).await;
        hub.on_message(
            sid,
            FromExtension::Status {
                tab: TabState::Ready,
                generating: true,
            },
        );
        tokio::time::sleep(Duration::from_secs(75)).await;
        assert!(!task.is_finished(), "extended by half the timeout");
        deliver(&hub, sid, &job, &[b"late"]);
        assert_eq!(task.await.unwrap().unwrap().bytes, b"late");
    }

    #[tokio::test(start_paused = true)]
    async fn extension_happens_only_once() {
        let hub = Arc::new(BridgeHub::new());
        let (sid, mut rx) = hub.connect("0.1.0".into(), TabState::Ready);
        let began = Instant::now();
        let (task, _, _) = start(&hub, 60);
        let _job = next_job(&mut rx).await;
        hub.on_message(
            sid,
            FromExtension::Status {
                tab: TabState::Ready,
                generating: true,
            },
        );
        assert_eq!(task.await.unwrap().unwrap_err().code, "timeout");
        // 60s plus one 30s extension, then no more.
        let waited = began.elapsed();
        assert!(
            waited >= Duration::from_secs(90) && waited < Duration::from_secs(91),
            "{waited:?}"
        );
    }

    #[tokio::test]
    async fn cancel_token_sends_cancel() {
        let hub = Arc::new(BridgeHub::new());
        let (_sid, mut rx) = hub.connect("0.1.0".into(), TabState::Ready);
        let (task, _, cancel) = start(&hub, 60);
        let job = next_job(&mut rx).await;
        cancel.cancel();
        assert_eq!(task.await.unwrap().unwrap_err().code, "cancelled");
        assert_eq!(rx.recv().await.unwrap(), ToExtension::Cancel { job });
    }

    #[tokio::test]
    async fn disconnect_mid_job_fails_it_and_frees_the_queue() {
        let hub = Arc::new(BridgeHub::new());
        let (sid, mut rx) = hub.connect("0.1.0".into(), TabState::Ready);
        let (first, _, _) = start(&hub, 60);
        next_job(&mut rx).await;
        let (second, _, _) = start(&hub, 60);
        tokio::time::sleep(Duration::from_millis(20)).await;
        hub.disconnect(sid);
        assert_eq!(
            first.await.unwrap().unwrap_err().code,
            "bridge_disconnected"
        );
        // The queued job gets the slot, finds no session, and fails fast.
        assert_eq!(
            second.await.unwrap().unwrap_err().code,
            "bridge_unavailable"
        );
        let status = hub.status();
        assert!(!status.connected && !status.busy);
        assert_eq!(status.queue_len, 0);
    }

    #[tokio::test]
    async fn new_session_replaces_old_and_fails_its_job() {
        let hub = Arc::new(BridgeHub::new());
        let (old, mut old_rx) = hub.connect("0.1.0".into(), TabState::Ready);
        let (task, _, _) = start(&hub, 60);
        let job = next_job(&mut old_rx).await;
        let (new, mut new_rx) = hub.connect("0.1.1".into(), TabState::Ready);
        assert_ne!(old, new);
        assert_eq!(task.await.unwrap().unwrap_err().code, "bridge_replaced");
        // The old session's frame channel is closed; its messages are ignored.
        assert!(old_rx.recv().await.is_none());
        deliver(&hub, old, &job, &[b"x"]);
        assert_eq!(hub.status().extension_version.as_deref(), Some("0.1.1"));
        // The new session serves the next job.
        let (task, _, _) = start(&hub, 60);
        let job = next_job(&mut new_rx).await;
        deliver(&hub, new, &job, &[b"y"]);
        assert_eq!(task.await.unwrap().unwrap().bytes, b"y");
    }

    #[tokio::test]
    async fn bad_chunks_fail_the_job() {
        async fn run(f: impl FnOnce(&BridgeHub, u64, &str)) -> RenderFailure {
            let hub = Arc::new(BridgeHub::new());
            let (sid, mut rx) = hub.connect("0.1.0".into(), TabState::Ready);
            let (task, _, _) = start(&hub, 60);
            let job = next_job(&mut rx).await;
            f(&hub, sid, &job);
            task.await.unwrap().unwrap_err()
        }
        let gap = run(|hub, sid, job| {
            hub.on_message(
                sid,
                FromExtension::VideoBegin {
                    job: job.into(),
                    mime: "video/mp4".into(),
                    size: 4,
                },
            );
            hub.on_message(
                sid,
                FromExtension::VideoChunk {
                    job: job.into(),
                    seq: 1,
                    data_b64: b64(b"ab"),
                },
            );
        })
        .await;
        assert_eq!(gap.code, "internal");
        assert!(gap.message.contains("expected 0"), "{}", gap.message);

        let short = run(|hub, sid, job| {
            hub.on_message(
                sid,
                FromExtension::VideoBegin {
                    job: job.into(),
                    mime: "video/mp4".into(),
                    size: 4,
                },
            );
            hub.on_message(
                sid,
                FromExtension::VideoChunk {
                    job: job.into(),
                    seq: 0,
                    data_b64: b64(b"ab"),
                },
            );
            hub.on_message(
                sid,
                FromExtension::VideoEnd {
                    job: job.into(),
                    reply_text: String::new(),
                },
            );
        })
        .await;
        assert!(short.message.contains("2 of 4"), "{}", short.message);

        let long = run(|hub, sid, job| {
            hub.on_message(
                sid,
                FromExtension::VideoBegin {
                    job: job.into(),
                    mime: "video/mp4".into(),
                    size: 1,
                },
            );
            hub.on_message(
                sid,
                FromExtension::VideoChunk {
                    job: job.into(),
                    seq: 0,
                    data_b64: b64(b"ab"),
                },
            );
        })
        .await;
        assert!(long.message.contains("larger"), "{}", long.message);

        let huge = run(|hub, sid, job| {
            hub.on_message(
                sid,
                FromExtension::VideoBegin {
                    job: job.into(),
                    mime: "video/mp4".into(),
                    size: MAX_VIDEO_BYTES + 1,
                },
            );
        })
        .await;
        assert!(huge.message.contains("limit"), "{}", huge.message);
    }

    #[tokio::test]
    async fn status_reports_tab_and_queue() {
        let hub = Arc::new(BridgeHub::new());
        assert!(!hub.status().connected);
        let (sid, mut rx) = hub.connect("0.1.0".into(), TabState::Loading);
        hub.on_message(
            sid,
            FromExtension::Status {
                tab: TabState::SignedOut,
                generating: false,
            },
        );
        let s = hub.status();
        assert!(s.connected);
        assert_eq!(s.tab, Some(TabState::SignedOut));
        let (task, _, cancel) = start(&hub, 60);
        next_job(&mut rx).await;
        assert!(hub.status().busy);
        cancel.cancel();
        task.await.unwrap().unwrap_err();
        assert!(!hub.status().busy);
    }
}
