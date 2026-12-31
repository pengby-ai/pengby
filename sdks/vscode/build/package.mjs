/** `npm run package`: writes `pengby-vscode.vsix` next to package.json, where `pengby ide install` looks for it. */
import { writeFile } from "node:fs/promises";
import { root, vsix } from "./vsix.mjs";

const { manifest, bytes } = await vsix();
await writeFile(`${root}pengby-vscode.vsix`, bytes);
console.log(`pengby-vscode.vsix: ${manifest.publisher}.${manifest.name} ${manifest.version}, ${Math.ceil(bytes.length / 1024)} KB`);
