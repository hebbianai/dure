import fs from "node:fs";
import path from "node:path";
import { expect, test } from "vitest";
import { LOCAL_PROFILE_ID } from "../cli/lib/local-backend-profile.mjs";

// The app's sidebar names a chat agent's backend by the profile this CLI
// recorded. The backend's phone hub answers for its own profile itself and asks
// the app for any other, so a different id would send a local agent's messages
// the long way round, and lose them while the app is closed (#1246).
test("the phone hub and the CLI know this computer's backend by one profile", () => {
  const host = fs.readFileSync(
    path.resolve(import.meta.dirname, "../crates/dure-app/phone-hub/src/host.rs"),
    "utf8",
  );
  expect(host.match(/^pub const LOCAL_PROFILE: &str = "([^"]+)";$/m)?.[1]).toBe(LOCAL_PROFILE_ID);
});
