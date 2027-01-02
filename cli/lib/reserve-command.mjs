import { backendRequestErrorReport } from "./backend-request-failure.mjs";
import { backendUpdateAdvice } from "./backend-release-record.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import {
  formatBlackoutSchedule,
  formatHolderLabel,
  formatReservationList,
  formatReservationReceipt,
} from "./reserve-format.mjs";
import { RESERVE_HELP, parseReserveCommand } from "./reserve-parse.mjs";

export const RESERVATION_CAPABILITY = "resource_reservation.v1";
export const RESERVATION_BLOCKED_EXIT_CODE = 3;

const REASON_MESSAGES = Object.freeze({
  owner_required:
    "Only the local owner (outside an agent session) can change standing blackouts or resource precedence.",
  local_host_required:
    "Creating or releasing reservations and configuring blackouts or precedence must run locally on the backend host (use --check or dure reservations over SSH).",
  caller_verification_required:
    "Could not verify the local calling process for this reservation; run directly on the host without a persistent connection.",
  owner_or_holder_required:
    "Only the local owner or the reservation holder can release this reservation.",
  holder_or_all_required:
    "As the owner, pass --holder NAME, --all, or a reservation ID to release.",
});

function errorText(report, action, profile) {
  const { code, remoteCode, reasonCode, message, capability } = report.error;
  if (
    code === "backend_transport_capability_missing" ||
    code === "backend_transport_profile_capability_missing"
  ) {
    return `This backend does not support resource reservations (${capability ?? RESERVATION_CAPABILITY}). ${backendUpdateAdvice(profile)}.`;
  }
  if (reasonCode && Object.hasOwn(REASON_MESSAGES, reasonCode)) {
    return `Could not ${action}: ${REASON_MESSAGES[reasonCode]}`;
  }
  return `Could not ${action}: ${message} (${remoteCode ?? code}).`;
}

function buildBackendCall(parsed, environment) {
  const sessionId = environment.HMUX_SESSION_ID?.trim() || null;
  const caller = callerClaim(environment);

  if (parsed.action === "reserve" || parsed.action === "check") {
    const holder = parsed.holder ?? caller?.agentId ?? sessionId;
    if (!holder) {
      return { error: "Name the holder (--holder NAME); outside a Dure session there is no default." };
    }
    return {
      operation: "resource_reservation.reserve",
      actionLabel: parsed.action === "check" ? "check availability" : "reserve the resource",
      body: {
        schemaVersion: 1,
        resource: parsed.resource,
        holder,
        ...(caller ? { caller } : {}),
        ...(parsed.startsAtMs !== undefined ? { startsAtMs: parsed.startsAtMs } : {}),
        ...(parsed.endsAtMs !== undefined ? { endsAtMs: parsed.endsAtMs } : {}),
        ...(parsed.durationMs !== undefined ? { durationMs: parsed.durationMs } : {}),
        dryRun: parsed.action === "check",
        preempt: parsed.preempt,
        ...(parsed.note !== undefined ? { note: parsed.note } : {}),
      },
    };
  }
  if (parsed.action === "release") {
    return {
      operation: "resource_reservation.release",
      actionLabel: "release the reservation",
      body: {
        schemaVersion: 1,
        ...(parsed.reservationId !== undefined ? { reservationId: parsed.reservationId } : {}),
        ...(parsed.resource !== undefined ? { resource: parsed.resource } : {}),
        ...(parsed.holder !== undefined ? { holder: parsed.holder } : {}),
        ...(parsed.all ? { all: true } : {}),
        ...(caller ? { caller } : {}),
      },
    };
  }
  if (parsed.action === "list") {
    return {
      operation: "resource_reservation.list",
      actionLabel: "list reservations",
      body: {
        schemaVersion: 1,
        ...(parsed.resource !== undefined ? { resource: parsed.resource } : {}),
      },
    };
  }
  if (parsed.action === "blackout_put") {
    return {
      operation: "resource_reservation.blackout_put",
      actionLabel: "save the blackout window",
      body: {
        schemaVersion: 1,
        ...(parsed.blackoutId !== undefined ? { blackoutId: parsed.blackoutId } : {}),
        resource: parsed.resource,
        daysOfWeek: parsed.daysOfWeek,
        startMinuteUtc: parsed.startMinuteUtc,
        endMinuteUtc: parsed.endMinuteUtc,
        ...(parsed.overrideMinPrecedence !== undefined
          ? { overrideMinPrecedence: parsed.overrideMinPrecedence }
          : {}),
        ...(parsed.label !== undefined ? { label: parsed.label } : {}),
        ...(caller ? { caller } : {}),
      },
    };
  }
  if (parsed.action === "blackout_remove") {
    return {
      operation: "resource_reservation.blackout_remove",
      actionLabel: "remove the blackout window",
      body: {
        schemaVersion: 1,
        blackoutId: parsed.blackoutId,
        ...(caller ? { caller } : {}),
      },
    };
  }
  if (parsed.action === "precedence_set") {
    return {
      operation: "resource_reservation.precedence_set",
      actionLabel: "set resource precedence",
      body: {
        schemaVersion: 1,
        resource: parsed.resource,
        holder: parsed.holder,
        precedence: parsed.precedence,
        ...(parsed.note !== undefined ? { note: parsed.note } : {}),
        ...(caller ? { caller } : {}),
      },
    };
  }
  return {
    operation: "resource_reservation.precedence_remove",
    actionLabel: "remove resource precedence",
    body: {
      schemaVersion: 1,
      resource: parsed.resource,
      holder: parsed.holder,
      ...(caller ? { caller } : {}),
    },
  };
}

function formatSuccessOutput(parsed, result, nowMs) {
  if (parsed.action === "reserve" || parsed.action === "check") {
    return formatReservationReceipt(result, nowMs);
  }
  if (parsed.action === "list") {
    return formatReservationList(result, parsed.section);
  }
  if (parsed.action === "release") {
    const released = result.released ?? [];
    if (released.length === 0) {
      return "No matching active reservation was found. Nothing was released.";
    }
    return released
      .map(
        (rec) =>
          `Released ${rec.resource} held by ${formatHolderLabel(rec.holder, rec.agentId)} [${rec.reservationId}].`,
      )
      .join("\n");
  }
  if (parsed.action === "blackout_put") {
    const blk = result.blackout;
    const label = blk.label ? ` (${blk.label})` : "";
    return `Saved blackout for ${blk.resource}: ${formatBlackoutSchedule(blk)}${label} [${blk.blackoutId}].`;
  }
  if (parsed.action === "blackout_remove") {
    return result.removed
      ? `Removed blackout ${result.removed.blackoutId} on ${result.removed.resource}.`
      : `No blackout ${parsed.blackoutId} was found.`;
  }
  if (parsed.action === "precedence_set") {
    const rule = result.rule;
    return `Set precedence for ${rule.holder} on ${rule.resource} to ${rule.precedence}.`;
  }
  return result.removed
    ? `Removed precedence rule for ${result.removed.holder} on ${result.removed.resource} (now defaults to 0).`
    : `No precedence rule for ${parsed.holder} on ${parsed.resource} was found.`;
}

/** Runs `dure reserve` or `dure reservations` and returns the exit status. */
export async function runReserveCommand(
  command,
  args,
  {
    resolveBackend,
    requestBackend = performBackendProfileRequest,
    environment = process.env,
    now = Date.now,
    output = (text) => process.stdout.write(`${text}\n`),
    errorOutput = (text) => process.stderr.write(`${text}\n`),
  },
) {
  const parsed = parseReserveCommand(command, args);
  if (parsed.action === "help") {
    output(RESERVE_HELP);
    return 0;
  }

  const call = buildBackendCall(parsed, environment);
  if (call.error) {
    errorOutput(call.error);
    return 2;
  }

  let backend;
  try {
    backend = await resolveBackend(
      {
        backend: parsed.backend,
        backendSpecified: parsed.backend !== undefined,
      },
      { takesChanges: parsed.action !== "list" },
    );
    if (backend.error) throw backend.error;
    const { result } = await requestBackend(
      backend.profile,
      {
        operation: call.operation,
        body: call.body,
        requiredCapabilities: [RESERVATION_CAPABILITY],
      },
      backend.transportOptions,
    );

    const nowMs = now();
    if (parsed.json) output(JSON.stringify(result));
    else output(formatSuccessOutput(parsed, result, nowMs));

    if (parsed.action === "reserve" || parsed.action === "check") {
      return result.allowed ? 0 : RESERVATION_BLOCKED_EXIT_CODE;
    }
    return 0;
  } catch (error) {
    const report = backendRequestErrorReport(error, backend?.profile);
    if (parsed.json) output(JSON.stringify(report));
    else errorOutput(errorText(report, call.actionLabel, backend?.profile));
    return 2;
  }
}
