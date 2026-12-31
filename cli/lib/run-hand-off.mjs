// A handoff keeps the normal Run's parent, admission checks, receipt and
// recovery. Only the backend can decide which effect a retry must follow.
import { NOTICES_CAPABILITY } from "./agent-manager-choice.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { inspectRepository, requestClaim } from "./claim-command.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { issueOwners } from "./handoff.mjs";
import { resolveRunAgent } from "./run-agent-selection.mjs";
import { runPromptRefusal } from "./run-prompt.mjs";

const operation = "agent_runtime.hand_off.v1";

function refuse(message) {
  throw Object.assign(new Error(message), { code: "agent_spawn_request_invalid" });
}

async function owner(scope, issue, path) {
  if (!issue) return {};
  const checkout = inspectRepository(path);
  if (!checkout) refuse("--issue needs the checkout of the work you are handing off.");
  const { repository } = checkout;
  const { claims, complete } = await requestClaim(scope, "work_claim.list", { schemaVersion: 1, repository });
  if (!complete) refuse("Could not read all the claims. Check dure claims before handing this work off.");
  const owners = await issueOwners(scope, claims.filter(({ claim }) => claim.repository === repository), issue);
  if (!owners.length) return {};
  return owners.length === 1 && owners[0].idle ? { reuse: owners[0].agentId } : { claimed: true };
}

export async function planHandOff({ opts, backend, registry, caller, brief, retryKey, projectPath,
  requestBackend = performBackendProfileRequest, environment = process.env, chooseOwner = owner, collect }) {
  if (backend?.error) throw backend.error; // it hid the caller too, so name the real reason
  if (!caller || backend?.profile?.transport?.kind !== "local") refuse("Hand work off from an agent on its own backend.");
  if (!backend.profile.expected?.capabilities?.includes(operation)) refuse("Update this backend to hand work off with dure run.");
  if (!brief.trim() || runPromptRefusal(brief)) refuse("Give one task in at most 16 KiB.");
  const scope = { backend, registry, environment, requestBackend, caller, collect };
  const requiredCapabilities = [operation];
  const workers = [];
  if (opts.workers) {
    if (!backend.profile.expected.capabilities.includes(NOTICES_CAPABILITY)) refuse("Update this backend to hand off workers.");
    requiredCapabilities.push(NOTICES_CAPABILITY);
    for (const selector of opts.workers) {
      const found = await resolveRunAgent({ ...scope, selector, strict: true,
        retry: (id) => ["run", "--hand-off", "--prompt-file", "brief.md", "--with", id] });
      if (found.error) refuse(found.error.message);
      workers.push((found.run ?? found.agent).agentId);
    }
  }
  const reporters = [];
  for (const selector of opts.reporters ?? []) {
    const found = await resolveRunAgent({ ...scope, selector, strict: true,
      retry: (id) => ["run", "--hand-off", "--reporter", id, "--prompt-file", "brief.md"] });
    if (found.error) refuse(found.error.message);
    reporters.push((found.run ?? found.agent).agentId);
  }
  const route = await chooseOwner(scope, opts.issue, projectPath);
  const request = async (finish) => {
    const { result } = await requestBackend(backend.profile, {
      operation, requiredCapabilities,
      body: { schemaVersion: 1, caller, brief, retryKey, reporters, ...(workers.length ? { workers } : {}), issue: opts.issue, ...route, finish },
    }, backend.transportOptions);
    if (!result || typeof result.state !== "string") refuse("Check dure runs list before trying again. The handoff answer was unreadable.");
    if (result.state === "start") {
      if (finish || route.claimed || route.reuse || !isDureDomainIdV1(result.key)) refuse("Check dure runs list before trying again. No new agent was started.");
      return { key: result.key, reporters, ...(workers.length ? { workers } : {}), finish: () => request(result.key) };
    }
    return { result, ...describe(result) };
  };
  return request();
}

function describe({ state, agentId, name, pending, replay, workers, failedWorkers, leadsNotTold }) {
  if (state === "handed" && isDureDomainIdV1(agentId) && typeof name === "string") {
    const left = pending ? ` Delivery of the new reporting address is unconfirmed for ${pending}. Check before sending again.` : "";
    const count = workers ? ` with ${workers} worker${workers === 1 ? "" : "s"}` : "";
    const quiet = leadsNotTold?.length ? ` ${leadsNotTold.join(", ")}: --notify none. The new parent won't hear from them.` : "";
    const retry = failedWorkers?.map((id) =>
      `Could not move ${id}. Retry with ${dureCommandLine(["runs", "parent", id, "--parent", agentId])}`).join("\n");
    return { ok: !retry, message: [`${replay ? "Already handed" : "Handed"} to ${name} (${agentId})${count}.${left}${quiet}`, retry].filter(Boolean).join("\n") };
  }
  const message = {
    already: `No new agent started. This episode's work went to ${name}. Write to it with dure send ${agentId} "your message".`,
    pending: "A previous handoff is still unconfirmed. Check dure runs list and repeat the original command.",
    uncertain: `The message may have reached ${agentId}. Check its conversation before sending anything else.`,
    claimed: "Another agent already owns this work. Check dure claims before starting anyone.",
    unrelated: `${agentId} must report directly to you. Check dure ls.`,
    permissions: `${agentId} has wider permissions. Keep the work or ask the person.`,
    plan: "A planning agent cannot start an agent with wider permissions. Keep planning here.",
    unavailable: "The agent has no current runtime. Check dure ls.",
  }[state] ?? "Could not confirm the handoff. Check dure runs list before trying again.";
  return { ok: false, message };
}
