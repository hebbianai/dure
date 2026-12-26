import {
  capabilitiesManifestOf,
  preserveCapabilitiesManifest,
} from "./hmux-capabilities-cache.mjs";
import {
  collectSessionQuery,
  isUnprobed,
  sessionIdentity,
} from "./session-query.mjs";

// Listings over the whole session census, not only its first bounded page.

const MAX_CENSUS_PAGES = 16;
const isAlive = (session) => session?.liveness?.state === "alive";

/** Every row of the census: the first page's rows in its order, then each row
 * the later pages add, in census order. A truncated first page is followed by
 * the ordered cursor pages, up to MAX_CENSUS_PAGES. An older Hmux or backend
 * without pagination ends the read at the first page, so the caller keeps that
 * page's explicit truncation instead of failing the whole listing.
 * `observationComplete` says every row read was probed. */
async function readSessionCensus(options, first, collect) {
  const rows = new Map();
  const probed = new Set();
  const add = (page) => {
    for (const session of page.sessions) {
      const identity = sessionIdentity(session);
      if (!rows.has(identity)) {
        rows.set(identity, session);
      } else if (isUnprobed(rows.get(identity)) && !isUnprobed(session)) {
        rows.set(identity, session);
      }
      if (!isUnprobed(session)) probed.add(identity);
    }
  };
  add(first);
  const hmuxCapabilitiesCache = new Map();
  const firstManifest = capabilitiesManifestOf(first);
  if (firstManifest !== undefined) {
    hmuxCapabilitiesCache.set(options.hmuxCommand ?? "hmux", firstManifest);
  }
  let cursor = first.inventoryComplete ? null : "start";
  let last = first;
  for (let pages = 0; cursor && pages < MAX_CENSUS_PAGES; pages += 1) {
    const page = await collect({
      ...options,
      action: "list",
      cursor,
      hmuxCapabilitiesCache,
      skipProbeIdentities: probed,
    });
    if (page.kind !== "dure.sessions.list") break;
    add(page);
    last = page;
    cursor = page.pagination?.nextCursor ?? null;
  }
  const sessions = [...rows.values()];
  const observationComplete = !sessions.some(isUnprobed);
  return { sessions, complete: cursor === null, observationComplete, last, cursor };
}

/** No live Session is left out of `listed`: the census was read to its end and
 * every row the listing leaves out is known not to be alive. */
function aliveComplete(census, listed) {
  const shown = new Set(listed);
  return census.complete && census.sessions.every((session) =>
    shown.has(session) || (!isAlive(session) && !isUnprobed(session)));
}

/** Filters the whole census, not only its first bounded page. After a restart
 * or account switch an exited predecessor keeps the first page's client-binding
 * priority while its live successor can sort past the cut-off, so filtering one
 * truncated page would hide exactly the Session to find. */
export async function collectFilteredSessionQuery(options, keep, collect = collectSessionQuery) {
  const first = await collect({ ...options, action: "list" });
  if (first.kind !== "dure.sessions.list") return first;
  if (options.cursor !== undefined) {
    return { ...first, sessions: first.sessions.filter(keep) };
  }
  const startedAt = Date.now();
  const census = await readSessionCensus(options, first, collect);
  const omittedCount = census.complete ? 0 : Math.max(1, census.last.truncation.omittedCount);
  const sessions = census.sessions.filter(keep);
  return preserveCapabilitiesManifest(first, {
    ...first,
    inventoryComplete: census.complete,
    observationComplete: census.observationComplete,
    aliveComplete: aliveComplete(census, sessions),
    partial: !census.complete || !census.observationComplete,
    durationMs: first.durationMs + Math.max(0, Date.now() - startedAt),
    truncation: { items: !census.complete, omittedCount },
    ...(census.complete || census.last === first
      ? {}
      : { pagination: { nextCursor: census.cursor, consistency: "live" } }),
    sessions,
  });
}

export function collectAliveSessionQuery(options, collect = collectSessionQuery) {
  return collectFilteredSessionQuery(options, isAlive, collect);
}

/** Plain `dure ls`: every live Session first, then the first page's other rows
 * up to its item bound. Retained finished Sessions can fill the bounded first
 * page while a live one sorts past it, and a reader who sees one page decides
 * from it whether a teammate is still running (#1255). A truncated first page
 * is followed by the rest of the census, as for --alive. An explicit --cursor
 * page and `show` stay exactly as collected. */
export async function collectLiveFirstSessionQuery(options, collect = collectSessionQuery) {
  const first = await collect(options);
  if (first.kind !== "dure.sessions.list" || options.cursor !== undefined) return first;
  const startedAt = Date.now();
  const census = await readSessionCensus(options, first, collect);
  const alive = census.sessions.filter(isAlive);
  const sessions = [...alive, ...first.sessions.filter((session) => !isAlive(session))]
    .slice(0, first.limits.maxItems);
  const total = census.complete
    ? census.sessions.length
    : first.sessions.length + first.truncation.omittedCount;
  const omittedCount = Math.max(census.complete ? 0 : 1, total - sessions.length);
  const observationComplete = !sessions.some(isUnprobed);
  return preserveCapabilitiesManifest(first, {
    ...first,
    inventoryComplete: omittedCount === 0,
    observationComplete,
    aliveComplete: aliveComplete(census, sessions),
    partial: omittedCount > 0 || !observationComplete,
    durationMs: first.durationMs + Math.max(0, Date.now() - startedAt),
    truncation: { items: omittedCount > 0, omittedCount },
    sessions,
  });
}
