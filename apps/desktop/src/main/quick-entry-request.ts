import { z } from "zod";
import { readAttachments } from "../attachments";
import { QUICK_ENTRY_TEXTS } from "../quick-entry";

/** What Quick Entry's page may ask of the app, checked before it is done. */
export const quickEntryRequest = z.discriminatedUnion("action", [
  z.object({ action: z.literal("loaded") }),
  z.object({ action: z.literal("ready"), value: z.number().finite().min(0).max(10_000) }),
  z.object({ action: z.literal("resize"), value: z.number().finite().min(0).max(10_000) }),
  z.object({ action: z.literal("dismiss") }),
  z.object({ action: z.literal("openMain") }),
  z.object({
    action: z.literal("submit"),
    value: z
      .object({
        id: z.string().uuid(),
        text: z.string().max(2 * 1024 * 1024),
        project: z.string().max(4000),
        attachments: z.unknown().transform(readAttachments).optional(),
        texts: z
          .array(z.object({ name: z.string().max(4096), text: z.string().min(1).max(1024 * 1024) }).strict())
          .max(QUICK_ENTRY_TEXTS)
          .optional(),
      })
      .strict()
      .refine((message) => !!message.text.trim() || !!message.attachments?.length || !!message.texts?.length),
  }),
  z.object({ action: z.literal("attach") }),
  z.object({
    action: z.literal("voice"),
    value: z.object({
      action: z.enum(["start", "stop", "cancel"]),
      id: z.string().uuid(),
      locale: z.string().max(80).optional(),
    }),
  }),
]);
