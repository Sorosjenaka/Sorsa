const showTags = document.getElementById("showTags");
const showDelta = document.getElementById("showDelta");
const lastDate = document.getElementById("lastDate");
const clearCache = document.getElementById("clearCache");
const status = document.getElementById("status");

function send(message) {
  return new Promise((resolve) => {
    chrome.runtime.sendMessage(message, (response) => {
      resolve(response || { ok: false });
    });
  });
}

function formatDate(value) {
  if (!value) return "—";
  return String(value).replace("T00:00:00Z", " UTC");
}

async function refresh() {
  const response = await send({ type: "GET_SETTINGS" });
  if (!response.ok) {
    status.textContent = "Could not read settings.";
    return;
  }
  showTags.checked = Boolean(response.settings.showTags);
  showDelta.checked = Boolean(response.settings.showDelta);
  lastDate.textContent = formatDate(response.meta && response.meta.lastDataDate);
}

showTags.addEventListener("change", async () => {
  await send({ type: "SET_SETTINGS", settings: { showTags: showTags.checked } });
});

showDelta.addEventListener("change", async () => {
  await send({ type: "SET_SETTINGS", settings: { showDelta: showDelta.checked } });
});

clearCache.addEventListener("click", async () => {
  const response = await send({ type: "CLEAR_CACHE" });
  status.textContent = response.ok ? "Cache cleared." : "Could not clear cache.";
  lastDate.textContent = "—";
});

refresh();
