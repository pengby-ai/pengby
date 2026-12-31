import { NO_ENGINES, NO_RUNNER } from "./no-engines";

/** What every Desktop a spec starts gets, whatever the runner's environment
 * holds: none of the person's engines or local models, no usage statistics, Pengby Cloud on a closed loopback port,
 * schedules written into the test's own folders but never handed to launchd,
 * systemd or Task Scheduler (an isolated data folder does not move those), and
 * the run's own folder for its chats' temp folders (see playwright.config.ts).
 * A spec that talks to a Cloud stand-in sets its own HAARNESS_CLOUD_API_URL. */
export const ISOLATED: Record<string, string> = {
  ...NO_ENGINES,
  ...NO_RUNNER,
  HAARNESS_TELEMETRY: "0",
  HAARNESS_CLOUD_API_URL: "http://127.0.0.1:9",
  HAARNESS_SCHEDULE_SKIP_INSTALL: "1",
  ...(process.env.HAARNESS_TEST_CHAT_TEMP
    ? { HAARNESS_TEST_CHAT_TEMP: process.env.HAARNESS_TEST_CHAT_TEMP }
    : {}),
};

/**
 * The runner's environment without the person's own PENGBY_* and HAARNESS_* settings and
 * the variables named in `drop`, with `ISOLATED` put back: leaving out every
 * HAARNESS_* setting also left out what keeps a test away from Cloud.
 */
export function isolatedEnv(drop: string[] = []): Record<string, string> {
  const env = Object.fromEntries(
    Object.entries(process.env).filter(
      ([key, value]) => value !== undefined && !/^(?:PENGBY|HAARNESS)_/.test(key) && !drop.includes(key),
    ),
  ) as Record<string, string>;
  return Object.assign(env, ISOLATED);
}
