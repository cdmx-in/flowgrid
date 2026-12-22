// Appends live log text. textContent only: log output is never parsed as HTML.
const source = new EventSource(document.currentScript.dataset.events);
source.addEventListener("log", (e) => {
  const chunk = JSON.parse(e.data);
  document.getElementById("log-" + chunk.step).textContent += chunk.text;
});
source.addEventListener("reload", () => {
  source.close();
  location.reload();
});
