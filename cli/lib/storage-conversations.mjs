// Formatting for the `Agent conversations` block of `dure storage` (#4898).

import { PROVIDERS } from "./contracts/provider-catalog.mjs";

function providerLabel(id) {
  return PROVIDERS[id]?.label ?? id;
}

function englishList(items) {
  if (items.length <= 1) return items[0] ?? "";
  if (items.length === 2) return `${items[0]} and ${items[1]}`;
  return `${items.slice(0, -1).join(", ")} and ${items.at(-1)}`;
}

function conversationBucketFragments(name, bucket, formatBytes, suffix) {
  const parts = [name, formatBytes(bucket.totalBytes)];
  if (bucket.oldBytes > 0) parts.push(`${formatBytes(bucket.oldBytes)} old`);
  if ((bucket.providers?.length ?? 0) > 1) {
    parts.push(
      bucket.providers
        .map((entry) => `${providerLabel(entry.provider)} ${formatBytes(entry.totalBytes)}`)
        .join(", "),
    );
  }
  const line = `  ${parts.join(" · ")}`;
  return suffix ? `${line} (${suffix})` : line;
}

function conversationElapsed(milliseconds) {
  const value = Math.max(1, Math.round(milliseconds / 1_000));
  return value === 1 ? "1 second" : `${value} seconds`;
}

function formatGeminiMaxAge(raw) {
  if (typeof raw !== "string") return null;
  const match = /^(\d+)\s*([dhw])$/i.exec(raw.trim());
  if (!match) return null;
  const count = Number(match[1]);
  if (!Number.isSafeInteger(count) || count <= 0) return null;
  const unit = match[2].toLowerCase();
  if (unit === "d") return count === 1 ? "1 day" : `${count} days`;
  if (unit === "w") return `${count * 7} days`;
  return count === 1 ? "1 hour" : `${count} hours`;
}

export function conversationLines(conversations, conversationsError, formatBytes) {
  if (!conversations) {
    return conversationsError ? ["", "Agent conversations", `  ${conversationsError}`] : [];
  }
  const lines = ["", "Agent conversations"];
  const snapshot = conversations.snapshot;
  const cutoff = conversations.oldCutoffDays ?? 14;
  if (!snapshot) {
    lines.push("  Not measured yet.");
  } else if (snapshot.totalBytes === 0 && snapshot.fileCount === 0) {
    lines.push(
      snapshot.stoppedEarly
        ? `  At least ${formatBytes(0)} · stopped after ${conversationElapsed(snapshot.elapsedMs)}`
        : "  No conversation files found.",
    );
  } else {
    const fileHead = `${formatBytes(snapshot.totalBytes)} in ${snapshot.fileCount} file${snapshot.fileCount === 1 ? "" : "s"}`;
    const summary = [snapshot.stoppedEarly ? `At least ${fileHead}` : fileHead];
    if (snapshot.oldBytes > 0) {
      summary.push(`${formatBytes(snapshot.oldBytes)} from agents that ended more than ${cutoff} days ago`);
    }
    if (snapshot.helperBytes > 0) {
      summary.push(`${formatBytes(snapshot.helperBytes)} in helpers`);
    }
    if (snapshot.stoppedEarly) {
      summary.push(`stopped after ${conversationElapsed(snapshot.elapsedMs)}`);
    }
    lines.push(`  ${summary.join(" · ")}`);
    for (const project of snapshot.projects ?? []) {
      lines.push(conversationBucketFragments(project.displayName, project, formatBytes));
    }
    if (snapshot.other) {
      lines.push(
        conversationBucketFragments(
          "Other folders",
          snapshot.other,
          formatBytes,
          "outside your projects, or started outside Dure",
        ),
      );
    }
  }
  const claude = conversations.retention?.claude;
  if (claude?.present) {
    lines.push(
      claude.cleanupPeriodDays === 0
        ? "  Claude Code is set not to keep conversations."
        : `  Claude Code removes its conversations after ${claude.cleanupPeriodDays} days by itself.`,
    );
  }
  const gemini = conversations.retention?.gemini;
  const geminiAge = gemini?.present && gemini.enabled ? formatGeminiMaxAge(gemini.maxAge) : null;
  if (geminiAge) {
    lines.push(`  Gemini CLI removes its conversations after ${geminiAge} by itself.`);
  }
  const noCleanup = (snapshot?.providersWithoutCleanup ?? []).map(providerLabel);
  if (noCleanup.length === 1) {
    lines.push(`  ${noCleanup[0]} keeps conversations until they're removed.`);
  } else if (noCleanup.length > 1) {
    lines.push(`  ${englishList(noCleanup)} keep conversations until they're removed.`);
  }
  return lines;
}
