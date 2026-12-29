import { inspectRepository, requestClaim, supportsIssueClaims } from "./claim-command.mjs";
import { issueOwners } from "./handoff.mjs";
import { runReceiptSummary } from "./run-presentation.mjs";

/** Only the planned project can identify the repository. Never resolve a
 * remote path on this computer or fall back to the caller's checkout. */
export async function prepareIssue({ issue, root, backend, requestBackend, registry, deadlineMs, warn, environment = process.env, collect }) {
  if (!root || backend.profile?.transport.kind !== "local") return null;
  const scope = { backend, registry, requestBackend, environment, collect, deadlineMs: Math.min(1000, deadlineMs ?? 1000) };
  try {
    const checkout = inspectRepository(root);
    if (!checkout) return null;
    const { repository } = checkout;
    const list = () => requestClaim(scope, "work_claim.list", { schemaVersion: 1, repository });
    const { claims } = await list();
    const owners = await issueOwners(scope, claims.filter(({ claim }) => claim.repository === repository), issue);
    if (owners.length) {
      const names = owners.map((a) => a.name + (a.idle ? " (idle)" : "")).join(", ");
      warn(`Issue #${issue} already claimed by ${names}. Starting anyway.\n`);
    }
    return async (report, fresh) => {
      const result = { number: issue, owners };
      // A replay must not replace a claim the worker has since changed.
      if (!fresh || !["succeeded", "prompt_delivery_uncertain"].includes(report.receipt?.state)) return result;
      const { sessionId, workspaceId } = runReceiptSummary(report);
      // A Chat receipt lacks the Session that the worker's own claim will use.
      if (!sessionId) return result;
      const claim = { repository, holder: sessionId, issue, paths: [], sessionId, workspaceId };
      try {
        // The worker can make a more specific claim before its launcher gets
        // the receipt. Older backends would also overwrite any other issue.
        const latest = await list();
        const current = latest.claims.filter((entry) => entry.claim.holder === sessionId);
        if (current.some((entry) => entry.claim.issue === issue)) return { ...result, recorded: true };
        if (current.some((entry) => !entry.claim.issue || !supportsIssueClaims(backend))) return { ...result, recorded: false };
        if (!latest.complete) return result;
        const put = await requestClaim(scope, "work_claim.put", { schemaVersion: 1, claim, dryRun: false });
        return { ...result, recorded: put.recorded === true };
      } catch {
        warn(`The agent started. Could not confirm its claim on #${issue}. Check dure claims.\n`);
        return result;
      }
    };
  } catch {
    // An unavailable repository, older backend or failed observation is not
    // grounds to withhold a start.
    return null;
  }
}
