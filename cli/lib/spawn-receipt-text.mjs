// A spawn receipt as text: whole for `dure spawn`, whose next step takes its
// operation ID and plan token, and with short IDs for `dure run`.
import { cloudStartRefused } from "./cloud-steps.mjs";
import { normalizedLaunch } from "./agent-spawn-query.mjs";
import { previewTimeoutText } from "./agent-spawn-preview.mjs";
import { shortIds } from "./short-id.mjs";
import { spawnUnavailableText } from "./spawn-credential-refusal.mjs";
import { reportReceiptPermission } from "./spawn-permission.mjs";
import { startWaitLines } from "./start-wait.mjs";

/** What a Run asked for: its account, effective approval mode and origin,
 * the Session or Agent that started it, and how it takes dure send, each ID
 * as `show` gives it. */
function receiptRequestLines(request, permission, show) {
  return [
    `account\t${request.executionProfile?.kind === "credential_reference" ? request.executionProfile.reference_id : "provider_default"}`,
    ...(permission
      ? [
          permission.origin
            ? `permission\t${permission.mode} (${permission.origin})`
            : `permission\t${permission.mode}`,
        ]
      : []),
    ...(request.parent ? [`parent\t${show(request.parent.sessionId)}`] : []),
    ...(request.parentAgent ? [`parent_agent\t${show(request.parentAgent.agentId)}`] : []),
    ...(request.sendDelivery ? [`send_delivery\t${request.sendDelivery}`] : []),
  ];
}

/** A Run that stopped short says why: the gate the provider is stopped at
 * and the failure the stage recorded, so nobody has to read the JSON. */
function receiptOutcomeLines(receipt, run) {
  // Run gives the refusal with its next steps, after the receipt.
  const detail = receipt.recovery.error_code === "cloud_start_refused"
    ? run ? undefined : cloudStartRefused(receipt.recovery.error_detail)
    : receipt.recovery.error_detail;
  const startupGate = receipt.completed.find((stage) => stage.stage === "runtime_launch")
    ?.evidence.startup_gate;
  return [
    ...(startupGate ? [`startup_gate\t${startupGate.kind}`] : []),
    ...(receipt.recovery.stage ? [`stage\t${receipt.recovery.stage}`] : []),
    ...(receipt.recovery.error_code ? [`error\t${receipt.recovery.error_code}`] : []),
    ...(detail ? [`detail\t${detail}`] : []),
    ...(receipt.terminalCode ? [`terminal\t${receipt.terminalCode}`] : []),
  ];
}

/** A receipt as `dure spawn` prints it, whole IDs and plan token included,
 * which its next step takes, or each Session and Agent ID as `show` gives it.
 * The operation stays whole, as --operation-id takes it. */
export function formatAgentSpawnQuery(report, show = (id) => id, run = false) {
  if (report.kind === "dure.agent_spawn.error") {
    return previewTimeoutText(report.error) ?? spawnUnavailableText(report.error);
  }
  if (!report.found) return "Agent spawn receipt not found.";
  const receipt = report.receipt;
  const launch = normalizedLaunch(receipt.plan);
  return [
    `operation\t${receipt.operationId}`,
    `plan\t${receipt.plan.planToken}`,
    `state\t${receipt.state}`,
    `agent\t${receipt.plan.request.agentName}`,
    ...receiptRequestLines(receipt.plan.request, reportReceiptPermission(report), show),
    launch?.interactionProfile === "native_cli" ? `session\t${show(launch.sessionId)}` : "interaction\tstructured_protocol",
    ...receiptOutcomeLines(receipt, run),
    ...startWaitLines(report.startWait, report.source?.profileId),
  ].join("\n");
}

/** A receipt as `dure run` prints it: the same lines, each Session and Agent
 * ID short (short-id.mjs), which every command that takes one accepts. */
export function formatRunReceipt(report) {
  if (report.kind === "dure.agent_spawn.error" || !report.found) return formatAgentSpawnQuery(report);
  const { plan } = report.receipt;
  const launch = normalizedLaunch(plan);
  return formatAgentSpawnQuery(report, shortIds([launch?.sessionId, plan.request.parent?.sessionId,
    plan.request.parentAgent?.agentId].filter((id) => id !== undefined)), true);
}
