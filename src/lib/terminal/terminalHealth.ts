export type HmuxPaneHealthState =
  | "connecting"
  | "live"
  | "recovering"
  | "stale"
  | "error";

export interface HmuxPaneHealth {
  state: HmuxPaneHealthState;
  reason?: string;
  terminalEpoch?: string;
  receivedSequence?: string;
  presentedSequence?: string;
  updatedAt: number;
}

export function hmuxPaneHealthId(
  desktopId: string | undefined,
  paneId: string,
): string {
  return `${desktopId ?? "detached"}:${paneId}`;
}

/** What an attachment says about its connection before a frame proves it.
 * `ended` means no successor follows: the pane's exit presentation speaks for
 * the session from here. */
export type HmuxPaneConnectionState =
  | "connecting"
  | "recovering"
  | "error"
  | "ended";

export type HmuxPaneHealthObservation =
  | {
      kind: "connection";
      state: HmuxPaneConnectionState;
      reason?: string;
    }
  | {
      kind: "frame_received";
      terminalEpoch: string;
      sequence: string;
    }
  | {
      kind: "frame_presented";
      terminalEpoch: string;
      sequence: string;
    };

/** Reduce exact attachment observations into the pane's connection health.
 * `undefined` is a pane no attachment speaks for. */
export function observeHmuxPaneHealth(
  previous: HmuxPaneHealth | undefined,
  observation: HmuxPaneHealthObservation,
  updatedAt = Date.now(),
): HmuxPaneHealth | undefined {
  if (observation.kind === "connection") {
    if (observation.state === "ended") return undefined;
    const retained = observation.state === "connecting" ? undefined : previous;
    return {
      state: observation.state,
      reason: observation.reason,
      terminalEpoch: retained?.terminalEpoch,
      receivedSequence: retained?.receivedSequence,
      presentedSequence: retained?.presentedSequence,
      updatedAt,
    };
  }

  const sameEpoch = previous?.terminalEpoch === observation.terminalEpoch;
  if (observation.kind === "frame_received") {
    return {
      state: "live",
      terminalEpoch: observation.terminalEpoch,
      receivedSequence: observation.sequence,
      presentedSequence: sameEpoch ? previous.presentedSequence : undefined,
      updatedAt,
    };
  }

  return {
    state: "live",
    terminalEpoch: observation.terminalEpoch,
    receivedSequence:
      sameEpoch && previous.receivedSequence
        ? previous.receivedSequence
        : observation.sequence,
    presentedSequence: observation.sequence,
    updatedAt,
  };
}

/** Whether two records say the same thing; when they said it doesn't count. */
export function sameHmuxPaneHealth(
  left: Omit<HmuxPaneHealth, "updatedAt"> | undefined,
  right: Omit<HmuxPaneHealth, "updatedAt"> | undefined,
): boolean {
  return (
    left?.state === right?.state &&
    left?.reason === right?.reason &&
    left?.terminalEpoch === right?.terminalEpoch &&
    left?.receivedSequence === right?.receivedSequence &&
    left?.presentedSequence === right?.presentedSequence
  );
}
