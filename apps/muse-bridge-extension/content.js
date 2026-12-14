// Runs one video job at a time in the extension's own muse.ai tab. The
// service worker opens a fresh thread before handing over a job; this script
// types the prompt, watches the reply, and streams the video back.
//
// Page changes are watched with a MutationObserver: the tab sits in a
// background window where Chrome throttles timers, but not observers.

(() => {
  if (globalThis.__museBridgeContent) return;
  globalThis.__museBridgeContent = true;

  const D = globalThis.MuseDom;
  const CHUNK_BYTES = 512 * 1024;
  const GRACE_MS = 90_000;
  const READY_WAIT_MS = 60_000;
  const PROGRESS_EVERY_MS = 10_000;

  let current = null;

  const toProxy = (frame) => chrome.runtime.sendMessage({ kind: "to_proxy", frame });
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

  class JobFailure extends Error {
    constructor(code, message, replyText) {
      super(message);
      this.code = code;
      this.replyText = replyText;
    }
  }

  /** Resolve when `check()` returns a non-null value; re-check on DOM changes. */
  const watch = (check, { timeoutMs, everyMs = 2000 } = {}) =>
    new Promise((resolve, reject) => {
      let done = false;
      const finish = (fn, v) => {
        if (done) return;
        done = true;
        observer.disconnect();
        clearInterval(timer);
        clearTimeout(limit);
        fn(v);
      };
      const tick = async () => {
        if (done) return;
        try {
          const v = await check();
          if (v !== null && v !== undefined) finish(resolve, v);
        } catch (e) {
          finish(reject, e);
        }
      };
      const observer = new MutationObserver(tick);
      observer.observe(document.documentElement, {
        childList: true,
        subtree: true,
        attributes: true,
        characterData: true,
      });
      const timer = setInterval(tick, everyMs);
      const limit = timeoutMs ? setTimeout(() => finish(resolve, null), timeoutMs) : undefined;
      tick();
    });

  const freshThread = () =>
    watch(
      () => {
        const state = D.pageState(document);
        if (state === "signed_out") throw new JobFailure("signed_out", "muse.ai is signed out");
        const empty = D.chatState(document).agentCount === 0;
        return state === "ready" && location.pathname === "/thread/new" && empty ? true : null;
      },
      { timeoutMs: READY_WAIT_MS },
    );

  const attachFirstFrame = async (frame) => {
    const input = document.querySelector(D.SEL.fileInput);
    if (!input) throw new JobFailure("page_changed", "no file input to attach the first frame");
    const ext = frame.mime.split("/")[1]?.replace("jpeg", "jpg") || "png";
    const dt = new DataTransfer();
    dt.items.add(new File([D.fromBase64(frame.data_b64)], `first_frame.${ext}`, { type: frame.mime }));
    input.files = dt.files;
    input.dispatchEvent(new Event("change", { bubbles: true }));
    await sleep(1500);
  };

  const send = async (text) => {
    const ta = document.querySelector(D.SEL.input);
    if (!ta) throw new JobFailure("page_changed", "no chat input on the page");
    ta.focus();
    const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set;
    setter.call(ta, text);
    ta.dispatchEvent(new Event("input", { bubbles: true }));
    const deadline = Date.now() + 5000;
    while (Date.now() < deadline) {
      const btn = D.findSendButton(document);
      if (btn && !btn.disabled) {
        btn.click();
        break;
      }
      await sleep(100);
    }
    await sleep(800);
    if ((document.querySelector(D.SEL.input) || { value: "" }).value) {
      ta.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Enter", code: "Enter", keyCode: 13, bubbles: true }),
      );
      await sleep(800);
      if ((document.querySelector(D.SEL.input) || { value: "" }).value) {
        throw new JobFailure("page_changed", "could not send the prompt (no send button)");
      }
    }
  };

  const download = async (job, src, replyText) => {
    let blob;
    try {
      const resp = await fetch(src);
      if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
      blob = await resp.blob();
    } catch (e) {
      throw new JobFailure("internal", `could not download the video: ${e}`, replyText);
    }
    const bytes = new Uint8Array(await blob.arrayBuffer());
    const mime = blob.type && blob.type.startsWith("video/") ? blob.type : "video/mp4";
    await toProxy({ type: "video_begin", job, mime, size: bytes.length });
    let seq = 0;
    for (const piece of D.chunk(bytes, CHUNK_BYTES)) {
      if (current?.cancelled) throw new JobFailure("cancelled", "the job was cancelled");
      await toProxy({ type: "video_chunk", job, seq, data_b64: D.toBase64(piece) });
      seq += 1;
    }
    await toProxy({ type: "video_end", job, reply_text: replyText });
  };

  /** Watch the reply until a video is ready; returns its source URL. */
  const waitForVideo = (job, base, timeoutMs) => {
    const ctx = {
      baseCount: base.agentCount,
      baseAtts: base.attachments.length,
      asked: false,
      denied: false,
      textDoneAt: null,
      lastNote: "",
      lastNoteAt: 0,
    };
    return watch(async () => {
      if (current?.cancelled) throw new JobFailure("cancelled", "the job was cancelled");
      if (D.pageState(document) === "signed_out") {
        throw new JobFailure("signed_out", "muse.ai signed out during the render");
      }
      const st = D.chatState(document);
      if (st.approval) {
        if (D.denyApprovals(document)) ctx.denied = true;
        ctx.textDoneAt = null;
        return null;
      }
      const fresh = st.attachments.slice(ctx.baseAtts);
      const video = D.pickVideo(fresh);
      if (video) return { src: video.src, replyText: st.lastText };

      const note = st.generating ? noteFrom(st.lastText) : D.pendingVideo(fresh) ? "video finishing" : "";
      if (note && (note !== ctx.lastNote || Date.now() - ctx.lastNoteAt > PROGRESS_EVERY_MS)) {
        ctx.lastNote = note;
        ctx.lastNoteAt = Date.now();
        toProxy({ type: "progress", job, note });
      }
      if (D.pendingVideo(fresh)) {
        ctx.textDoneAt = null;
        return null;
      }
      if (st.agentCount > ctx.baseCount && D.quotaHit(st)) {
        throw new JobFailure("quota", "muse.ai reports the usage limit is reached", st.lastText);
      }
      // A text-only reply may still be finalising its attachment: wait out the
      // grace period, ask once for the file, then look for a link.
      if (!(st.agentCount > ctx.baseCount && st.lastText && !st.generating)) {
        ctx.textDoneAt = null;
        return null;
      }
      ctx.textDoneAt ??= Date.now();
      if (Date.now() - ctx.textDoneAt < GRACE_MS) return null;
      if (!ctx.asked) {
        ctx.asked = true;
        ctx.textDoneAt = null;
        ctx.baseCount = st.agentCount;
        await send(ctx.denied ? `${D.ASK_FOR_FILE} Do not upload it anywhere.` : D.ASK_FOR_FILE);
        return null;
      }
      const url = D.pickVideoUrl(D.lastBubbleLinks(document));
      if (url) return { src: url, replyText: st.lastText };
      throw new JobFailure("no_video", "muse.ai replied without a video", st.lastText);
    }, { timeoutMs });
  };

  const noteFrom = (text) => {
    const line = String(text || "")
      .split("\n")
      .map((l) => l.trim())
      .filter(Boolean)
      .pop();
    return line ? `rendering: ${line.slice(0, 120)}` : "rendering";
  };

  const run = async (spec) => {
    const job = spec.job;
    current = { job, cancelled: false };
    try {
      if (!(await freshThread())) {
        throw new JobFailure("page_changed", "muse.ai did not open a new thread");
      }
      const base = D.chatState(document);
      if (spec.first_frame) await attachFirstFrame(spec.first_frame);
      await send(D.videoPrompt(spec));
      toProxy({ type: "progress", job, note: "prompt sent" });
      // The proxy owns the real timeout; this backstop only frees the tab if
      // the proxy's cancel never arrives (e.g. the connection dropped).
      const backstop = (spec.timeout_ms || 900_000) * 1.5 + 2 * GRACE_MS;
      const found = await waitForVideo(job, base, backstop);
      if (!found) throw new JobFailure("timeout", "muse.ai did not deliver a video in time");
      await download(job, found.src, found.replyText);
    } catch (e) {
      const failure =
        e instanceof JobFailure ? e : new JobFailure("internal", String(e?.message || e));
      if (failure.code === "cancelled") document.querySelector(D.SEL.stopButton)?.click();
      await toProxy({
        type: "failed",
        job,
        code: failure.code,
        message: failure.message,
        reply_text: failure.replyText ?? null,
      });
    } finally {
      if (current?.job === job) current = null;
    }
  };

  chrome.runtime.onMessage.addListener((msg, _sender, reply) => {
    if (msg.kind === "page_state") {
      reply({
        tab: D.pageState(document),
        generating: D.chatState(document).generating,
        path: location.pathname,
        busy: !!current,
      });
    } else if (msg.kind === "run_job") {
      if (current) {
        // A job the proxy has given up on (lost connection, replaced session)
        // must not block the new one: cancel it; the worker retries shortly.
        if (current.job !== msg.spec.job && !current.cancelled) {
          current.cancelled = true;
          document.querySelector(D.SEL.stopButton)?.click();
        }
        reply({ accepted: false });
        return;
      }
      run(msg.spec);
      reply({ accepted: true });
    } else if (msg.kind === "cancel_job") {
      if (current?.job === msg.job) {
        current.cancelled = true;
        document.querySelector(D.SEL.stopButton)?.click();
      }
      reply({});
    }
  });
})();
