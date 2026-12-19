import { useEffect, useRef, useState } from "react";
import { useDocumentVisible } from "@/components/common/useDocumentVisible";
import { hubDevices, type PairedDevice } from "@/lib/ipc";
import {
	clearMaintenanceLaneInterval,
	setMaintenanceLaneInterval,
} from "@/lib/scheduling/maintenanceLaneInterval";
import {
	codeEnded,
	codeSpent,
	momentNow,
	type PairingCode,
	type PairingCodeState,
	pairingCodeSettled,
	pairingCodeState,
} from "@/lib/settings/mobilePairing";

const READ_EVERY_MS = 2000;
/** The most turns a hub that does not answer is left alone between two reads. */
const LONGEST_QUIET = 15;
const OPEN: PairingCodeState = { kind: "open" };

/** What is known of a code before any list was read. */
const atFirst = (code: PairingCode): PairingCodeState =>
	code.used ? { kind: "taken" } : OPEN;

/** What the page knows of one code. */
interface Watched {
	code: PairingCode;
	state: PairingCodeState;
	settled: boolean;
	/** When the page first saw that a phone used it, by its own clock: the
	 *  hub's may be minutes off. */
	usedSinceMs?: number;
}

/**
 * What has become of the one-time code on screen, read from the device list
 * every two seconds while the window shows it, until no phone can use the code
 * any more, its phone connected, or that phone has been quiet for a while
 * ([`pairingCodeSettled`]). Another object for the same code watches it anew.
 *
 * `readDevices` reads the list of the hub that drew the code: this computer's,
 * or a server's (#2247), which may stop answering. A read that fails keeps the
 * last answer, and is tried again ever more rarely. The code ends by this
 * computer's clock all the same, so one nobody can use never stays on screen.
 */
export function usePairingCodeState(
	code: PairingCode | undefined,
	readDevices: () => Promise<PairedDevice[]> = hubDevices,
): PairingCodeState {
	const known = useRef<Watched | undefined>(undefined);
	const [shown, setShown] = useState<Watched>();
	const visible = useDocumentVisible();
	const current = shown?.code === code ? shown : undefined;
	const watching = visible && code?.endsAt !== undefined && !current?.settled;

	useEffect(() => {
		if (!watching || code === undefined) return;
		let alive = true;
		let reading = false;
		let failures = 0;
		let quiet = 0;
		const learn = (state: PairingCodeState, spent: boolean) => {
			const before = known.current?.code === code ? known.current : undefined;
			const usedSinceMs =
				state.kind === "used" || state.kind === "taken" ? (before?.usedSinceMs ?? performance.now()) : undefined;
			const usedForMs = usedSinceMs === undefined ? 0 : performance.now() - usedSinceMs;
			const settled = pairingCodeSettled(state, { spent, usedForMs });
			known.current = { code, state, settled, usedSinceMs };
			setShown(known.current);
		};
		/** The state as it was, but for a code that ended meanwhile. */
		const last = (ended: boolean): PairingCodeState => {
			const before = known.current?.code === code ? known.current.state : atFirst(code);
			return ended && before.kind === "open" ? { kind: "expired" } : before;
		};
		/** The state by a list. A code a phone had used is spent once that phone
		 *  is gone from it: nobody can use it again. */
		const by = (devices: readonly PairedDevice[], ended: boolean) => {
			const { kind } = last(ended);
			const wasUsed = kind === "taken" || kind === "used" || kind === "paired";
			return pairingCodeState(code, devices, ended || wasUsed);
		};
		const look = async () => {
			// The timer ends with the next render, which may come late.
			if (known.current?.code === code && known.current.settled) return;
			// Before the list is read: a list read after the code ended holds
			// every phone that redeemed it.
			const now = momentNow();
			const ended = codeEnded(code, now);
			const spent = codeSpent(code, now);
			// Not settled by the clock alone: a phone may have used it.
			if (ended) learn(last(true), false);
			if (reading || quiet > 0) {
				quiet = Math.max(0, quiet - 1);
				return;
			}
			reading = true;
			try {
				const devices = await readDevices();
				failures = 0;
				if (alive) learn(by(devices, ended), spent);
			} catch {
				// The page reports a list it cannot read when it shows the list.
				failures += 1;
				quiet = Math.min(failures, LONGEST_QUIET);
				if (alive) learn(last(ended), spent);
			} finally {
				reading = false;
			}
		};
		void look();
		const timer = setMaintenanceLaneInterval(
			() => void look(),
			READ_EVERY_MS,
			"pairing-code-state",
		);
		return () => {
			alive = false;
			clearMaintenanceLaneInterval(timer);
		};
	}, [watching, code, readDevices]);

	return current?.state ?? (code ? atFirst(code) : OPEN);
}
