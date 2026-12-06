// Hauler's browser extension: hands each new download to Hauler through its native helper
// (`hauler native-host`), following Hauler's "From the browser" setting:
//   off      - the browser keeps every download;
//   headless - Hauler takes it in the background;
//   window   - Hauler takes it and opens its window;
//   ask      - a notification asks: Hauler or the browser.
// The browser's download is paused while Hauler decides and is only cancelled once Hauler has
// added it, so a download is never lost. Private-window downloads always stay in the browser.

const HOST = "io.github.asafelobotomy.hauler";
const asking = new Map(); // notification id -> download item

function ask(message) {
  return new Promise((resolve) => {
    chrome.runtime.sendNativeMessage(HOST, message, (reply) => {
      resolve(chrome.runtime.lastError ? null : reply);
    });
  });
}

async function cookieHeader(url) {
  try {
    const cookies = await chrome.cookies.getAll({ url });
    return cookies.map((c) => `${c.name}=${c.value}`).join("; ");
  } catch {
    return "";
  }
}

function eligible(item) {
  return /^https?:/i.test(item.finalUrl || item.url) && !item.incognito && item.state === "in_progress";
}

async function handOver(item, force) {
  const url = item.finalUrl || item.url;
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
    await chrome.downloads.cancel(item.id).catch(() => {});
    await chrome.downloads.erase({ id: item.id }).catch(() => {});
  } else {
    await chrome.downloads.resume(item.id).catch(() => {});
  }
}

chrome.downloads.onCreated.addListener(async (item) => {
  if (!eligible(item)) return;
  await chrome.downloads.pause(item.id).catch(() => {});
  const hello = await ask({ type: "hello" });
  const mode = hello ? hello.mode : "off";
  if (mode === "headless" || mode === "window") {
    await handOver(item, false);
  } else if (mode === "ask") {
    const name = (item.finalUrl || item.url).split(/[?#]/)[0].split("/").pop() || "this download";
    const id = await chrome.notifications.create({
      type: "basic",
      iconUrl: "icon-128.png",
      title: "Download with Hauler?",
      message: decodeURIComponent(name),
      buttons: [{ title: "Hauler" }, { title: "Browser" }],
      requireInteraction: true,
    });
    asking.set(id, item);
  } else {
    await chrome.downloads.resume(item.id).catch(() => {});
  }
});

chrome.notifications.onButtonClicked.addListener(async (id, button) => {
  const item = asking.get(id);
  asking.delete(id);
  chrome.notifications.clear(id);
  if (!item) return;
  if (button === 0) await handOver(item, true);
  else await chrome.downloads.resume(item.id).catch(() => {});
});

chrome.notifications.onClosed.addListener(async (id) => {
  const item = asking.get(id);
  asking.delete(id);
  if (item) await chrome.downloads.resume(item.id).catch(() => {});
});
