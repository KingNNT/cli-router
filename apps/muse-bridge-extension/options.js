const $ = (id) => document.getElementById(id);

chrome.storage.local.get(["proxyUrl", "token"]).then(({ proxyUrl, token }) => {
  $("proxyUrl").value = proxyUrl || "http://127.0.0.1:8787";
  $("token").value = token || "";
});

$("save").addEventListener("click", async () => {
  const proxyUrl = $("proxyUrl").value.trim().replace(/\/+$/, "") || "http://127.0.0.1:8787";
  try {
    new URL(proxyUrl);
  } catch {
    $("saved").textContent = "Not a valid URL";
    return;
  }
  await chrome.storage.local.set({ proxyUrl, token: $("token").value.trim() });
  $("saved").textContent = "Saved";
  setTimeout(() => ($("saved").textContent = ""), 2000);
});
