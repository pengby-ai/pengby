/** The lines a change touched, for a change that comes as the file before and after it. */

const CONTEXT = 3;
/** The most line pairs compared; a larger change is shown as all old lines, then all new ones. */
const MOST_PAIRS = 1_000_000;

type Line = [sign: " " | "-" | "+", text: string];

function split(text: string): string[] {
  const lines = text.split("\n");
  if (lines.at(-1) === "") lines.pop();
  return lines;
}

/** Old and new lines in order, by their longest common run of lines. */
function compare(before: string[], after: string[]): Line[] {
  const [rows, columns] = [before.length, after.length];
  if (rows * columns > MOST_PAIRS) return [...before.map((text): Line => ["-", text]), ...after.map((text): Line => ["+", text])];
  const width = columns + 1;
  const common = new Uint32Array((rows + 1) * width);
  for (let row = rows - 1; row >= 0; row -= 1)
    for (let column = columns - 1; column >= 0; column -= 1)
      common[row * width + column] =
        before[row] === after[column]
          ? common[(row + 1) * width + column + 1]! + 1
          : Math.max(common[(row + 1) * width + column]!, common[row * width + column + 1]!);
  const lines: Line[] = [];
  let [row, column] = [0, 0];
  while (row < rows || column < columns) {
    if (row < rows && column < columns && before[row] === after[column]) {
      lines.push([" ", before[row]!]);
      row += 1;
      column += 1;
    } else if (row < rows && (column === columns || common[(row + 1) * width + column]! >= common[row * width + column + 1]!)) {
      lines.push(["-", before[row]!]);
      row += 1;
    } else {
      lines.push(["+", after[column]!]);
      column += 1;
    }
  }
  return lines;
}

/** A unified diff's hunks, without its file names: `@@ -1,3 +1,4 @@` and the lines around each change. */
export function unified(before: string, after: string): string[] {
  const [old, now] = [split(before), split(after)];
  let start = 0;
  while (start < old.length && start < now.length && old[start] === now[start]) start += 1;
  let end = 0;
  while (end < old.length - start && end < now.length - start && old.at(-1 - end) === now.at(-1 - end)) end += 1;
  const first = Math.max(0, start - CONTEXT);
  const last = Math.max(0, end - CONTEXT);
  const lines: Line[] = [
    ...old.slice(first, start).map((text): Line => [" ", text]),
    ...compare(old.slice(start, old.length - end), now.slice(start, now.length - end)),
    ...old.slice(old.length - end, old.length - last).map((text): Line => [" ", text]),
  ];
  const hunks: string[] = [];
  let [oldLine, newLine] = [first + 1, first + 1];
  for (let at = 0; at < lines.length; ) {
    const change = lines.findIndex(([sign], index) => index >= at && sign !== " ");
    if (change < 0) break;
    const from = Math.max(at, change - CONTEXT);
    // A hunk goes on over a gap that both sides' context would fill.
    let to = change;
    for (let index = change; index < lines.length && index <= to + 2 * CONTEXT; index += 1) if (lines[index]![0] !== " ") to = index;
    to = Math.min(lines.length, to + CONTEXT + 1);
    // Unchanged lines between the hunks count on both sides.
    oldLine += from - at;
    newLine += from - at;
    const hunk = lines.slice(from, to);
    const [removed, added] = [hunk.filter(([sign]) => sign !== "+").length, hunk.filter(([sign]) => sign !== "-").length];
    hunks.push(
      `@@ -${removed ? oldLine : oldLine - 1},${removed} +${added ? newLine : newLine - 1},${added} @@`,
      ...hunk.map(([sign, text]) => sign + text),
    );
    oldLine += removed;
    newLine += added;
    at = to;
  }
  return hunks;
}
