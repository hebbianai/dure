import type { HubSessions } from "./allSessions";
import { type RememberedListing, type ServerReport, rememberListings } from "./census";
import { describeError, errorCode } from "./commandError";
import { OWN_BOX } from "./hostListing";
import { withHubOfflineSince } from "./hubQuiet";
import { hubListing, hubTitle, lastHubFailure } from "./hubs";
import { t } from "./i18n";
import { type HubLayout, type HubProbe, type HubRow, type ServerRow, ipc } from "./ipc";
import { createServerNotices } from "./pairingCopy";
import { serverName, sortServers } from "./servers";
import type { Notice } from "./toast";

interface ReadOptions {
  /** Ask again after this phone changed something on a Hub. */
  fresh?: boolean;
  /** Startup may already be showing a failure to read a local store. */
  keepBanner?: boolean;
}

interface CensusState {
  hubs: HubRow[];
  servers?: ServerRow[];
  hubLayouts: Record<string, HubLayout>;
  hubSessions: Record<string, HubSessions>;
  /** Why each computer's last read failed, by code (`unreadHubs`). */
  hubErrors: Record<string, string>;
  serverListings: Record<string, RememberedListing>;
  reports?: ServerReport[];
  hostChecks: Record<string, { reachable: boolean; checkedAt: number }>;
  censusBusy: boolean;
  banner?: string | Notice;
}

/**
 * One kind of read, one pass at a time.
 *
 * A request joins the running pass when it began in the current epoch, unless
 * it needs a pass that starts `after` the request. Any other is answered by a
 * single pass queued behind the running one, which every such request shares.
 * The promise settles once nothing is running or queued.
 */
function createFlight(options: {
  epoch: () => number;
  live: () => boolean;
  run: () => Promise<void>;
}): { request: (after?: boolean) => Promise<void>; busy: () => boolean } {
  let done: Promise<void> | undefined;
  let runningEpoch = 0;
  let queued = false;
  function request(after = false): Promise<void> {
    if (done) {
      if (after || runningEpoch !== options.epoch()) queued = true;
      return done;
    }
    queued = true;
    done = (async () => {
      while (queued && options.live()) {
        queued = false;
        runningEpoch = options.epoch();
        await options.run();
      }
    })().finally(() => {
      done = undefined;
      queued = false;
    });
    return done;
  }
  return { request, busy: () => done !== undefined };
}

/** A Hub asked once: in which order, when, and what it answered. */
interface HubAsk {
  /** Only a request begun during this stretch of reading can restart a clock. */
  reading?: number;
  /** Its place among this epoch's asks: a later ask's answer is the newer one. */
  order: number;
  /** When it began, for joining it. */
  at: number;
  answer: Promise<{ probe?: HubProbe; failure: string }>;
  /** The pairing reconcile its refusal started, once a read took it on. */
  revoked?: Promise<void>;
}

/**
 * Whether a Hub's answer hands boxes back to the phone's own census: the Hub
 * was answering, and now fails or no longer lists sessions on a box it did.
 * Those boxes are no longer left to it (`census::HubCoverage`).
 */
function handsBack(before: HubSessions | undefined, probe: HubProbe | undefined): boolean {
  if (before?.reachable !== true) return false;
  if (!probe) return true;
  const listed = new Set(probe.sessions.filter((row) => !row.agent_chat).map((row) => row.box_id));
  return before.sessions.some((row) => !row.agent_chat && !listed.has(row.box_id));
}

/** A read joins a Hub's ask begun this recently instead of asking again. */
const JOIN_MS = 1_000;

/** Unseen this long, Home reads the Hubs as soon as it is seen again. */
const RETURN_READ_MS = 3_000;

const HOME_POLL_MS = 2_000;
const INCOMING_POLL_MS = 10_000;

/**
 * One census owner for the phone's two sources of sessions: the paired
 * computers' Hubs, and the phone's own direct SSH census of its stored servers.
 *
 * Every read of the Hubs, a poll and an explicit one alike, joins a
 * Hub's ask begun under [`JOIN_MS`] ago and asks the others again, so no read
 * waits behind another; a Hub's answer is shown unless a later ask's already
 * is. Home unseen for [`RETURN_READ_MS`] reads the Hubs as soon as it is seen.
 * The direct census is its own flight; it leaves to a Hub the servers that
 * Hub lists, and asks them again once the Hub hands them back. An explicit
 * read's spinner ends when
 * the Hubs answer — the direct census can wait out every unroutable server's
 * dial, and its reports are merged whenever they land. Only a phone without a
 * Hub waits on the direct census. `hubs` is the read for flows that need only
 * what the Hubs list: an agent just started, an alert's row, a setting's row.
 */
export function createSessionCensus(options: {
  root: HTMLElement;
  current: () => CensusState;
  epoch: () => number;
  /** Work or an open chat needs the listing itself. */
  home: () => boolean;
  /** Home itself is what the person sees, so a notice can be drawn there. */
  homeInFront: () => boolean;
  /** A conversation shown alone needs the incoming card and count, even
   * when no screen needs the listing itself. */
  incoming?: () => boolean;
  detached: () => void;
  publish: (patch: Partial<CensusState>, background: boolean, visible: boolean) => void;
  reconcile: (publish: (patch: Partial<CensusState>) => void) => Promise<void>;
  /** Called for explicit reads, for each answer while reading the list (even
   * unchanged) and on return while Work is visible. Never for a card alone. */
  hubAnswered?: (
    hubSessions: Readonly<Record<string, HubSessions>>,
    hubErrors: Readonly<Record<string, string>>,
    force: boolean,
  ) => void;
}): {
  refresh: (read?: ReadOptions) => Promise<void>;
  /** The Hubs only. */
  hubs: (read?: ReadOptions) => Promise<void>;
  paired: (probe: HubProbe) => void;
  /** The banner was drawn, so its failures aren't told again. */
  noticeShown: (notice: string | Notice) => void;
  /** Redraw the list at its next quiet deadline without reading a Hub. */
  finishAt: (deadline: number | undefined) => void;
  sync: () => void;
  dispose: () => void;
} {
  const page = options.root.ownerDocument;
  const viewport = window;
  let disposed = false;
  let suspended = false;
  let timer: { id: ReturnType<typeof setTimeout>; since: number; interval: number } | undefined;
  /** Explicit reads not yet answered, in the epoch they began in. */
  let reading = { epoch: 0, count: 0 };
  /** Reads of the Hubs running. */
  let hubReads = 0;
  /** Since when Home has not been seen, while it is not. */
  let unseenSince: number | undefined;
  let readingPeriod = 0;
  const notices = createServerNotices();
  /** Latest revision of server grants and host names shown on screen. */
  let seenLabelRevision = 0;
  function pauseTurns() {
    for (const hub of Object.values(options.current().hubSessions)) hub.turnClock?.pause();
  }
  /** This epoch's asks: each Hub's ask still out, and the order of the one shown. */
  let asks = { epoch: 0, next: 0, out: new Map<string, HubAsk>(), shown: new Map<string, number>() };

  const foreground = () => !disposed && !suspended && options.root.isConnected && page.visibilityState !== "hidden";
  const active = () => foreground() && options.home();
  const incoming = () => foreground() && options.incoming?.();
  const live = () => !disposed;
  const clearTimer = () => {
    clearTimeout(timer?.id);
    timer = undefined;
  };
  const serverFlight = createFlight({ epoch: options.epoch, live, run: readServers });

  let deadline: number | undefined;
  let finishTimer: ReturnType<typeof setTimeout> | undefined;
  function finishAt(next: number | undefined): void {
    if (next !== deadline || !active()) {
      clearTimeout(finishTimer);
      finishTimer = undefined;
      deadline = next;
    }
    if (deadline === undefined || finishTimer !== undefined || !active()) return;
    finishTimer = setTimeout(() => {
      finishTimer = undefined;
      deadline = undefined;
      if (active()) options.publish({}, true, true);
    }, Math.min(2_147_483_647, Math.max(0, deadline - Date.now())));
  }

  function sync(): void {
    finishAt(deadline);
    const listing = active();
    const unseen = unseenSince === undefined ? 0 : Date.now() - unseenSince;
    if (listing) unseenSince = undefined;
    else {
      if (unseenSince === undefined) readingPeriod++;
      unseenSince ??= Date.now();
      pauseTurns();
    }
    if ((!listing && !incoming()) || options.current().hubs.length === 0) {
      clearTimer();
      return;
    }
    if (listing && unseen >= RETURN_READ_MS) {
      clearTimer();
      void readHubs(false);
      return;
    }
    const interval = listing ? HOME_POLL_MS : INCOMING_POLL_MS;
    if (timer?.interval === interval || hubReads > 0) return;
    // ponytail: desktop-local and desktop-SSH sessions share the Hub catalog.
    // The Hub offers snapshots, not a watch. Keep one request in flight and
    // measure both intervals from its completion, even across navigation. Direct SSH
    // (including failed auth) runs on explicit reads, and when a Hub hands
    // boxes back (`handsBack`).
    const since = timer?.since ?? Date.now();
    clearTimer();
    const id = setTimeout(() => {
      timer = undefined;
      if (active() || incoming()) void readHubs(false);
    }, Math.max(0, since + interval - Date.now()));
    timer = { id, since, interval };
  }

  /**
   * Publishing for one pass, fenced: nothing lands once the census is
   * disposed or detached, or the epoch it began in has passed.
   */
  function fence(explicit: boolean) {
    const epoch = options.epoch();
    const startedVisible = active();
    const valid = () => !disposed && options.root.isConnected && epoch === options.epoch();
    const publish = (patch: Partial<CensusState>) => {
      if (valid()) options.publish(patch, !explicit || (startedVisible && !active()), active());
    };
    return { valid, publish };
  }

  /** The Hubs' asks of this epoch. */
  function asked() {
    if (asks.epoch !== options.epoch()) {
      asks = { epoch: options.epoch(), next: 0, out: new Map(), shown: new Map() };
    }
    return asks;
  }

  /**
   * Joins a Hub's ask begun under `JOIN_MS` ago, unless the read is `fresh`,
   * or asks it again. One that failed or answered is not out any more, and one
   * dated after now (the clock stepped back) is not joined.
   */
  function ask(hubId: string, fresh: boolean): HubAsk {
    const epochAsks = asked();
    const begun = epochAsks.out.get(hubId);
    const age = begun ? Date.now() - begun.at : Number.POSITIVE_INFINITY;
    if (!fresh && begun && age >= 0 && age < JOIN_MS) return begun;
    const next: HubAsk = {
      reading: active() ? readingPeriod : undefined,
      order: epochAsks.next++,
      at: Date.now(),
      answer: ipc.hubOpen(hubId).then(
        (probe) => ({ probe, failure: "" }),
        (error: unknown) => ({ failure: errorCode(error) ?? "" }),
      ),
    };
    epochAsks.out.set(hubId, next);
    void next.answer.then(() => {
      if (epochAsks.out.get(hubId) === next) epochAsks.out.delete(hubId);
    });
    return next;
  }

  /**
   * One read of every Hub. `explicit` decides how its answers are published;
   * a `fresh` read, after this phone changed something, joins no ask begun
   * before it.
   */
  async function readHubs(explicit: boolean, fresh = false): Promise<void> {
    hubReads += 1;
    try {
      await readEveryHub(explicit, fresh);
    } finally {
      hubReads -= 1;
      sync();
    }
  }

  async function readEveryHub(explicit: boolean, fresh: boolean): Promise<void> {
    const { valid, publish } = fence(explicit);
    const { shown } = asked();
    const reconciles: Array<() => void> = [];
    const reconciling: Promise<void>[] = [];
    const labelRevision = { seen: seenLabelRevision };
    try {
      await readEach(explicit, fresh, { valid, publish, shown, reconciles, reconciling, labelRevision });
      if (valid() && reconciles.length > 0) {
        // Pairing reconciliation runs after every Hub has settled, so no late
        // catalog can restore one the native authority has revoked. The native
        // refusal already revoked its paired records; read that authority
        // again. Hand-entered SSH hosts and preferences stay intact.
        await options.reconcile(publish);
        publish({ hubSessions: {}, banner: t("이 기기가 컴퓨터에서 삭제되어 연결을 정리했습니다") });
      } else if (valid() && labelRevision.seen > seenLabelRevision) {
        // A computer changed server access or a Host name. Reload
        // only the stored lists (without clearing banners or re-running push
        // sync) and sync cached labels atomically. Advance the cursor only
        // once both reads succeed while still valid so cancelled epochs or
        // transient read errors retry cleanly.
        const [hubs, listing] = await Promise.all([
          ipc.hubList().catch(() => null),
          ipc.listServers().catch(() => null),
        ]);
        if (valid() && labelRevision.seen > seenLabelRevision) {
          if (hubs !== null && listing !== null) {
            seenLabelRevision = Math.max(seenLabelRevision, labelRevision.seen);
          }
          const latest = options.current();
          const nextHubs = hubs ?? latest.hubs;
          const nextServers = listing ? sortServers(listing.servers) : latest.servers;
          const hubSessions = { ...latest.hubSessions };
          let sessionsChanged = false;
          for (const hub of nextHubs) {
            const listed = hubSessions[hub.id];
            const label = hubTitle(hub);
            if (!listed || listed.hubLabel === label) continue;
            sessionsChanged = true;
            hubSessions[hub.id] = {
              ...listed,
              hubLabel: label,
              sessions: hub.account
                ? listed.sessions.map((row) =>
                    row.box_id === OWN_BOX ? { ...row, box_label: label } : row,
                  )
                : listed.sessions,
            };
          }
          const serverLabels = new Map(nextServers?.map((server) => [server.id, serverName(server)]));
          const reports = latest.reports
            ?.filter((report) => serverLabels.has(report.server_id))
            .map((report) => {
              const label = serverLabels.get(report.server_id);
              return label && label !== report.server_label ? { ...report, server_label: label } : report;
            });
          const kept = <T>(rows: Record<string, T>) =>
            Object.fromEntries(Object.entries(rows).filter(([id]) => serverLabels.has(id)));
          if (hubs !== null || listing !== null || sessionsChanged) {
            publish({
              ...(hubs !== null ? { hubs: nextHubs } : {}),
              ...(listing !== null ? { servers: nextServers } : {}),
              ...(sessionsChanged ? { hubSessions } : {}),
              ...(listing && {
                reports,
                serverListings: kept(latest.serverListings),
                hostChecks: kept(latest.hostChecks),
              }),
            });
            if (listing && nextServers?.some((server) => !latest.servers?.some((old) => old.id === server.id))) {
              void serverFlight.request(true);
            }
          }
        }
      }
    } finally {
      // Whatever happened to this read, the reads that wait on its reconcile end.
      for (const settle of reconciles) settle();
    }
    await Promise.all(reconciling);
  }

  /** Each Hub's answer in this read, published as it lands. */
  async function readEach(explicit: boolean, fresh: boolean, read: {
    valid: () => boolean;
    publish: (patch: Partial<CensusState>) => void;
    shown: Map<string, number>;
    reconciles: Array<() => void>;
    reconciling: Promise<void>[];
    labelRevision: { seen: number };
  }): Promise<void> {
    const { valid, publish, shown, reconciles, reconciling, labelRevision } = read;
    await Promise.all(options.current().hubs.map(async (hub) => {
      const asking = ask(hub.id, fresh);
      const { probe, failure } = await asking.answer;
      if (probe?.host_labels_revision && probe.host_labels_revision > labelRevision.seen) {
        labelRevision.seen = probe.host_labels_revision;
      }
      // A refusal is the native authority's whatever its order: one read
      // reconciles it, and every read that saw it waits for that.
      if (failure === "hub_refused") {
        if (asking.revoked) reconciling.push(asking.revoked);
        else asking.revoked = new Promise((settle) => reconciles.push(settle));
      }
      const seen = shown.get(hub.id);
      // An answer to a later ask is already shown, and this one is older.
      if (!valid() || (seen !== undefined && seen > asking.order)) return;
      shown.set(hub.id, asking.order);
      // A completed Hub is authoritative on its own. Publish it without waiting
      // for another Hub or the direct SSH census, merging into the latest state
      // so a later answer cannot overwrite an earlier source's result.
      const current = options.current();
      let sessions = current.hubSessions;
      let layouts = current.hubLayouts;
      const remembered = sessions[hub.id];
      const readingNow = active() && asking.reading === readingPeriod;
      if (!probe) {
        remembered?.turnClock?.pause();
        if (remembered) sessions = { ...sessions, [hub.id]: { ...remembered, reachable: false } };
      } else {
        const latestHub = current.hubs.find((each) => each.id === hub.id) ?? hub;
        const listed = hubListing(latestHub, probe);
        // Keep the same clock on unrelated changes, including a different
        // agent's report. A late answer cannot restart a paused clock.
        if (listed.turnClock && remembered?.turnClock) {
          sessions = { ...sessions, [hub.id]: { ...listed, turnClock: remembered.turnClock } };
        } else {
          if (!readingNow) listed.turnClock?.pause();
          sessions = { ...sessions, [hub.id]: listed };
        }
        if (probe.layout) layouts = { ...layouts, [hub.id]: probe.layout };
      }
      const hubErrors = { ...current.hubErrors, [hub.id]: lastHubFailure(current.hubErrors[hub.id], failure) };
      const hubs = withHubOfflineSince(current.hubs, hub.id, probe ? undefined : failure, Date.now());
      // Elsewhere nobody would see it. The first list back on Home says what still fails.
      const banner = probe && !hub.account && options.homeInFront() && notices.read(probe, current.banner);
      const patch = {
        ...(banner ? { banner } : {}),
        ...(hubs ? { hubs } : {}),
        hubSessions: sessions,
        hubLayouts: layouts,
        hubErrors,
      };
      if (explicit || hubs || JSON.stringify(patch) !== JSON.stringify({
        hubSessions: current.hubSessions, hubLayouts: current.hubLayouts, hubErrors: current.hubErrors,
      })) publish(patch);
      if (active() || explicit || fresh) {
        options.hubAnswered?.(sessions, hubErrors, explicit || fresh);
      }
      // The same list can be the first fresh reply since Search or a return.
      // Restart only this computer's clock, without publishing a new list.
      if (probe && readingNow && sessions[hub.id].turnClock === remembered?.turnClock)
        remembered?.turnClock?.answer(probe.now_unix_ms);
      // Boxes a computer stopped listing go back to the phone's own census now,
      // not at the next pull, in a census that starts after this: one already
      // running left them to the computer.
      if (handsBack(current.hubSessions[hub.id], probe)) void serverFlight.request(true);
    }));
  }

  async function readServers(): Promise<void> {
    const { publish } = fence(true);
    const before = options.current().servers;
    try {
      const received = await ipc.takeSessionCensus();
      // A list may have withdrawn a grant while this SSH census was in flight.
      const servers = options.current().servers;
      const withdrawn = new Set(before?.map((row) => row.id));
      for (const row of servers ?? []) withdrawn.delete(row.id);
      const reports = received.filter((report) => !withdrawn.has(report.server_id));
      publish({
        reports,
        serverListings: rememberListings(options.current().serverListings, reports),
        hostChecks: Object.fromEntries(reports.map((report) => [report.server_id,
          { reachable: report.outcome.state === "listed", checkedAt: Date.now() }])),
      });
    } catch (error) {
      publish({ banner: describeError(error) });
    }
  }

  /**
   * An explicit read: the Hubs, and with `direct` the direct census too. Its
   * promise ends when the Hubs answer, or when the direct census does on a
   * phone without a Hub; the spinner ends with the epoch's last such read. A
   * direct census already asking is joined rather than asked twice.
   */
  function read(direct: boolean, { fresh = false, keepBanner = false }: ReadOptions = {}): Promise<void> {
    const hubs = options.current().hubs.length > 0;
    if (disposed || (!hubs && !direct)) return Promise.resolve();
    clearTimer();
    const { publish } = fence(true);
    const epoch = options.epoch();
    if (reading.epoch !== epoch) reading = { epoch, count: 0 };
    reading.count += 1;
    const servers = direct ? serverFlight.request() : Promise.resolve();
    const answered = hubs ? readHubs(true, fresh) : servers;
    // After the reads start: this publish redraws, and a redraw with no Hub
    // read running would arm the background poll's timer.
    options.publish(keepBanner ? { censusBusy: true } : { censusBusy: true, banner: undefined }, false, active());
    return answered.then(() => {
      if (reading.epoch === epoch && --reading.count === 0) publish({ censusBusy: false });
    });
  }

  const hide = () => { suspended = true; sync(); };
  const visible = () => {
    // The foreground redraw projects all elapsed deadlines in one pass.
    finishAt(undefined);
    if (active()) {
      const current = options.current();
      options.publish({}, true, true);
      options.hubAnswered?.(current.hubSessions, current.hubErrors, true);
    }
    sync();
  };
  const show = () => { suspended = false; visible(); };
  page.addEventListener("visibilitychange", visible);
  viewport.addEventListener("pagehide", hide);
  viewport.addEventListener("pageshow", show);
  const observer = new MutationObserver(() => {
    if (!options.root.isConnected) options.detached();
  });
  if (options.root.parentNode) observer.observe(options.root.parentNode, { childList: true });
  function dispose(): void {
    disposed = true;
    pauseTurns();
    finishAt(undefined);
    clearTimer();
    observer.disconnect();
    page.removeEventListener("visibilitychange", visible);
    viewport.removeEventListener("pagehide", hide);
    viewport.removeEventListener("pageshow", show);
  }
  return {
    refresh: (request) => read(true, request),
    hubs: (request) => read(false, request),
    paired: notices.paired, noticeShown: notices.shown,
    finishAt, sync, dispose,
  };
}
