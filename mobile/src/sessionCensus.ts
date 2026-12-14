import type { HubSessions } from "./allSessions";
import { type RememberedListing, type ServerReport, rememberListings } from "./census";
import { describeError, errorCode } from "./commandError";
import { hubTitle } from "./hubs";
import { t } from "./i18n";
import { type HubLayout, type HubProbe, type HubRow, ipc } from "./ipc";
import type { Notice } from "./toast";

interface CensusState {
  hubs: HubRow[];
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
 * One source's reads, one pass at a time.
 *
 * A request joins the running pass when that pass answers it: the pass began
 * in the current epoch, and is explicit if the request is. Any other request
 * is answered by a single pass queued behind it, which every such request
 * shares. The promise settles once nothing is running or queued.
 */
function createFlight(options: {
  epoch: () => number;
  live: () => boolean;
  run: (explicit: boolean) => Promise<void>;
  settled?: () => void;
}): { request: (explicit: boolean) => Promise<void>; busy: () => boolean } {
  let done: Promise<void> | undefined;
  let running = { epoch: 0, explicit: false };
  let queued: boolean | undefined;
  function request(explicit: boolean): Promise<void> {
    if (done) {
      if (running.epoch !== options.epoch() || (explicit && !running.explicit)) {
        queued = queued === true || explicit;
      }
      return done;
    }
    queued = explicit;
    done = (async () => {
      while (queued !== undefined && options.live()) {
        running = { epoch: options.epoch(), explicit: queued };
        queued = undefined;
        await options.run(running.explicit);
      }
    })().finally(() => {
      done = undefined;
      queued = undefined;
      options.settled?.();
    });
    return done;
  }
  return { request, busy: () => done !== undefined };
}

/**
 * One census owner for the phone's two sources of sessions: the paired
 * computers' Hubs, and the phone's own direct SSH census of its stored servers.
 *
 * Each source is its own flight. An explicit read ends its spinner when the
 * Hubs answer — the direct census can wait out every unroutable server's
 * dial, and its reports are merged whenever they land. Only a phone without a
 * Hub waits on the direct census. `hubs` is the read for flows that need only
 * what the Hubs list: an agent just started, an alert's row, a setting's row.
 */
export function createSessionCensus(options: {
  root: HTMLElement;
  current: () => CensusState;
  epoch: () => number;
  home: () => boolean;
  detached: () => void;
  publish: (patch: Partial<CensusState>, background: boolean, visible: boolean) => void;
  reconcile: (publish: (patch: Partial<CensusState>) => void) => Promise<void>;
}): { refresh: () => Promise<void>; hubs: () => Promise<void>; sync: () => void; dispose: () => void } {
  const page = options.root.ownerDocument;
  const viewport = window;
  let disposed = false;
  let suspended = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  /** Explicit reads not yet answered, in the epoch they began in. */
  let reading = { epoch: 0, count: 0 };

  const active = () => !disposed && !suspended && options.root.isConnected &&
    page.visibilityState !== "hidden" && options.home();
  const live = () => !disposed;
  const clearTimer = () => {
    clearTimeout(timer);
    timer = undefined;
  };
  const hubFlight = createFlight({ epoch: options.epoch, live, run: readHubs, settled: sync });
  const serverFlight = createFlight({ epoch: options.epoch, live, run: readServers });

  function sync(): void {
    if (!active()) {
      clearTimer();
      return;
    }
    if (timer !== undefined || hubFlight.busy() || options.current().hubs.length === 0) return;
    // ponytail: desktop-local and desktop-SSH sessions share the Hub catalog.
    // Read it 2s after completion while Home is visible. The Hub currently
    // offers snapshots, not a watch; keep one request in flight and leave
    // direct SSH (including failed auth) explicit-only.
    timer = setTimeout(() => {
      timer = undefined;
      if (active()) void hubFlight.request(false);
    }, 2_000);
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

  async function readHubs(explicit: boolean): Promise<void> {
    const { valid, publish } = fence(explicit);
    let revoked = false;
    await Promise.all(options.current().hubs.map(async (hub) => {
      let probe: HubProbe | undefined;
      let failure = "";
      try {
        probe = await ipc.hubOpen(hub.id);
      } catch (error) {
        failure = errorCode(error) ?? "";
        if (failure === "hub_refused") revoked = true;
      }
      if (!valid()) return;
      // A completed Hub is authoritative on its own. Publish it without waiting
      // for another Hub or the direct SSH census, merging into the latest state
      // so a later answer cannot overwrite an earlier source's result.
      const current = options.current();
      let sessions = current.hubSessions;
      let layouts = current.hubLayouts;
      if (!probe) {
        const remembered = sessions[hub.id];
        if (remembered) sessions = { ...sessions, [hub.id]: { ...remembered, reachable: false } };
      } else {
        sessions = { ...sessions, [hub.id]: {
          hubId: hub.id, hubLabel: hubTitle(hub), reachable: true, sessions: probe.sessions,
        } };
        if (probe.layout) layouts = { ...layouts, [hub.id]: probe.layout };
      }
      const hubErrors = { ...current.hubErrors, [hub.id]: failure };
      const patch = { hubSessions: sessions, hubLayouts: layouts, hubErrors };
      if (explicit || JSON.stringify(patch) !== JSON.stringify({
        hubSessions: current.hubSessions, hubLayouts: current.hubLayouts, hubErrors: current.hubErrors,
      })) publish(patch);
    }));
    if (!valid() || !revoked) return;
    // Pairing reconciliation runs after every Hub has settled, so no late
    // catalog can restore one the native authority has revoked. The native
    // refusal already revoked its paired records; read that authority again.
    // Hand-entered SSH hosts and preferences stay intact.
    await options.reconcile(publish);
    publish({ hubSessions: {}, banner: t("이 기기가 컴퓨터에서 삭제되어 연결을 정리했습니다") });
  }

  async function readServers(): Promise<void> {
    const { publish } = fence(true);
    try {
      const reports = await ipc.takeSessionCensus();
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
  function read(direct: boolean): Promise<void> {
    const hubs = options.current().hubs.length > 0;
    if (disposed || (!hubs && !direct)) return Promise.resolve();
    clearTimer();
    const { publish } = fence(true);
    const epoch = options.epoch();
    if (reading.epoch !== epoch) reading = { epoch, count: 0 };
    reading.count += 1;
    const servers = direct ? serverFlight.request(true) : Promise.resolve();
    const answered = hubs ? hubFlight.request(true) : servers;
    // After the flights start: this publish redraws, and a redraw with no
    // Hub read running would arm the background poll's timer.
    options.publish({ censusBusy: true, banner: undefined }, false, active());
    return answered.then(() => {
      if (reading.epoch === epoch && --reading.count === 0) publish({ censusBusy: false });
    });
  }

  const hide = () => { suspended = true; sync(); };
  const visible = () => {
    if (active()) options.publish({}, true, true);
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
    clearTimer();
    observer.disconnect();
    page.removeEventListener("visibilitychange", visible);
    viewport.removeEventListener("pagehide", hide);
    viewport.removeEventListener("pageshow", show);
  }
  return { refresh: () => read(true), hubs: () => read(false), sync, dispose };
}
