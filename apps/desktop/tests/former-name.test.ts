import { test } from "node:test";
import assert from "node:assert/strict";
import { isDeepLink, parseDeepLink } from "../src/deep-link";
import { ownSetting, setting, settingPair } from "../src/environment";
import { isPengbyServer } from "../src/main/daemon-record";

test("a variable is read under its former name where its own is unset or empty", () => {
  assert.equal(setting("PENGBY_BIN", {}), undefined);
  assert.equal(setting("PENGBY_BIN", { HAARNESS_BIN: "/old" }), "/old");
  assert.equal(setting("PENGBY_BIN", { PENGBY_BIN: "", HAARNESS_BIN: "/old" }), "/old");
  assert.equal(setting("PENGBY_BIN", { PENGBY_BIN: "/new", HAARNESS_BIN: "/old" }), "/new");
  assert.equal(setting("PENGBY_BIN", { PENGBY_BIN: "" }), "");
  assert.equal(setting("PENGBY_BIN", { HAARNESS_BIN: "" }), "");
  assert.deepEqual(settingPair("PENGBY_BIN", "/x"), { PENGBY_BIN: "/x", HAARNESS_BIN: "/x" });
  assert.ok(ownSetting("PENGBY_HOME") && ownSetting("HAARNESS_HOME") && !ownSetting("MY_HAARNESS_HOME"));
});

test("links with the former scheme open as the new ones do", () => {
  for (const scheme of ["pengby", "haarness"]) {
    const link = scheme + "://open?session=thr_1";
    assert.ok(isDeepLink(link) && isDeepLink(link.toUpperCase()));
    assert.deepEqual(parseDeepLink(link), { session: "thr_1" });
  }
  assert.ok(!isDeepLink("https://pengby.com") && !isDeepLink("--pengby://open"));
  assert.equal(parseDeepLink("pengbyx://open?session=thr_1"), undefined);
});

test("a server is Pengby's under either name", () => {
  assert.ok(isPengbyServer("haarness") && isPengbyServer("pengby"));
  assert.ok(!isPengbyServer("other") && !isPengbyServer(undefined));
});
