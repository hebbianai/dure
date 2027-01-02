function pad2(n) {
  return String(n).padStart(2, "0");
}

function formatUtcMinute(minute) {
  const hours = Math.floor(minute / 60);
  const mins = minute % 60;
  return `${pad2(hours)}:${pad2(mins)}`;
}

export function formatUtcTime(ms, referenceMs = ms, { roundUpSeconds = false } = {}) {
  const effectiveMs = roundUpSeconds ? Math.ceil(ms / 1_000) * 1_000 : ms;
  const date = new Date(effectiveMs);
  const ref = new Date(referenceMs);
  const sec = date.getUTCSeconds();
  const base = `${pad2(date.getUTCHours())}:${pad2(date.getUTCMinutes())}`;
  const time = sec === 0 ? base : `${base}:${pad2(sec)}`;
  const sameDay =
    date.getUTCFullYear() === ref.getUTCFullYear() &&
    date.getUTCMonth() === ref.getUTCMonth() &&
    date.getUTCDate() === ref.getUTCDate();
  if (sameDay) return `${time} UTC`;
  const day = `${date.getUTCFullYear()}-${pad2(date.getUTCMonth() + 1)}-${pad2(date.getUTCDate())}`;
  return `${day} ${time} UTC`;
}

function formatDurationShort(ms) {
  const seconds = Math.max(0, Math.round(ms / 1_000));
  if (seconds < 60) return `${seconds} sec`;
  const minutes = Math.floor(seconds / 60);
  const remSec = seconds % 60;
  if (minutes < 60) return remSec === 0 ? `${minutes} min` : `${minutes} min ${remSec} sec`;
  const hours = Math.floor(minutes / 60);
  const remMin = minutes % 60;
  if (hours < 24) return remMin === 0 ? `${hours} hr` : `${hours} hr ${remMin} min`;
  const days = Math.floor(hours / 24);
  const remHr = hours % 24;
  return remHr === 0 ? `${days} d` : `${days} d ${remHr} hr`;
}

export function formatBlackoutSchedule(blackout) {
  const days = !blackout.daysOfWeek || blackout.daysOfWeek.length === 0
    ? "daily"
    : blackout.daysOfWeek.join(",");
  const range = `${formatUtcMinute(blackout.startMinuteUtc)}-${formatUtcMinute(blackout.endMinuteUtc)} UTC`;
  const override = blackout.overrideMinPrecedence === undefined || blackout.overrideMinPrecedence === null
    ? ""
    : ` (override >= ${blackout.overrideMinPrecedence})`;
  return `${days} ${range}${override}`;
}

export function formatHolderLabel(holder, agentId) {
  return agentId && agentId !== holder ? `${holder} (${agentId})` : holder;
}

export function formatReservationReceipt(receipt, nowMs = Date.now()) {
  const duration = formatDurationShort(receipt.window.endsAtMs - receipt.window.startsAtMs);
  const endLabel = formatUtcTime(receipt.window.endsAtMs, nowMs);
  const startLabel = formatUtcTime(receipt.window.startsAtMs, nowMs);
  const lines = [];

  if (receipt.allowed) {
    if (receipt.recorded && receipt.reservation) {
      const holderLabel = formatHolderLabel(receipt.holder, receipt.reservation.agentId);
      lines.push(
        `Reserved ${receipt.resource} for ${holderLabel} until ${endLabel} (${duration}, precedence ${receipt.precedence}) [${receipt.reservation.reservationId}].`,
      );
    } else {
      lines.push(
        `Available: ${receipt.resource} is free for ${receipt.holder} for ${duration} (${startLabel} to ${endLabel}, precedence ${receipt.precedence}).`,
      );
    }
    for (const displaced of receipt.preempted ?? []) {
      const displacedLabel = formatHolderLabel(displaced.holder, displaced.agentId);
      lines.push(
        `  ${receipt.recorded ? "Preempted" : "Would preempt"} ${displacedLabel} (until ${formatUtcTime(displaced.endsAtMs, nowMs)}, precedence ${displaced.precedence}) [${displaced.reservationId}].`,
      );
    }
    for (const prior of receipt.replaced ?? []) {
      if (prior.startsAtMs < receipt.window.startsAtMs || prior.endsAtMs > receipt.window.endsAtMs) {
        lines.push(
          `  ${receipt.recorded ? "Replaced" : "Would replace"} your earlier window (${formatUtcTime(prior.startsAtMs, nowMs)} to ${formatUtcTime(prior.endsAtMs, nowMs)}) [${prior.reservationId}]; time outside the new window is no longer reserved.`,
        );
      }
    }
    return lines.join("\n");
  }

  lines.push(
    `Blocked: ${receipt.resource} is unavailable for ${duration} (${startLabel} to ${endLabel}).`,
  );
  for (const conflict of receipt.conflicts ?? []) {
    const note = conflict.note ? ` — ${conflict.note}` : "";
    const conflictLabel = formatHolderLabel(conflict.holder, conflict.agentId);
    lines.push(
      `  Held by ${conflictLabel} until ${formatUtcTime(conflict.endsAtMs, nowMs)} (precedence ${conflict.precedence}) [${conflict.reservationId}]${note}`,
    );
  }
  for (const hit of receipt.blackouts ?? []) {
    const label = hit.blackout.label ? ` (${hit.blackout.label})` : "";
    lines.push(
      `  Blackout: ${formatBlackoutSchedule(hit.blackout)}${label} — blocks ${formatUtcTime(hit.startsAtMs, nowMs)} to ${formatUtcTime(hit.endsAtMs, nowMs)} [${hit.blackout.blackoutId}]`,
    );
  }
  if (Number.isFinite(receipt.nextAvailableAtMs)) {
    const nextLabel = formatUtcTime(receipt.nextAvailableAtMs, nowMs, { roundUpSeconds: true });
    lines.push(`  Next ${duration} window available at ${nextLabel}.`);
  } else {
    lines.push("  No clear window within the bookable horizon.");
  }
  return lines.join("\n");
}

export function formatReservationList(listed, section = "all") {
  const nowMs = listed.nowMs ?? Date.now();
  const lines = [];
  const showAll = section === "all";

  if (showAll) {
    if (listed.reservations.length === 0) {
      lines.push("No active or upcoming reservations.");
    } else {
      lines.push("Reservations:");
      for (const rec of listed.reservations) {
        const active = rec.startsAtMs <= nowMs;
        const timing = active
          ? `until ${formatUtcTime(rec.endsAtMs, nowMs)} (${formatDurationShort(rec.endsAtMs - nowMs)} left)`
          : `${formatUtcTime(rec.startsAtMs, nowMs)} to ${formatUtcTime(rec.endsAtMs, nowMs)}`;
        const note = rec.note ? ` — ${rec.note}` : "";
        const holderLabel = formatHolderLabel(rec.holder, rec.agentId);
        lines.push(
          `  ${rec.resource}: ${holderLabel} (precedence ${rec.precedence}) ${timing} [${rec.reservationId}]${note}`,
        );
      }
      if (!listed.reservationsComplete) lines.push("  More reservations exist; filter by resource.");
    }
  }

  if (showAll || section === "blackouts") {
    if (listed.blackouts.length === 0) {
      if (section === "blackouts") lines.push("No standing blackout windows.");
    } else {
      if (lines.length > 0) lines.push("");
      lines.push("Blackouts:");
      for (const blk of listed.blackouts) {
        const label = blk.label ? ` — ${blk.label}` : "";
        lines.push(
          `  ${blk.resource}: ${formatBlackoutSchedule(blk)} [${blk.blackoutId}]${label}`,
        );
      }
      if (!listed.blackoutsComplete) lines.push("  More blackouts exist; filter by resource.");
    }
  }

  if (showAll || section === "precedence") {
    if (listed.precedenceRules.length === 0) {
      if (section === "precedence") lines.push("No custom precedence rules (default is 0).");
    } else {
      if (lines.length > 0) lines.push("");
      lines.push("Precedence:");
      for (const rule of listed.precedenceRules) {
        const note = rule.note ? ` — ${rule.note}` : "";
        lines.push(`  ${rule.resource}  ${rule.holder}  ${rule.precedence}${note}`);
      }
      if (!listed.precedenceComplete) lines.push("  More precedence rules exist; filter by resource.");
    }
  }

  return lines.join("\n");
}
