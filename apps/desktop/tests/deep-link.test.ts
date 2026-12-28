import test from "node:test";
import assert from "node:assert/strict";
import { parseDeepLink } from "../src/deep-link";

test("a pengby link names a local folder and a chat, trimmed", () => {
  assert.deepEqual(parseDeepLink("pengby://open?workspace=/Users/me/app&session=thr_1"), {
    workspace: "/Users/me/app",
    session: "thr_1",
  });
  assert.deepEqual(
    parseDeepLink("  pengby://open?workspace=%20%2FUsers%2Fme%2Fmy%20app%20&session=%20thr_2%0A "),
    { workspace: "/Users/me/my app", session: "thr_2" },
  );
  assert.deepEqual(parseDeepLink("pengby://x?session=0199f000-0000-7000-8000-000000000001"), {
    session: "0199f000-0000-7000-8000-000000000001",
  });
  assert.deepEqual(parseDeepLink("pengby://open?workspace=C:%5CUsers%5Cme%5Capp"), {
    workspace: "C:\\Users\\me\\app",
  });
});

test("a link without a usable folder or chat opens nothing", () => {
  for (const link of [
    "",
    "not a url",
    "https://example.test/?workspace=/Users/me/app",
    "pengby://open",
    "pengby://open?workspace=%20&session=",
    // Not absolute: there is no folder it could mean.
    "pengby://open?workspace=app",
    "pengby://open?workspace=~/app",
    // Network shares, which resolving would already reach.
    "pengby://open?workspace=//server/share",
    "pengby://open?workspace=%5C%5Cserver%5Cshare",
    "pengby://open?workspace=%5C%5C%3F%5CUNC%5Cserver%5Cshare",
    "pengby://open?workspace=/%5Cserver/share",
    "pengby://open?workspace=C://server",
    "pengby://open?session=../../etc",
    "pengby://open?session=" + "x".repeat(201),
  ])
    assert.equal(parseDeepLink(link), undefined, link);
});
