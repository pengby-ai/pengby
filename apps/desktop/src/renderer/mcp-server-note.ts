/*
 * The line Settings → MCP servers shows under a server's name: why it
 * failed, or, for one that connected, the tools it left out. The reasons
 * Pengby writes read in the person's language; a server's own words, and
 * the names of its tools, stay as they are.
 */
import { t } from "./i18n";

export type McpServerNote = { text: string; quiet: boolean };

export function mcpServerNote(server: { status: string; detail?: string | null }): McpServerNote | undefined {
  const detail = server.detail?.trim();
  if (!detail) return undefined;
  if (server.status === "failed") return { text: failureReason(detail), quiet: false };
  // A working server says it only when it left tools out.
  const left = /; left out as not valid MCP tools: (.+)$/.exec(detail);
  return left ? { text: t("Left out as not valid MCP tools: {tools}", { tools: left[1] }), quiet: true } : undefined;
}

function failureReason(detail: string): string {
  if (detail === "Its URL is not a web address (http or https) with a host.")
    return t("Its URL is not a web address (http or https) with a host.");
  const one = /^Its URL names an environment variable that is not set: (.+)\.$/.exec(detail);
  if (one) return t("Its URL names an environment variable that is not set: {variable}.", { variable: one[1] });
  const many = /^Its URL names environment variables that are not set: (.+)\.$/.exec(detail);
  if (many) return t("Its URL names environment variables that are not set: {variables}.", { variables: many[1] });
  const program =
    /cannot start (.+): (?:there is no such program|it is not installed, or not in a folder Pengby looks in)\. Pengby starts this server/.exec(detail);
  if (program) return t("Pengby cannot find {program}. The server starts by itself once it is there.", { program: program[1] });
  const folder = /: folder (.+) does not exist \(.+\)\. Pengby starts this server/.exec(detail);
  if (folder) return t("The folder {folder} does not exist. The server starts by itself once it is there.", { folder: folder[1] });
  if (detail === "Transport closed; reconnecting")
    return `${t("The connection closed.")} ${t("Pengby is connecting again.")}`;
  const later = /^(.+)\. Next try in (\d+ (?:s|min))\.$/s.exec(detail);
  if (later) {
    const reason =
      later[1] === "The server is busy and asked Pengby to wait"
        ? t("The server is busy.")
        : later[1] === "Transport closed"
          ? t("The connection closed.")
          : `${later[1]}.`;
    return `${reason} ${t("Pengby tries again in {wait}.", { wait: later[2] })}`;
  }
  return detail;
}
