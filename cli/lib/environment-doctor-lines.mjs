import { appRootDependency, requireClosedHome } from "./app-control-location.mjs";
import { providerLifecycleExtensionLines } from "./provider-lifecycle-extensions.mjs";
import { windowsCliPathProblem } from "./windows-cli-path.mjs";

/** `dure doctor`: what `readDependencies` finds. That reads the Dure home, so
 * of one that others can change this is all there is to say. */
export async function reportEnvironment(readDependencies, { json }, channel) {
  let refused;
  try {
    requireClosedHome();
  } catch {
    refused = [appRootDependency()];
  }
  const report = { schemaVersion: 1, cli: { path: process.argv[1] ?? null }, dependencies: refused ?? await readDependencies() };
  if (!refused) report.dependencies.push(...windowsCliPathProblem({ channel }));
  const lines = json ? [JSON.stringify(report, null, 2)] : environmentDoctorLines(report);
  for (const line of lines) process.stdout.write(`${line}\n`);
}

/** `dure doctor`'s text report: one line per dependency with its mark, and
 * the details a person acts on below it. */
export function environmentDoctorLines(report) {
  const lines = [];
  for (const dep of report.dependencies) {
    const mark = dep.ok
      ? "\x1b[32m✓\x1b[0m"
      : dep.state === "unknown"
        ? "\x1b[33m?\x1b[0m"
        : "\x1b[31m✗\x1b[0m";
    const installed = dep.ok && dep.id === "orchestration-integration" ? " installed" : "";
    lines.push(`${mark} ${dep.label}` + (dep.ok ? installed : ` — ${dep.fixCommand ?? dep.guidance}`));
    // What the headline leaves out: why, when it names the fix, or what is still to come.
    if (dep.id === "claude-chat-runtime" && dep.state !== "current" && (dep.ok || dep.fixCommand)) {
      lines.push(`    ${dep.guidance}`);
    }
    if (!dep.ok && dep.id === "terminal-launch-integration") {
      for (const detail of dep.details) {
        if (detail.status !== "current") {
          lines.push(
            `    ${detail.provider} — ${detail.requirement}` +
              `${detail.reason === null ? "" : `: ${detail.reason}`}` +
              `${dep.document === null ? "" : ` (${dep.document})`}`,
          );
        }
      }
    }
    if (dep.id === "orchestration-integration") {
      for (const detail of dep.details) {
        for (const notice of detail.notices) lines.push(`    ${detail.provider} ${detail.version} — ${notice}`);
        if (detail.hookTrust?.state === "not_verified") {
          const { accounts, accountListAvailable, command } = detail.hookTrust;
          const homes = accounts.length === 1 ? "1 home" : `${accounts.length} homes`;
          lines.push(
            `    ${detail.provider} — hook trust not verified for ${homes} (${accounts.join(", ")}). ` +
              (accountListAvailable ? "" : "Account list unavailable. ") +
              `Run once${accounts.length === 1 ? "" : " per account"} and review hooks in Codex — ${command}`,
          );
        }
      }
    }
    if (!dep.ok && (dep.id === "backend-releases" || dep.id === "backend-loops")) {
      for (const detail of dep.details) {
        if (detail.summary) lines.push(`    ${detail.summary}`);
      }
    }
    if (dep.id === "provider-lifecycle-extensions") lines.push(...providerLifecycleExtensionLines(dep));
    if (!dep.ok && dep.id === "dure-skills") {
      for (const detail of dep.details) {
        if (detail.state !== "current") lines.push(`    ${detail.provider}/${detail.name} — ${detail.state}`);
      }
    }
  }
  return lines;
}
