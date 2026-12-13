// Hauler's browser extension: hands each new download to Hauler through its native helper
// (`hauler native-host`), following Hauler's "From the browser" setting:
//   off      - the browser keeps every download;
//   headless - Hauler takes it in the background;
//   window   - Hauler takes it and opens its window;
//   ask      - a notification asks: Hauler or the browser.
// The browser's download is paused while Hauler decides and is only cancelled once Hauler has
// added it, so a download is never lost. (Firefox: it runs on while Hauler is asked, then is
// cancelled before the hand-over and started again if Hauler doesn't take it.) Private-window downloads always stay in the browser.
// The same script runs in Firefox and its forks (browser/firefox/manifest.json); their
// notifications can't hold buttons, so there "ask" opens a small window (ask.html) instead.

const HOST = "io.github.asafelobotomy.hauler";
const FIREFOX = typeof browser !== "undefined" && typeof browser.runtime.getBrowserInfo === "function";
// Firefox's `chrome.*` takes callbacks only (Manifest V2); its `browser.*` returns promises.
const api = FIREFOX ? browser : chrome;
const asking = new Map(); // notification id, or "w" + window id -> download item

function ask(message) {
  if (FIREFOX) return api.runtime.sendNativeMessage(HOST, message).catch(() => null);
  return new Promise((resolve) => {
    chrome.runtime.sendNativeMessage(HOST, message, (reply) => {
      resolve(chrome.runtime.lastError ? null : reply);
    });
  });
}

async function cookieHeader(url) {
  try {
    const cookies = await api.cookies.getAll({ url });
    return cookies.map((c) => `${c.name}=${c.value}`).join("; ");
  } catch {
    return "";
  }
}

function eligible(item) {
  // A download this extension started itself (given back to Firefox) stays in the browser.
  if (item.byExtensionId && item.byExtensionId === api.runtime.id) return false;
  return /^https?:/i.test(item.finalUrl || item.url) && !item.incognito && item.state === "in_progress";
}

async function handOver(item, force) {
  const url = item.finalUrl || item.url;
  // Firefox puts an empty file under the final name while it downloads; left there, Hauler would
  // save as "name (1)". So Firefox's download goes first, and is started again if Hauler says no.
  if (FIREFOX) {
    const [now] = await api.downloads.search({ id: item.id }).catch(() => []);
    if (now && now.state === "complete") return; // finished while Hauler was asked: keep it
    await api.downloads.cancel(item.id).catch(() => {});
    await api.downloads.erase({ id: item.id }).catch(() => {});
  }
  const reply = await ask({
    type: "take",
    url,
    referrer: item.referrer || "",
    cookies: await cookieHeader(url),
    user_agent: navigator.userAgent,
    filename: item.filename ? item.filename.split("/").pop() : "",
    force,
  });
  if (reply && reply.taken) {
    await api.downloads.cancel(item.id).catch(() => {});
    await api.downloads.erase({ id: item.id }).catch(() => {});
  } else if (FIREFOX) {
    await api.downloads.download({ url, saveAs: false }).catch(() => {});
  } else {
    await api.downloads.resume(item.id).catch(() => {});
  }
}

function fileName(item) {
  const last = (item.finalUrl || item.url).split(/[?#]/)[0].split("/").pop() || "this download";
  try {
    return decodeURIComponent(last);
  } catch {
    return last;
  }
}

api.downloads.onCreated.addListener(async (item) => {
  if (!eligible(item)) return;
  // Firefox can't always resume a paused download (a server without ranges loses it), so there
  // the download runs on while Hauler is asked, and is only paused for the "ask" window.
  if (!FIREFOX) await api.downloads.pause(item.id).catch(() => {});
  const hello = await ask({ type: "hello" });
  const mode = hello ? hello.mode : "off";
  if (mode === "headless" || mode === "window") {
    await handOver(item, false);
  } else if (mode === "ask") {
    const name = fileName(item);
    if (FIREFOX) {
      if (item.canResume) await api.downloads.pause(item.id).catch(() => {});
      const query = new URLSearchParams({ id: String(item.id), name });
      const win = await api.windows.create({
        url: api.runtime.getURL(`ask.html?${query}`),
        type: "popup",
        width: 420,
        height: 170,
      });
      asking.set(`w${win.id}`, item);
      return;
    }
    const id = await api.notifications.create({
      type: "basic",
      iconUrl: "icon-128.png",
      title: "Download with Hauler?",
      message: name,
      buttons: [{ title: "Hauler" }, { title: "Browser" }],
      requireInteraction: true,
    });
    asking.set(id, item);
  } else if (!FIREFOX) {
    await api.downloads.resume(item.id).catch(() => {});
  }
});

api.notifications.onButtonClicked.addListener(async (id, button) => {
  const item = asking.get(id);
  asking.delete(id);
  api.notifications.clear(id);
  if (!item) return;
  if (button === 0) await handOver(item, true);
  else await api.downloads.resume(item.id).catch(() => {});
});

api.notifications.onClosed.addListener(async (id) => {
  const item = asking.get(id);
  asking.delete(id);
  if (item) await api.downloads.resume(item.id).catch(() => {});
});

// The ask window (Firefox): its answer, or the window closed without one.
api.runtime.onMessage.addListener((message, sender, reply) => {
  if (message?.type !== "ask-answer" || sender.id !== api.runtime.id) return;
  const key = [...asking.keys()].find((k) => k.startsWith("w") && asking.get(k).id === message.id);
  const item = key && asking.get(key);
  if (key) asking.delete(key);
  if (item) {
    if (message.hauler) handOver(item, true);
    else api.downloads.resume(item.id).catch(() => {});
  }
  reply({});
});

if (api.windows) {
  api.windows.onRemoved.addListener(async (windowId) => {
    const item = asking.get(`w${windowId}`);
    asking.delete(`w${windowId}`);
    if (item) await api.downloads.resume(item.id).catch(() => {});
  });
}
