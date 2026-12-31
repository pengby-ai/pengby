/** The memory agents are told of beside Pengby's own: installed extensions
 * that have one, each switched on by the person for every project. */
export interface ExtensionList {
  entries?: { name?: string | null; source: string; enabled: boolean }[];
  memory?: { providers?: string[] };
}
export interface MemoryProvider {
  name: string;
  on: boolean;
  /** Chosen, but its extension is gone, switched off or has no memory now. */
  missing: boolean;
}

/** `able` are the loaded extensions that have a memory. One a project brings
 * cannot be chosen, so only those of the person's own list count. */
export function memoryProviders(list: ExtensionList | undefined, able: readonly string[]): MemoryProvider[] {
  const chosen = list?.memory?.providers ?? [];
  const mine = new Set((list?.entries ?? []).filter((item) => item.enabled).flatMap((item) => item.name ?? []));
  const usable = able.filter((name) => mine.has(name));
  return [...new Set([...chosen, ...usable])]
    .sort((a, b) => a.localeCompare(b))
    .map((name) => ({ name, on: chosen.includes(name), missing: !usable.includes(name) }));
}
