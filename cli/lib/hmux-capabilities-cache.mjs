const HMUX_CAPABILITY_OUTPUT_BYTES = 64 * 1024;
const reportCapabilitiesManifest = new WeakMap();

/** Returns the Hmux capabilities manifest read while collecting `report`, if any. */
export function capabilitiesManifestOf(report) {
  return report && typeof report === "object"
    ? reportCapabilitiesManifest.get(report)
    : undefined;
}

/** Attaches a parsed Hmux capabilities manifest to `report` for downstream reuse. */
export function attachCapabilitiesManifest(report, manifest) {
  if (manifest !== undefined && report && typeof report === "object") {
    reportCapabilitiesManifest.set(report, manifest);
  }
  return report;
}

/** Propagates a cached Hmux capabilities manifest onto a derived report object. */
export function preserveCapabilitiesManifest(source, derived) {
  return attachCapabilitiesManifest(derived, capabilitiesManifestOf(source));
}

/** Reads and caches `hmux capabilities --json` across census pages and hostBuild. */
export async function readHmuxCapabilitiesManifest({
  hmuxCommand,
  deadline,
  startedAt,
  signal,
  execute,
  hmuxCapabilitiesCache,
}) {
  let manifest = hmuxCapabilitiesCache?.get(hmuxCommand);
  let observedAtMs = Date.now();
  let durationMs = 0;
  if (manifest === undefined) {
    const capability = await execute([hmuxCommand, "capabilities", "--json"], {
      timeoutMs: deadline,
      maxCaptureBytes: HMUX_CAPABILITY_OUTPUT_BYTES,
      signal,
    });
    observedAtMs = Date.now();
    durationMs = Math.max(0, observedAtMs - startedAt);
    if (capability.kind !== "success") {
      return { ok: false, capability, observedAtMs, durationMs };
    }
    try {
      manifest = JSON.parse(capability.stdout || "");
    } catch {}
    if (manifest !== undefined && hmuxCapabilitiesCache) {
      hmuxCapabilitiesCache.set(hmuxCommand, manifest);
    }
  }
  return { ok: true, manifest, observedAtMs, durationMs };
}

/** Filters `selected` down to sessions not already probed on an earlier page. */
export function selectProbeTargets(selected, skipProbeIdentities, identityOf) {
  const indices = [];
  const targets = [];
  for (let index = 0; index < selected.length; index += 1) {
    const session = selected[index];
    if (skipProbeIdentities?.has(identityOf(session))) continue;
    indices.push(index);
    targets.push({
      sessionId: session.session_id,
      workspaceId: session.workspace_id,
    });
  }
  return { indices, targets };
}

/** Applies probe receipts onto only the selected slots that were probed. */
export function applySelectedProbeReceipts(selected, indices, receipts, apply) {
  const applied = [...selected];
  for (let i = 0; i < indices.length; i += 1) {
    const slot = indices[i];
    applied[slot] = apply(applied[slot], receipts[i]);
  }
  return applied;
}
