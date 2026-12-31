import type { ClaudeChat } from "../shared";

/** The chats that hold every word of a search, in their title, project or branch. */
export function matchingChats(chats: ClaudeChat[], query: string) {
  const words = query.toLocaleLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return chats;
  return chats.filter((chat) => {
    const text = [chat.title, chat.folder, chat.branch ?? ""].join("\n").toLocaleLowerCase();
    return words.every((word) => text.includes(word));
  });
}
