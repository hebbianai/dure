// A spawn receipt as text: whole for `dure spawn`, whose next step takes its
// operation ID and plan token, and with short IDs for `dure run`.
import { normalizedLaunch } from "./agent-spawn-query.mjs";
import { shortIds } from "./short-id.mjs";
import { spawnUnavailableText } from "./spawn-credential-refusal.mjs";

/** What a Run asked for: its account, the Session or Agent that started it
 * and how it takes dure send, each ID as `show` gives it. */
function receiptRequestLines(request, show) {
  return [
    `account\t${request.executionProfile?.kind === "credential_reference" ? request.executionProfile.reference_id : "provider_default"}`,
    ...(request.parent ? [`parent\t${show(request.parent.sessionId)}`] : []),
    ...(request.parentAgent ? [`parent_agent\t${show(request.parentAgent.agentId)}`] : []),
    ...(request.sendDelivery ? [`send_delivery\t${request.sendDelivery}`] : []),
  ];
}

/** A Run that stopped short says why: the gate the provider is stopped at
 * and the failure the stage recorded, so nobody has to read the JSON. */
function receiptOutcomeLines(receipt) {
  const startupGate = receipt.completed.find((stage) => stage.stage === "runtime_launch")
    ?.evidence.startup_gate;
  return [
    ...(startupGate ? [`startup_gate\t${startupGate.kind}`] : []),
    ...(receipt.recovery.stage ? [`stage\t${receipt.recovery.stage}`] : []),
    ...(receipt.recovery.error_code ? [`error\t${receipt.recovery.error_code}`] : []),
    ...(receipt.recovery.error_detail ? [`detail\t${receipt.recovery.error_detail}`] : []),
    ...(receipt.terminalCode ? [`terminal\t${receipt.terminalCode}`] : []),
  ];
}

/** A receipt as `dure spawn` prints it, whole IDs and plan token included,
 * which its next step takes, or each ID as `show` gives it. */
export function formatAgentSpawnQuery(report, show = (id) => id) {
  if (report.kind === "dure.agent_spawn.error") return spawnUnavailableText(report.error);
  if (!report.found) return "Agent spawn receipt not found.";
  const receipt = report.receipt;
  const launch = normalizedLaunch(receipt.plan);
  return [
    `operation\t${show(receipt.operationId)}`,
    `plan\t${receipt.plan.planToken}`,
    `state\t${receipt.state}`,
    `agent\t${receipt.plan.request.agentName}`,
    ...receiptRequestLines(receipt.plan.request, show),
    launch?.interactionProfile === "native_cli" ? `session\t${show(launch.sessionId)}` : "interaction\tstructured_protocol",
    ...receiptOutcomeLines(receipt),
  ].join("\n");
}

/** A receipt as `dure run` prints it: the same lines, each ID short
 * (short-id.mjs). The operation selects its Agent in every command that takes
 * one, and the Session goes with its workspace, which has the same random
 * part. */
export function formatRunReceipt(report) {
  if (report.kind === "dure.agent_spawn.error" || !report.found) return formatAgentSpawnQuery(report);
  const { operationId, plan } = report.receipt;
  const launch = normalizedLaunch(plan);
  return formatAgentSpawnQuery(report, shortIds([operationId, launch?.sessionId, plan.request.parent?.sessionId,
    plan.request.parentAgent?.agentId].filter((id) => id !== undefined)));
}
