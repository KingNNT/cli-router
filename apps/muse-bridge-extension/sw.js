// Service worker: keeps the WebSocket to cli-router, owns the dedicated
// muse.ai tab, and relays jobs and results between the proxy and the page.

const VERSION = chrome.runtime.getManifest().version;
const MUSE_NEW_THREAD = "https://muse.ai/thread/new";
const DEFAULT_PROXY = "http://127.0.0.1:8787";
const MAX_BACKOFF_MS = 30_000;

let ws = null;
let connecting = false;
let backoffMs = 1000;
let reconnectTimer = null;
let currentJob = null;

const setState = (patch) =>
  chrome.storage.session.get("bridgeState").then(({ bridgeState }) =>
    chrome.storage.session.set({ bridgeState: { ...(bridgeState || {}), ...patch, at: Date.now() } }),
  );

const settings = async () => {
  const { proxyUrl, token } = await chrome.storage.local.get(["proxyUrl", "token"]);
  return { proxyUrl: proxyUrl || DEFAULT_PROXY, token: token || "" };
};

const wsUrl = (proxyUrl, token) => {
  const u = new URL("/bridge/muse-web/ws", proxyUrl);
  u.protocol = u.protocol === "https:" ? "wss:" : "ws:";
  u.searchParams.set("token", token);
  return u.toString();
};

const send = (frame) => {
  if (ws && ws.readyState === WebSocket.OPEN) {
    ws.send(JSON.stringify(frame));
    return true;
  }
  return false;
};

const scheduleReconnect = () => {
  if (reconnectTimer) return;
  reconnectTimer = setTimeout(() => {
    reconnectTimer = null;
    connect();
  }, backoffMs);
  backoffMs = Math.min(backoffMs * 2, MAX_BACKOFF_MS);
};

async function connect() {
  if (connecting || (ws && ws.readyState <= WebSocket.OPEN)) return;
  const { proxyUrl, token } = await settings();
  if (!token) {
    await setState({ connection: "no_token" });
    return;
  }
  connecting = true;
  let sock;
  try {
    sock = new WebSocket(wsUrl(proxyUrl, token));
  } catch (e) {
    connecting = false;
    await setState({ connection: "error", error: String(e) });
    scheduleReconnect();
    return;
  }
  ws = sock;
  sock.onopen = async () => {
    connecting = false;
    backoffMs = 1000;
    // The proxy failed any job that was running when the old connection
    // dropped; stop it in the page so it does not block the next one.
    if (currentJob) {
      const stale = currentJob;
      currentJob = null;
      const tab = await liveTab();
      if (tab) chrome.tabs.sendMessage(tab.id, { kind: "cancel_job", job: stale }).catch(() => {});
      await setState({ job: null });
    }
    const page = await pageState();
    sock.send(JSON.stringify({ type: "hello", version: VERSION, tab: page.tab }));
    await setState({ connection: "connected", tab: page.tab, error: null });
  };
  sock.onmessage = (ev) => {
    let frame;
    try {
      frame = JSON.parse(ev.data);
    } catch {
      return;
    }
    onFrame(frame);
  };
  sock.onclose = () => {
    connecting = false;
    if (ws === sock) ws = null;
    setState({ connection: "disconnected" });
    scheduleReconnect();
  };
}

const reconnectNow = () => {
  backoffMs = 1000;
  if (ws) ws.close();
  else connect();
};

// ── Dedicated muse.ai tab ──────────────────────────────────────────────

const storedTabId = async () => (await chrome.storage.session.get("tabId")).tabId;

const liveTab = async () => {
  const tabId = await storedTabId();
  if (!tabId) return null;
  try {
    return await chrome.tabs.get(tabId);
  } catch {
    return null;
  }
};

const waitComplete = (tabId, timeoutMs = 60_000) =>
  new Promise((resolve) => {
    const done = (ok) => {
      chrome.tabs.onUpdated.removeListener(listener);
      clearTimeout(timer);
      resolve(ok);
    };
    const listener = (id, info) => {
      if (id === tabId && info.status === "complete") done(true);
    };
    const timer = setTimeout(() => done(false), timeoutMs);
    chrome.tabs.onUpdated.addListener(listener);
    chrome.tabs.get(tabId).then(
      (t) => t.status === "complete" && done(true),
      () => done(false),
    );
  });

let opening = null;

/** The extension's own muse.ai tab, in an unfocused window of its own. */
function ensureTab() {
  // One window even when a job and the popup ask at the same moment.
  opening ??= openTab().finally(() => {
    opening = null;
  });
  return opening;
}

async function openTab() {
  const tab = await liveTab();
  if (tab) return tab.id;
  const win = await chrome.windows.create({
    url: MUSE_NEW_THREAD,
    focused: false,
    width: 1200,
    height: 900,
  });
  const tabId = win.tabs[0].id;
  await chrome.storage.session.set({ tabId });
  await waitComplete(tabId);
  return tabId;
}

/** `{tab, generating}` from the content script, or `missing`/`loading`. */
async function pageState() {
  const tab = await liveTab();
  if (!tab) return { tab: "missing", generating: false };
  try {
    const s = await chrome.tabs.sendMessage(tab.id, { kind: "page_state" });
    return { tab: s.tab, generating: !!s.generating };
  } catch {
    return { tab: "loading", generating: false };
  }
}

const reportStatus = async () => {
  const page = await pageState();
  send({ type: "status", tab: page.tab, generating: page.generating });
  await setState({ tab: page.tab });
};

/** Open a blank thread: the page's own router if it exposes one, else load the URL. */
async function newThread(tabId) {
  try {
    const [res] = await chrome.scripting.executeScript({
      target: { tabId },
      world: "MAIN",
      func: () => {
        const router = window.next?.router;
        if (!location.hostname.endsWith("muse.ai") || typeof router?.push !== "function") return false;
        router.push("/thread/new");
        return true;
      },
    });
    if (res?.result) return;
  } catch {
    // Fall through to a full navigation.
  }
  await chrome.tabs.update(tabId, { url: MUSE_NEW_THREAD });
  await waitComplete(tabId);
}

const fail = (job, code, message) => {
  send({ type: "failed", job, code, message });
  if (currentJob === job) currentJob = null;
  setState({ job: null });
};

async function runJob(frame) {
  currentJob = frame.job;
  await setState({ job: { id: frame.job, prompt: frame.prompt, since: Date.now() } });
  let tabId;
  try {
    tabId = await ensureTab();
    await newThread(tabId);
  } catch (e) {
    fail(frame.job, "page_changed", `could not open the muse.ai tab: ${e}`);
    return;
  }
  // The content script may still be loading after a navigation.
  const deadline = Date.now() + 30_000;
  while (Date.now() < deadline) {
    if (currentJob !== frame.job) return;
    try {
      const r = await chrome.tabs.sendMessage(tabId, { kind: "run_job", spec: frame });
      if (r?.accepted) return;
    } catch {
      // Not injected yet.
    }
    await new Promise((r) => setTimeout(r, 1000));
  }
  fail(frame.job, "page_changed", "the muse.ai tab did not accept the job");
}

async function onFrame(frame) {
  switch (frame.type) {
    case "ping":
      send({ type: "pong" });
      reportStatus();
      break;
    case "job":
      runJob(frame);
      break;
    case "cancel": {
      const tab = await liveTab();
      if (tab) chrome.tabs.sendMessage(tab.id, { kind: "cancel_job", job: frame.job }).catch(() => {});
      break;
    }
  }
}

// ── Wiring ─────────────────────────────────────────────────────────────

chrome.runtime.onMessage.addListener((msg, _sender, reply) => {
  if (msg.kind === "to_proxy") {
    const f = msg.frame;
    const ok = send(f);
    if ((f.type === "video_end" || f.type === "failed") && currentJob === f.job) {
      currentJob = null;
      setState({ job: null });
    }
    reply({ ok });
  } else if (msg.kind === "open_tab") {
    ensureTab()
      .then(async (tabId) => {
        const tab = await chrome.tabs.get(tabId);
        await chrome.windows.update(tab.windowId, { focused: true });
        reply({ ok: true });
      })
      .catch((e) => reply({ ok: false, error: String(e) }));
    return true;
  } else if (msg.kind === "reconnect") {
    reconnectNow();
    reply({ ok: true });
  }
  return false;
});

chrome.tabs.onRemoved.addListener(async (tabId) => {
  if (tabId !== (await storedTabId())) return;
  await chrome.storage.session.remove("tabId");
  if (currentJob) fail(currentJob, "page_changed", "the muse.ai tab was closed");
  reportStatus();
});

chrome.storage.onChanged.addListener((changes, area) => {
  if (area === "local" && (changes.token || changes.proxyUrl)) reconnectNow();
});

// MV3 workers sleep when idle; the proxy's 20 s pings keep a connected one
// awake, and this alarm wakes a sleeping one to reconnect.
chrome.alarms.create("reconnect", { periodInMinutes: 0.5 });
chrome.alarms.onAlarm.addListener((a) => a.name === "reconnect" && connect());
chrome.runtime.onStartup.addListener(connect);
chrome.runtime.onInstalled.addListener(connect);
connect();
