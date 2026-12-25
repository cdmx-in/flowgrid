import assert from "node:assert/strict";
import { test } from "node:test";
import {
  bytes, clockFrom, runnerStates, describeAgent, elapsed, inWeek, parseAgent, percent, serverNow, shortSource,
  stateWord, stripMarks, stripSummary, successLine, weekLabel, weekWindow, WEEK_SECS,
} from "../src/format.ts";

const agents = {
  "Mozilla/5.0 (X11; Linux x86_64; rv:130.0) Gecko/20100101 Firefox/130.0": "Firefox 130 on Linux",
  "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36": "Chrome 126 on Windows",
  "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36 Edg/126.0.2592.87": "Edge 126 on Windows",
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.5 Safari/605.1.15": "Safari 17 on macOS",
  "Mozilla/5.0 (iPhone; CPU iPhone OS 17_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.5 Mobile/15E148 Safari/604.1": "Safari 17 on iOS 17",
  "Mozilla/5.0 (iPhone; CPU iPhone OS 17_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) CriOS/126.0.6478.153 Mobile/15E148 Safari/604.1": "Chrome 126 on iOS 17",
  "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Mobile Safari/537.36": "Chrome 126 on Android 14",
  "Mozilla/5.0 (Linux; Android 13; SAMSUNG SM-S918B) AppleWebKit/537.36 (KHTML, like Gecko) SamsungBrowser/25.0 Chrome/121.0.0.0 Mobile Safari/537.36": "Samsung Internet 25 on Android 13",
  "Mozilla/5.0 (X11; CrOS x86_64 14541.0.0) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36": "Chrome 126 on ChromeOS",
  "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/125.0.0.0 Safari/537.36 OPR/111.0.0.0": "Opera 111 on Windows",
  "Mozilla/5.0 (X11; Ubuntu; Linux x86_64; rv:128.0) Gecko/20100101 Firefox/128.0": "Firefox 128 on Linux",
  "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) HeadlessChrome/151.0.0.0 Safari/537.36": "Chrome 151 on Linux",
  "curl/8.5.0": "curl 8",
  "Wget/1.21.4": "Wget 1",
  "python-requests/2.32.3": "Python requests 2",
  "Go-http-client/2.0": "Go HTTP client 2",
  "PostmanRuntime/7.39.0": "Postman 7",
};

test("user agents of real browsers and tools", () => {
  for (const [ua, expected] of Object.entries(agents)) assert.equal(describeAgent(ua), expected, ua);
});

test("a user agent that says nothing shows as unknown", () => {
  for (const ua of ["", "  ", "Mozilla", "x".repeat(10_000), null, undefined, 42, {}, "\u0000\u0001", "😀".repeat(50)]) {
    const { browser } = parseAgent(ua);
    assert.equal(browser, "Unknown browser", String(ua).slice(0, 20));
  }
  assert.equal(describeAgent(""), "Unknown browser");
  // Only a system is known.
  assert.equal(describeAgent("(X11; Linux)"), "Unknown browser on Linux");
});

test("what a hostile user agent says never comes back out", () => {
  const hostile = [
    "<script>alert(1)</script>",
    "<img src=x onerror=alert(1)> Firefox/<b>130</b>",
    "Firefox/130<script>alert(1)</script>",
    "javascript:alert(1) Chrome/1\"><svg onload=alert(1)>",
    "' OR 1=1 -- Windows NT",
    "${process.env.SECRET} {{constructor.constructor('alert(1)')()}}",
  ];
  for (const ua of hostile) {
    const text = describeAgent(ua);
    assert.match(text, /^[A-Za-z0-9 ]+$/, `${ua} gave ${text}`);
    assert.ok(!/[<>"'&{}$]/.test(text));
  }
  // The version is digits, at most three, whatever follows.
  assert.equal(describeAgent("Firefox/130<script>"), "Firefox 130");
  assert.equal(describeAgent("Firefox/<script>"), "Unknown browser");
  assert.equal(describeAgent("Firefox/99999999999"), "Firefox 999");
});

test("elapsed is counted from the server's clock and never negative", () => {
  assert.equal(elapsed(1000, 1005), 5);
  assert.equal(elapsed(1000, 1005.9), 5);
  assert.equal(elapsed(1000, 990), 0);
  assert.equal(elapsed(null, 0), null);
  assert.equal(elapsed(undefined, 0), null);
});

test("the server's clock moves on between answers", () => {
  // An answer says the server's time is 1000 s when this browser's clock reads 5,000,000 ms.
  const clock = clockFrom(1000, 5_000_000);
  assert.equal(serverNow(clock, 5_000_000), 1000);
  // Five and sixty seconds later, with no new answer: time has passed. (Taking the offset again
  // at every reading, as the page once did, gives 1000 each time, and no duration ticks.)
  assert.equal(serverNow(clock, 5_005_000), 1005);
  assert.equal(serverNow(clock, 5_060_400), 1060);
  // A server whose clock differs from this browser's.
  const ahead = clockFrom(1_000_100, 1_000_000_000);
  assert.equal(serverNow(ahead, 1_000_000_000), 1_000_100);
  assert.equal(serverNow(ahead, 1_000_007_000), 1_000_107);
  // A new answer takes a new offset, which is how drift is corrected.
  const again = clockFrom(1070, 5_065_000);
  assert.equal(serverNow(again, 5_065_000), 1070);
});

test("the week is seven days of seconds, counted back from now", () => {
  const now = 2_000_000_000;
  assert.deepEqual(weekWindow(now), { since: now - 604_800, until: now });
  assert.equal(WEEK_SECS, 604_800);
  // Both ends belong to it. A second outside either does not.
  assert.ok(inWeek(now - WEEK_SECS, now));
  assert.ok(!inWeek(now - WEEK_SECS - 1, now));
  assert.ok(inWeek(now, now));
  assert.ok(!inWeek(now + 1, now));
  // Moving the clock an hour moves the window an hour, at any hour of the day.
  for (let h = 0; h < 48; h++) {
    const at = now + h * 3600;
    assert.equal(inWeek(now - WEEK_SECS + 1, at), h === 0, `hour ${h}`);
  }
  assert.match(weekLabel(1_766_412_300), /^\d{1,2} \w{3} \d{4} to \d{1,2} \w{3} \d{4}$/);
});

test("percent", () => {
  assert.equal(percent(0.625), "63%");
  assert.equal(percent(1), "100%");
  assert.equal(percent(0), "0%");
  assert.equal(percent(null), "–");
  assert.equal(percent(NaN), "–");
});

const mark = (run_id, state, at = 0) => ({ run_id, number: run_id, state, at });

test("a run strip keeps the newest ten, oldest first, each with words", () => {
  const runs = Array.from({ length: 13 }, (_, i) => mark(i + 1, i % 2 ? "failure" : "success", 1000 - i));
  const marks = stripMarks(runs, 1000);
  assert.equal(marks.length, 10);
  assert.equal(marks[0].key, 4);
  assert.equal(marks[9].key, 13);
  assert.equal(marks[9].label, "Run 13: succeeded, just now");
  assert.equal(stripMarks([], 0).length, 0);
  // Every state has words, and one this code does not know still shows as text.
  for (const [state, word] of [["success", "succeeded"], ["failure", "failed"], ["timed_out", "timed out"], ["lost", "lost"],
    ["cancelled", "cancelled"], ["skipped", "skipped"], ["running", "running"], ["queued", "queued"]]) {
    assert.equal(stateWord(state), word);
  }
  assert.equal(stateWord("awaiting_approval"), "awaiting approval");
});

test("the text alternative of a strip", () => {
  assert.equal(stripSummary([]), "No runs yet");
  assert.equal(stripSummary([mark(1, "success")]), "Last 1 run: 1 succeeded");
  const runs = [mark(1, "success"), mark(2, "success"), mark(3, "failure"), mark(4, "cancelled"), mark(5, "timed_out")];
  assert.equal(stripSummary(runs), "Last 5 runs: 2 succeeded, 1 failed, 1 cancelled, 1 timed out");
  const many = Array.from({ length: 30 }, (_, i) => mark(i, "success"));
  assert.equal(stripSummary(many), "Last 10 runs: 10 succeeded");
});

test("a project's source, short", () => {
  assert.equal(shortSource("https://github.com/acme/app.git"), "github.com/acme/app");
  assert.equal(shortSource("https://user:token@git.example.com/x/y/"), "git.example.com/x/y");
  assert.equal(shortSource("ssh://git@host/x"), "host/x");
  assert.equal(shortSource(""), "");
});

test("a size in bytes reads as a person would say it", () => {
  assert.equal(bytes(0), "0 B");
  assert.equal(bytes(1023), "1023 B");
  assert.equal(bytes(1024), "1 KiB");
  assert.equal(bytes(256 * 1024), "256 KiB");
  assert.equal(bytes(3.5 * 1024 * 1024), "3.5 MiB");
  assert.equal(bytes(10 * 1024 * 1024), "10 MiB");
});

test("the states of a runner are the words of its status, without the space after the comma", () => {
  // What the server sends for a runner that is up and not taking runs.
  assert.deepEqual(runnerStates("online, paused"), ["online", "paused"]);
  assert.ok(runnerStates("online, paused").includes("paused"));
  assert.deepEqual(runnerStates("online"), ["online"]);
  assert.deepEqual(runnerStates("offline,paused"), ["offline", "paused"]);
  assert.deepEqual(runnerStates(""), []);
});

test("the success rate says that it counts builds", () => {
  assert.equal(successLine(0, 0), "No build has finished");
  assert.equal(successLine(1, 1), "1 of 1 build succeeded");
  assert.equal(successLine(0, 2), "0 of 2 builds succeeded");
});
