import { test } from "node:test";
import assert from "node:assert/strict";
import { accountInput, bounded, external, localArgs, paymentPage, request } from "../src/main/validation";

test("external navigation cannot invoke local executables, files or embedded credentials", () => {
  for (const url of [
    "file:///etc/passwd",
    "javascript:alert(1)",
    "data:text/html,test",
    "https://user:secret@example.test",
    "smb://server/share",
    "\\\\server\\share",
    "//server/share",
    "afp://server/share",
  ])
    assert.throws(() => external(url));
  assert.equal(
    external("https://example.test/docs"),
    "https://example.test/docs",
  );
  assert.equal(
    external("mailto:hello@example.test"),
    "mailto:hello@example.test",
  );
  // Some mail apps attach a local file named by `attach=`; only the message fields stay.
  assert.equal(
    external("mailto:hello@example.test?subject=Hi%20there&attach=/Users/me/.ssh/id_ed25519&Attachment=x&body=b"),
    "mailto:hello@example.test?subject=Hi%20there&body=b",
  );
  assert.equal(
    external("mailto:hello@example.test?attach=%2Fetc%2Fpasswd"),
    "mailto:hello@example.test",
  );
});
test("local management cannot escape its workspace, trust policy or credential channel", () => {
  for (const option of [
    "--workspace=/tmp/elsewhere",
    "--data-dir=/tmp/elsewhere",
    "--trust-project",
    "--disable-project-config",
    "--chat-home",
    "--yolo",
    "--key=secret",
    "--token=secret",
    "--show-secrets",
    "-w",
    "-s",
  ])
    assert.throws(() => localArgs(["extension", "list", option]));
  assert.throws(() => localArgs(["run", "a task"]));
  assert.throws(() => localArgs(["auth", "set", "provider", "secret"]));
  assert.deepEqual(
    localArgs([
      "extension",
      "install",
      "/tmp/space and ; literal.ts",
      "--options",
      "{}",
    ]),
    ["extension", "install", "/tmp/space and ; literal.ts", "--options", "{}"],
  );
});
test("IPC bounds reject oversized arguments and invalid calls", () => {
  assert.throws(() => bounded("x".repeat(100), 64));
  assert.throws(() =>
    request.parse({
      connection: "workspace",
      method: "info",
      args: Array(9).fill(null),
    }),
  );
});

test("a window buys by product code only: no address, account, token or stray field of its own", () => {
  for (const input of [
    { action: "plans" },
    { action: "checkout", kind: "subscription", planCode: "pass_plus", interval: "month" },
    { action: "checkout", kind: "subscription", planCode: "pass_team", interval: "month", seats: 3 },
    { action: "checkout", kind: "topup", topupCode: "topup_10" },
    { action: "checkout", kind: "trial" },
    { action: "billing-portal" },
    { action: "extra-usage", enabled: false },
    { action: "privacy" },
    { action: "update-privacy", regionPolicy: "global" },
    { action: "update-privacy", allowTraining: true },
    { action: "status" },
    { action: "web", page: "pass" },
  ])
    assert.deepEqual(accountInput(input), input);
  for (const input of [
    undefined,
    null,
    "checkout",
    {},
    { action: "toString" },
    { action: "__proto__" },
    { action: "checkout" },
    { action: "checkout", kind: "gift" },
    { action: "checkout", kind: "subscription" },
    { action: "checkout", kind: "subscription", planCode: "https://evil.test" },
    { action: "checkout", kind: "subscription", planCode: "pass", interval: "week" },
    { action: "checkout", kind: "subscription", planCode: "pass", seats: 2.5 },
    { action: "checkout", kind: "subscription", planCode: "pass", url: "https://evil.test" },
    { action: "checkout", kind: "topup", topupCode: "topup_10", planCode: "max" },
    { action: "checkout", kind: "trial", accountId: "00000000-0000-4000-8000-00000000d002" },
    { action: "billing-portal", returnUrl: "https://evil.test" },
    { action: "extra-usage" },
    { action: "extra-usage", enabled: "yes" },
    { action: "update-privacy" },
    { action: "update-privacy", regionPolicy: "moon" },
    { action: "web", page: "https://evil.test" },
    { action: "status", token: "x" },
  ])
    assert.throws(() => accountInput(input), Error, JSON.stringify(input));
});

// The window says which account it shows, for the account client to compare; it never picks one.
test("a change may name the account it was made for, and never another to make it on", () => {
  const account = "00000000-0000-4000-8000-00000000d002";
  for (const change of [
    { action: "checkout", kind: "subscription", planCode: "pass_team", interval: "month", seats: 3 },
    { action: "checkout", kind: "topup", topupCode: "topup_10" },
    { action: "checkout", kind: "trial" },
    { action: "billing-portal" },
    { action: "extra-usage", enabled: true },
    { action: "update-privacy", allowTraining: false },
  ]) {
    assert.deepEqual(accountInput(change), change);
    assert.deepEqual(accountInput({ ...change, expectedAccountId: account }), { ...change, expectedAccountId: account });
    for (const extra of [
      { expectedAccountId: "team" },
      { expectedAccountId: "" },
      { expectedAccountId: null },
      { expectedAccountId: [account] },
      { accountId: account },
      { accountId: account, expectedAccountId: account },
    ])
      assert.throws(() => accountInput({ ...change, ...extra }), Error, JSON.stringify({ ...change, ...extra }));
  }
  // What only reads, or changes the account itself, has no use for it.
  for (const action of ["plans", "privacy", "status", "select", "web"])
    assert.throws(() => accountInput({ action, expectedAccountId: account }), Error, action);
});

test("a payment page is a web page, encrypted unless it is on this computer", () => {
  const stripe = "https://checkout.stripe.com/c/pay/cs_live_a1?locale=en#fidkdWxOYHwnPyd1";
  assert.equal(paymentPage(stripe), stripe);
  assert.equal(paymentPage("http://127.0.0.1:4010/pay#x"), "http://127.0.0.1:4010/pay#x");
  for (const url of [
    undefined,
    "",
    "mailto:pay@example.test",
    "http://checkout.stripe.com/c/pay",
    "http://127.0.0.1.evil.test/pay",
    "https://user:secret@checkout.stripe.com/pay",
    "file:///etc/passwd",
    "javascript:alert(1)",
  ])
    assert.throws(() => paymentPage(url), Error, String(url));
});
