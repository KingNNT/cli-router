const $ = (id) => document.getElementById(id);

const LABELS = {
  connected: "connected",
  disconnected: "not connected (retrying)",
  no_token: "no bridge token — open Settings",
  error: "error",
  ready: "ready",
  loading: "loading",
  missing: "not open",
  signed_out: "signed out — sign in to muse.ai",
};

const render = ({ bridgeState: s = {} }) => {
  $("connection").textContent = LABELS[s.connection] || s.connection || "…";
  $("tab").textContent = LABELS[s.tab] || s.tab || "…";
  $("job").textContent = s.job ? s.job.prompt.slice(0, 80) : "none";
};

chrome.storage.session.get("bridgeState").then(render);
chrome.storage.onChanged.addListener((_c, area) => {
  if (area === "session") chrome.storage.session.get("bridgeState").then(render);
});

$("open").addEventListener("click", () => chrome.runtime.sendMessage({ kind: "open_tab" }));
$("reconnect").addEventListener("click", () => chrome.runtime.sendMessage({ kind: "reconnect" }));
$("options").addEventListener("click", () => chrome.runtime.openOptionsPage());
