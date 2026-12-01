// Reads one GitHub REST route as JSON through the authenticated `gh` CLI, as
// workflow steps do with GH_TOKEN set to the job's token.
import { execFileSync } from "node:child_process";

export function gitHubApi(route) {
  return JSON.parse(
    execFileSync("gh", ["api", route], {
      encoding: "utf8",
      maxBuffer: 32 * 1024 * 1024,
      stdio: ["ignore", "pipe", "pipe"],
    }),
  );
}
