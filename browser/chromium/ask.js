// The "ask" window for browsers whose notifications can't hold buttons (Firefox and its forks).
// Closing the window without choosing keeps the download in the browser.
const params = new URLSearchParams(location.search);
const id = Number(params.get("id"));
document.getElementById("name").textContent = params.get("name") || "";
const api = typeof browser !== "undefined" ? browser : chrome;
function answer(hauler) {
  Promise.resolve(api.runtime.sendMessage({ type: "ask-answer", id, hauler }))
    .catch(() => {})
    .finally(() => window.close());
}
document.getElementById("hauler").addEventListener("click", () => answer(true));
document.getElementById("browser").addEventListener("click", () => answer(false));
document.addEventListener("keydown", (e) => { if (e.key === "Escape") answer(false); });
