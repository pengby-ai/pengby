/**
 * Writes the extension as a `.vsix`: a zip with the extension in `extension/`, a manifest and a list of file types.
 * The same sources give the same bytes.
 */
import { readFile } from "node:fs/promises";
import { extname } from "node:path";
import { fileURLToPath } from "node:url";
import { crc32, deflateRawSync } from "node:zlib";

export const root = fileURLToPath(new URL("..", import.meta.url));

/** Everything that ships. */
export const files = [
  "package.json",
  "README.md",
  "LICENSE",
  "dist/extension.js",
  "dist/webview.js",
  "dist/webview.css",
  "media/icon.png",
  "media/pengby.svg",
];

const TYPES = {
  ".css": "text/css",
  ".js": "application/javascript",
  ".json": "application/json",
  ".md": "text/markdown",
  ".png": "image/png",
  ".svg": "image/svg+xml",
  ".txt": "text/plain",
  ".vsixmanifest": "text/xml",
};

const escape = (text) =>
  String(text).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&apos;" })[c]);

/** What is wrong with a manifest, in words; empty when an editor will take it. */
export function problems(manifest, shipped = files) {
  const found = [];
  const need = (holds, message) => holds || found.push(message);
  need(/^[a-z0-9][a-z0-9-]*$/i.test(manifest.name ?? ""), "name is missing or not a plain word");
  need(/^[a-z0-9][a-z0-9-]*$/i.test(manifest.publisher ?? ""), "publisher is missing or not a plain word");
  need(/^\d+\.\d+\.\d+$/.test(manifest.version ?? ""), "version is not major.minor.patch");
  need(/^\^\d+\.\d+\.\d+$/.test(manifest.engines?.vscode ?? ""), "engines.vscode is missing");
  need(manifest.displayName && manifest.description, "displayName and description are needed");
  need(!manifest.dependencies, "dependencies are not shipped: bundle them");
  const at = (path) => (path ?? "").replace(/^\.\//, "");
  const paths = [manifest.main, manifest.icon, ...(manifest.contributes?.viewsContainers?.activitybar ?? []).map((one) => one.icon)];
  for (const path of paths) need(shipped.includes(at(path)), `${path} is named but not shipped`);
  // A version of the API newer than the oldest editor allowed would only fail there.
  const [types, engine] = [manifest.devDependencies?.["@types/vscode"], manifest.engines?.vscode].map((v) => at(v).replace("^", ""));
  need(types === engine, "@types/vscode is not the version in engines.vscode");
  const commands = new Set((manifest.contributes?.commands ?? []).map((one) => one.command));
  const used = [
    ...(manifest.contributes?.keybindings ?? []),
    ...Object.values(manifest.contributes?.menus ?? {}).flat(),
  ].flatMap((one) => (one.command ? [one.command] : []));
  for (const command of used) need(commands.has(command), `the command ${command} is used but not declared`);
  return found;
}

export function manifestXml(manifest) {
  const property = (id, value) => `      <Property Id="Microsoft.VisualStudio.${id}" Value="${escape(value)}"/>`;
  return `<?xml version="1.0" encoding="utf-8"?>
<PackageManifest Version="2.0.0" xmlns="http://schemas.microsoft.com/developer/vsx-schema/2011" xmlns:d="http://schemas.microsoft.com/developer/vsx-schema-design/2011">
  <Metadata>
    <Identity Language="en-US" Id="${escape(manifest.name)}" Version="${escape(manifest.version)}" Publisher="${escape(manifest.publisher)}"/>
    <DisplayName>${escape(manifest.displayName)}</DisplayName>
    <Description xml:space="preserve">${escape(manifest.description)}</Description>
    <Tags>${escape((manifest.keywords ?? []).join(","))}</Tags>
    <Categories>${escape((manifest.categories ?? []).join(","))}</Categories>
    <GalleryFlags>Public</GalleryFlags>
    <Properties>
${[
  property("Code.Engine", manifest.engines.vscode),
  property("Code.ExtensionDependencies", (manifest.extensionDependencies ?? []).join(",")),
  property("Code.ExtensionPack", (manifest.extensionPack ?? []).join(",")),
  property("Code.ExtensionKind", (manifest.extensionKind ?? []).join(",")),
  property("Code.LocalizedLanguages", ""),
  property("Services.Links.Source", manifest.repository.url),
  property("Services.GitHubFlavoredMarkdown", "true"),
].join("\n")}
    </Properties>
    <License>extension/LICENSE</License>
    <Icon>extension/${escape(manifest.icon)}</Icon>
  </Metadata>
  <Installation>
    <InstallationTarget Id="Microsoft.VisualStudio.Code"/>
  </Installation>
  <Dependencies/>
  <Assets>
    <Asset Type="Microsoft.VisualStudio.Code.Manifest" Path="extension/package.json" Addressable="true"/>
    <Asset Type="Microsoft.VisualStudio.Services.Content.Details" Path="extension/README.md" Addressable="true"/>
    <Asset Type="Microsoft.VisualStudio.Services.Content.License" Path="extension/LICENSE" Addressable="true"/>
    <Asset Type="Microsoft.VisualStudio.Services.Icons.Default" Path="extension/${escape(manifest.icon)}" Addressable="true"/>
  </Assets>
</PackageManifest>
`;
}

export function typesXml(names) {
  const extensions = [...new Set(names.map((name) => extname(name)).filter(Boolean))].sort();
  const missing = extensions.find((extension) => !TYPES[extension]);
  if (missing) throw new Error(`No file type is known for ${missing}`);
  const defaults = extensions.map((extension) => `<Default Extension="${extension}" ContentType="${TYPES[extension]}"/>`);
  // A file without an extension is named by itself.
  const others = names.filter((name) => !extname(name)).map((name) => `<Override PartName="/${name}" ContentType="text/plain"/>`);
  return `<?xml version="1.0" encoding="utf-8"?>\n<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">${[...defaults, ...others].join("")}</Types>\n`;
}

/** A zip of `[name, bytes]` entries, dated 1 January 1980. */
export function zip(entries) {
  const DATE = 0x21;
  const UTF8 = 0x800;
  const bodies = [];
  const listing = [];
  let offset = 0;
  for (const [name, bytes] of entries) {
    const path = Buffer.from(name, "utf8");
    const packed = deflateRawSync(bytes, { level: 9 });
    const fields = Buffer.alloc(26);
    fields.writeUInt16LE(20, 0);
    fields.writeUInt16LE(UTF8, 2);
    fields.writeUInt16LE(8, 4);
    fields.writeUInt16LE(DATE, 8);
    fields.writeUInt32LE(crc32(bytes), 10);
    fields.writeUInt32LE(packed.length, 14);
    fields.writeUInt32LE(bytes.length, 18);
    fields.writeUInt16LE(path.length, 22);
    bodies.push(Buffer.from("PK\x03\x04", "latin1"), fields, path, packed);
    const rest = Buffer.alloc(14);
    // Ordinary files, readable by everyone, as Unix marks them.
    rest.writeUInt32LE((0o100644 << 16) >>> 0, 6);
    rest.writeUInt32LE(offset, 10);
    listing.push(Buffer.from("PK\x01\x02\x14\x03", "latin1"), fields, rest, path);
    offset += 4 + fields.length + path.length + packed.length;
  }
  const directory = Buffer.concat(listing);
  const end = Buffer.alloc(18);
  end.writeUInt16LE(entries.length, 4);
  end.writeUInt16LE(entries.length, 6);
  end.writeUInt32LE(directory.length, 8);
  end.writeUInt32LE(offset, 12);
  return Buffer.concat([...bodies, directory, Buffer.from("PK\x05\x06", "latin1"), end]);
}

/** The extension as built in `dist/`, as the bytes of a `.vsix`. */
export async function vsix() {
  const manifest = JSON.parse(await readFile(`${root}package.json`, "utf8"));
  const wrong = problems(manifest);
  if (wrong.length) throw new Error(`package.json: ${wrong.join("; ")}`);
  // What only building needs stays out.
  const { devDependencies: _, scripts: __, private: ___, ...shipped } = manifest;
  const entries = [["extension.vsixmanifest", Buffer.from(manifestXml(manifest))]];
  const contents = await Promise.all(
    files.map(async (file) => [
      `extension/${file}`,
      file === "package.json" ? Buffer.from(`${JSON.stringify(shipped, null, 2)}\n`) : await readFile(root + file),
    ]),
  );
  const names = ["extension.vsixmanifest", ...contents.map(([name]) => name)];
  entries.push(["[Content_Types].xml", Buffer.from(typesXml(names))], ...contents);
  return { manifest, bytes: zip(entries) };
}
