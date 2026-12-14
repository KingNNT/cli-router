// Everything the extension knows about the muse.ai page lives here. When
// muse.ai ships a UI change, this is normally the only file to update.
// Starting point: www222fff/muse2api drivers/browser/dom.py (fb9f414).
//
// Loaded as a classic content script (exposes globalThis.MuseDom) and
// required by the tests (module.exports).

(() => {
  const SEL = {
    input: "textarea",
    agentBubble: 'div[class*="hatch-agent-bubble-bg"]',
    attachment: '[data-testid^="hatch-chat-attachment-presentation-"]',
    stopButton: 'button[aria-label*="Stop" i]',
    approvalCard: '[data-testid="hatch-inline-approval-card"]',
    fileInput: 'input[type="file"]',
    hydration: "[data-hatch-shell-hydration-state]",
  };

  const LOGIN_HINTS = ["log in", "sign in", "create an account", "use another account"];
  const QUOTA_HINTS = ["out of credits", "usage limit", "limit reached", "token limit"];

  const matchesHint = (text, hints) => {
    const low = String(text || "").toLowerCase();
    return hints.find((h) => low.includes(h)) || null;
  };

  /** The chat message that asks muse.ai for the video. */
  const videoPrompt = ({ prompt, aspect_ratio, duration_seconds }) => {
    const hints = [];
    if (aspect_ratio) hints.push(`aspect ratio ${aspect_ratio}`);
    if (duration_seconds) hints.push(`${duration_seconds} seconds long`);
    const suffix = hints.length ? ` (${hints.join(", ")})` : "";
    return `Generate a video${suffix}: ${prompt}`;
  };

  const ASK_FOR_FILE = "Please attach the final video file here in the chat, as a single attachment.";

  /** `ready`, `loading` or `signed_out`. */
  const pageState = (doc) => {
    const body = (doc.body && (doc.body.innerText ?? doc.body.textContent)) || "";
    const input = doc.querySelector(SEL.input);
    const path = (doc.location && doc.location.pathname) || "";
    if (!input && (path.startsWith("/login") || matchesHint(body.slice(0, 2000), LOGIN_HINTS))) {
      return "signed_out";
    }
    const hydration = doc.querySelector(SEL.hydration);
    const hydrated =
      !hydration || hydration.getAttribute("data-hatch-shell-hydration-state") === "hydrated";
    if (input && hydrated && !body.includes("Connecting...")) return "ready";
    return "loading";
  };

  const textOf = (el) => ((el && (el.innerText ?? el.textContent)) || "").trim();

  /** Snapshot of the conversation. */
  const chatState = (doc) => {
    const bubbles = [...doc.querySelectorAll(SEL.agentBubble)];
    const attachments = [...doc.querySelectorAll(SEL.attachment)].map((a) => {
      const v = a.querySelector("video");
      const i = a.querySelector("img");
      const m = v || i;
      const src = m ? m.currentSrc || m.getAttribute("src") || "" : "";
      return {
        tid: a.getAttribute("data-testid") || "",
        kind: v ? "video" : i ? "image" : "unknown",
        src,
      };
    });
    return {
      agentCount: bubbles.length,
      lastText: bubbles.length ? textOf(bubbles[bubbles.length - 1]) : "",
      generating: !!doc.querySelector(SEL.stopButton),
      approval: !!doc.querySelector(SEL.approvalCard),
      attachments,
    };
  };

  /** First video attachment whose source is ready. */
  const pickVideo = (attachments) =>
    attachments.find((a) => a.kind === "video" && a.src) || null;

  /** A video attachment is on the page but its source has not loaded. */
  const pendingVideo = (attachments) =>
    attachments.some((a) => a.tid.includes("video") && !a.src);

  const VIDEO_EXT = [".mp4", ".webm", ".mov", ".m4v"];
  const MEDIA_HOSTS = [
    "videodelivery.net",
    "cloudflarestream.com",
    "cloudflarestorage.com",
    "amazonaws.com",
    "storage.googleapis.com",
    "blob.core.windows.net",
  ];

  /** Every URL in the last agent bubble (media sources, links, bare URLs). */
  const lastBubbleLinks = (doc) => {
    const bubbles = [...doc.querySelectorAll(SEL.agentBubble)];
    const b = bubbles[bubbles.length - 1];
    if (!b) return [];
    const urls = [];
    const push = (u) => {
      if (u && !urls.includes(u)) urls.push(u);
    };
    for (const m of b.querySelectorAll("video, source")) push(m.currentSrc || m.getAttribute("src"));
    for (const a of b.querySelectorAll("a[href]")) push(a.href || a.getAttribute("href"));
    for (const m of textOf(b).matchAll(/https?:\/\/[^\s)<>"']+/g)) push(m[0]);
    return urls;
  };

  /** The link most likely to be the video, or null. */
  const pickVideoUrl = (links) => {
    const score = (u) => {
      const low = u.toLowerCase();
      const path = low.split("?")[0].split("#")[0];
      if (u.startsWith("blob:") || VIDEO_EXT.some((e) => path.endsWith(e))) return 3;
      if (MEDIA_HOSTS.some((h) => low.includes(h))) return 2;
      return 0;
    };
    const best = links
      .filter((u) => u && !u.startsWith("mailto:") && !u.startsWith("javascript:"))
      .sort((a, b) => score(b) - score(a))[0];
    return best && score(best) > 0 ? best : null;
  };

  /** The finished reply says the account is out of quota. */
  const quotaHit = (state) =>
    !state.generating ? matchesHint(state.lastText, QUOTA_HINTS) : null;

  /** Click Deny on every approval card; returns how many were denied. */
  const denyApprovals = (doc) => {
    let n = 0;
    for (const card of doc.querySelectorAll(SEL.approvalCard)) {
      const btn = [...card.querySelectorAll("button,[role=button]")].find((b) =>
        /^(deny|decline|reject|don.t allow)$/i.test(textOf(b)),
      );
      if (btn && !btn.disabled) {
        btn.click();
        n += 1;
      }
    }
    return n;
  };

  const findSendButton = (doc) =>
    [...doc.querySelectorAll("button,[role=button]")].find((b) =>
      /send|submit/i.test(
        `${b.getAttribute("aria-label") || ""} ${b.getAttribute("data-testid") || ""}`,
      ),
    ) || null;

  /** Split bytes into pieces of at most `size`. */
  const chunk = (bytes, size) => {
    const out = [];
    for (let i = 0; i < bytes.length; i += size) out.push(bytes.subarray(i, i + size));
    return out;
  };

  const toBase64 = (bytes) => {
    let s = "";
    for (let i = 0; i < bytes.length; i += 0x8000) {
      s += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
    }
    return btoa(s);
  };

  const fromBase64 = (b64) => {
    const bin = atob(b64);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    return bytes;
  };

  const MuseDom = {
    SEL,
    LOGIN_HINTS,
    QUOTA_HINTS,
    ASK_FOR_FILE,
    matchesHint,
    videoPrompt,
    pageState,
    chatState,
    pickVideo,
    pendingVideo,
    lastBubbleLinks,
    pickVideoUrl,
    quotaHit,
    denyApprovals,
    findSendButton,
    chunk,
    toBase64,
    fromBase64,
  };
  globalThis.MuseDom = MuseDom;
  if (typeof module !== "undefined") module.exports = MuseDom;
})();
