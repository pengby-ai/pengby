import test from "node:test";
import assert from "node:assert/strict";
import { nothingDropped, sortFiles } from "../src/renderer/file-drop";
import { attachable, fileAttachments } from "../src/renderer/media";

test("dropped files are sorted by what a message can hold of each", async () => {
  const pdf = new File(["%PDF"], "guide.pdf", { type: "application/pdf" });
  const sheet = new File([new Uint8Array([80, 75, 3, 4, 0])], "budget.xlsx", { type: "application/vnd.ms-excel" });
  const mail = new File(["Dear team,\r\nhello"], "note.eml");
  const blob = new File([new Uint8Array([0, 255])], "");
  const paths: Record<string, string> = { "guide.pdf": "/d/guide.pdf", "budget.xlsx": "/d/budget.xlsx" };
  // Media attaches wherever it is; any other file is its path, else its text.
  assert.deepEqual(await sortFiles([pdf, sheet, mail, blob], (file) => paths[file.name] ?? ""), {
    media: [pdf],
    paths: ["/d/budget.xlsx"],
    texts: [{ name: "note.eml", text: "Dear team,\nhello" }],
    refused: ["Untitled"],
  });
  // For a chat on another computer no path of this one means anything.
  assert.deepEqual((await sortFiles([sheet], () => "")).refused, ["budget.xlsx"]);
  assert.equal(nothingDropped(), "Nothing was attached: the drag brought no file.");
});

test("a recording macOS types in its own way attaches as the audio it is", async () => {
  const saved = globalThis.FileReader;
  // Node has no FileReader; the page's gives a data URL.
  globalThis.FileReader = class {
    result = "";
    onload?: () => void;
    readAsDataURL(file: File) {
      void file.arrayBuffer().then((bytes) => {
        this.result = `data:${file.type};base64,${Buffer.from(bytes).toString("base64")}`;
        this.onload?.();
      });
    }
  } as unknown as typeof FileReader;
  try {
    const recording = new File(["sound"], "voice memo.m4a", { type: "audio/x-m4a" });
    assert.equal(await attachable(recording), true);
    assert.deepEqual(await fileAttachments([recording]), [
      { name: "voice memo.m4a", data: "data:audio/mp4;name=voice%20memo.m4a;base64," + Buffer.from("sound").toString("base64") },
    ]);
  } finally {
    globalThis.FileReader = saved;
  }
});
