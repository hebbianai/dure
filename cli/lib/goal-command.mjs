import { missingOptionValue } from "./option-value.mjs";
import { randomUUID } from "node:crypto";
import { backendRequestErrorReport } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import {
  createOrchestrationRequest,
  isOrchestrationResponse,
} from "./contracts/orchestration-envelope.mjs";

const GOAL_HELP = `dure goal — continue an explicit goal in the same conversation (Beta)

  dure goal show AGENT_ID [--backend ID]
  dure goal put AGENT_ID --objective TEXT --status active|paused|complete|failed
                       --expected-revision N [--detail TEXT] [--request-id KEY] [--backend ID]

Use revision 0 for the first goal. Read the current revision before changing it.
Active goals continue after successful segments, also when a tool failed inside
one: the agent assesses its result. A request the person declines pauses the goal.
That pause, like the person's own, lasts until a person resumes the goal or writes
to the agent in the app's chat or from their phone. A change made from an agent's
own shell keeps it paused, and so does a message from dure send, another agent or
Dure itself. Dure tells them apart by route, not identity: any process of the same
user can still act as the person.
Pausing stops future continuation; already admitted work keeps running. Failed
segments are not automatically retried.
Goals go on only in Chat (a structured conversation). In a terminal (native CLI,
such as dure run or a terminal pane), starting a new goal or setting one active
is refused with agent_goal_interaction_profile_unsupported, which retrying
cannot change; an existing goal can still be marked complete or paused here,
and a person can switch the agent back to Chat to continue it.
Results are JSON. Goal changes and conversation messages use the same Dure backend.`;

export function parseGoalCommand(args) {
  const [action, agentId, ...rest] = args;
  if (!action || ["help", "--help", "-h"].includes(action))
    return { action: "help" };
  if (!["show", "put"].includes(action) || !agentId) throw new Error(GOAL_HELP);
  const options = {};
  const allowed =
    action === "show"
      ? ["--backend"]
      : [
          "--backend",
          "--objective",
          "--status",
          "--expected-revision",
          "--detail",
          "--request-id",
        ];
  for (let index = 0; index < rest.length; index += 2) {
    const flag = rest[index];
    if (!allowed.includes(flag) || Object.hasOwn(options, flag)) throw new Error(GOAL_HELP);
    if (rest[index + 1] === undefined) throw new Error(missingOptionValue(flag));
    options[flag] = rest[index + 1];
  }
  const expectedRevision = Number(options["--expected-revision"]);
  if (
    action === "put" &&
    (!options["--objective"] ||
      !["active", "paused", "complete", "failed"].includes(
        options["--status"],
      ) ||
      !/^\d+$/u.test(options["--expected-revision"] ?? "") ||
      !Number.isSafeInteger(expectedRevision))
  )
    throw new Error(GOAL_HELP);
  return {
    action,
    agentId,
    backend: options["--backend"],
    body:
      action === "show"
        ? { schemaVersion: 1, agentId }
        : {
            schemaVersion: 1,
            agentId,
            expectedRevision,
            idempotencyKey: options["--request-id"] ?? `goal-${randomUUID()}`,
            objective: options["--objective"],
            status: options["--status"],
            detail: options["--detail"] ?? null,
          },
  };
}

/** The backend request `command` makes. A goal change from a process that
 * says it runs for an agent (its tool shell, or a Session an agent runs in)
 * goes the route the agents' goal tool takes, so the backend reads it as the
 * agent's: an agent's change doesn't lift a pause a person caused, by their
 * own Pause or by declining. A person's shell outside Dure takes a person's
 * route; a person in a Dure terminal resumes such a goal from the app. */
function goalBackendRequest(command, environment = process.env) {
  const operation =
    command.action === "show" ? "agent_goal.get" : "agent_goal.put";
  if (command.action === "put" && callerClaim(environment)) {
    return {
      operation: "orchestration.invoke",
      body: createOrchestrationRequest({ method: operation, body: command.body }),
      requiredCapabilities: ["orchestration.invoke", "agent_goal.v1"],
    };
  }
  return {
    operation,
    body: command.body,
    requiredCapabilities: ["agent_goal.v1"],
  };
}

/** The goal result a response to `request` carries. */
function goalResult(request, result) {
  if (request.operation !== "orchestration.invoke") return result;
  if (!isOrchestrationResponse(result, request.body.method)) {
    throw new Error("Invalid goal receipt");
  }
  return result.receipt;
}

export async function runGoalCommand(
  args,
  {
    resolveBackend,
    requestBackend = performBackendProfileRequest,
    output = (text) => process.stdout.write(`${text}\n`),
    environment = process.env,
  },
) {
  const command = parseGoalCommand(args);
  if (command.action === "help") {
    output(GOAL_HELP);
    return true;
  }
  try {
    const backend = await resolveBackend({
      backend: command.backend,
      backendSpecified: command.backend !== undefined,
    });
    if (backend.error) throw backend.error;
    const request = goalBackendRequest(command, environment);
    const response = await requestBackend(
      backend.profile,
      request,
      backend.transportOptions,
    );
    output(JSON.stringify(goalResult(request, response.result)));
    return true;
  } catch (error) {
    output(
      JSON.stringify({
        ...backendRequestErrorReport(error),
        ...(command.action === "put"
          ? { requestId: command.body.idempotencyKey }
          : {}),
      }),
    );
    return false;
  }
}
