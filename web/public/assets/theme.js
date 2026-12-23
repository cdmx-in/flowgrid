// Runs before the first paint (index.html loads it in the head), so that the page never flashes the wrong
// colours. The same rule as theme.ts. An external file: the policy allows no inline script.
try {
  var t = localStorage.getItem("theme");
  document.documentElement.dataset.theme = t === "light" || t === "dark" ? t : matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
} catch (e) { /* storage refused: main.tsx applies the preference */ }
