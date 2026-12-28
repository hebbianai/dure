import { agentNameKey } from "./client-registry.mjs";
import { liveAgentNames } from "./live-agent-names.mjs";
import { collectSessionQuery, DEFAULT_SESSION_QUERY_DEADLINE_MS } from "./session-query.mjs";
import { withAgentNames } from "./session-query-collector.mjs";

/** Only the first page that arrives during launch can contribute a note.
 * Never hold a receipt open for the read, even on an unreachable backend. */
export async function withLaunchNamesakes(options, launch) {
  const { explicitName, registry, backend, requestBackend, deadlineMs } = options;
  if (!explicitName || !backend?.profile?.expected?.capabilities?.includes("sessions.list")) return launch(options);
  const controller = new AbortController();
  let listing;
  void withAgentNames(collectSessionQuery)({ action: "list", backend, registry, requestBackend, signal: controller.signal,
    deadlineMs: Math.min(deadlineMs ?? DEFAULT_SESSION_QUERY_DEADLINE_MS, DEFAULT_SESSION_QUERY_DEADLINE_MS),
  }).then((report) => { listing = report; }, () => {});
  try {
    const result = await launch(options);
    const id = result.report.receipt?.plan.agentId;
    if (id && listing?.kind === "dure.sessions.list") {
      const match = liveAgentNames(listing, id).find((group) => agentNameKey(group.name) === agentNameKey(explicitName));
      if (match) return { ...result, report: { ...result.report, namesakes: match } };
    }
    return result;
  } finally {
    controller.abort();
  }
}
