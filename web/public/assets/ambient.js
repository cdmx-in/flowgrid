// Runs before the first paint (index.html loads it in the head), so that the page never flashes the wrong
// state. The same rule as ambient.ts. An external file: the policy allows no inline script. It is a function
// so that it can be pasted into any other head script without sharing its names.
(function () {
  var root = document.documentElement, stored = null;
  try { stored = localStorage.getItem("flowgrid.ambient"); } catch (e) { /* storage refused: the default stands */ }
  var reduce = matchMedia("(prefers-reduced-motion: reduce)").matches;
  root.dataset.ambient = stored === "on" || stored === "off" ? stored : reduce ? "off" : "on";
  // Nothing moves behind a hidden tab. The animations keep their place and carry on from it.
  var rest = function () { root.classList.toggle("ambient-paused", document.hidden); };
  document.addEventListener("visibilitychange", rest);
  rest();
})();
