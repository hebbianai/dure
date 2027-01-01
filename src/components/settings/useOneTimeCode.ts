import { useCallback, useEffect, useEffectEvent, useRef, useState } from "react";
import { usePairingCodeState } from "@/components/settings/usePairingCodeState";
import { mobilePairingQr, type PairedDevice, type PairingOffer, type QrMatrix } from "@/lib/ipc";
import { momentAfter, momentNow, type PairingCode } from "@/lib/settings/mobilePairing";

export interface OneTimeCode extends PairingCode {
	readonly matrix: QrMatrix;
	readonly payload: string;
	readonly lifetimeMinutes: number;
}

/** One hub per step. A change of options starts a fresh visit. */
export interface OneTimeCodes {
	/** A step that closes during preparation needs no code. */
	draw(isOpen: () => boolean): Promise<PairingOffer | undefined>;
	/** Take a code back, unless a phone has used it. */
	withdraw(deviceId: string): Promise<"withdrawn" | "redeemed" | "gone">;
	/** Remove the phone that used a code. */
	remove(deviceId: string, label: string): Promise<unknown>;
	/** The step closed, and its code is settled as far as the hub can be
	 *  reached: a phone may have used it. */
	left?(): void;
}

/** What went wrong, and what trying again has to do. */
export interface OneTimeCodeFailure {
	readonly action: "draw" | "remove";
	readonly cause: unknown;
}

/** Back and New code may overlap. Keep the same withdrawal across visits,
 *  including its device id for a retry if the hub did not answer. */
interface Pending {
	deviceId: string;
	code?: OneTimeCode;
	withdrawing?: Promise<void>;
}

function withdraw(codes: OneTimeCodes, pending: Pending) {
	if (pending.withdrawing) return pending.withdrawing;
	pending.withdrawing = codes.withdraw(pending.deviceId).then(
		(outcome) => {
			pending.code = outcome === "redeemed" && pending.code
				? { ...pending.code, used: true }
				: undefined;
		},
		(cause) => {
			pending.withdrawing = undefined;
			throw cause;
		},
	);
	return pending.withdrawing;
}

interface Visit {
	open: boolean;
	busy: boolean;
	pending?: Pending;
}

/** Follow a code while its step is open. Passing no hub closes the step,
 *  but a later visit still has to settle the last code before drawing. */
export function useOneTimeCode(
	codes: OneTimeCodes | undefined,
	readDevices?: () => Promise<PairedDevice[]>,
) {
	const [code, setCode] = useState<OneTimeCode>();
	const [failure, setFailure] = useState<OneTimeCodeFailure>();
	const [drawing, setDrawing] = useState<"withdrawing" | "drawing">();
	const visit = useRef<Visit>({ open: false, busy: false });
	const state = usePairingCodeState(code, readDevices);
	const taken = state.kind === "taken" || state.kind === "used" || state.kind === "paired";

	const run = useCallback(
		async (action: OneTimeCodeFailure["action"], work: (here: Visit) => Promise<void>) => {
			const here = visit.current;
			if (!codes || !here.open || here.busy) return;
			here.busy = true;
			setFailure(undefined);
			try {
				await work(here);
			} catch (cause) {
				if (here.open) setFailure({ action, cause });
			} finally {
				here.busy = false;
				if (here === visit.current) setDrawing(undefined);
				if (!here.open) await leave(codes, here);
			}
		},
		[codes],
	);

	const drawNew = useCallback(
		() =>
			run("draw", async (here) => {
				if (!codes) return;
				setCode(undefined);
				if (here.pending) {
					setDrawing("withdrawing");
					await withdraw(codes, here.pending);
					if (!here.open) return;
					// A phone used it just before Back or New code. Show that
					// phone even if the next list read fails.
					if (here.pending.code) {
						setCode(here.pending.code);
						return;
					}
					here.pending = undefined;
				}
				setDrawing("drawing");
				const asked = momentNow();
				const made = await codes.draw(() => here.open);
				const answered = momentNow();
				if (!made) return;
				here.pending = { deviceId: made.device_id };
				if (!here.open) return;
				let matrix: QrMatrix;
				try {
					matrix = await mobilePairingQr(made.payload);
				} catch {
					await withdraw(codes, here.pending);
					// An encoder error may echo its input.
					throw new Error("Could not draw the pairing QR code.");
				}
				if (!here.open) return;
				const left = made.redeemable_for_ms;
				here.pending.code = {
					deviceId: made.device_id,
					matrix,
					payload: made.payload,
					endsAt: momentAfter(asked, left),
					takenUntil: momentAfter(answered, left),
					lifetimeMinutes: Math.round(left / 60_000),
				};
				setCode(here.pending.code);
			}),
		[codes, run],
	);

	/** Draw once `ready` is done. If the step closed and opened again
	 *  meanwhile, that visit draws its own code. */
	const drawAfter = useCallback(
		async (ready: () => Promise<void>) => {
			const here = visit.current;
			await ready();
			if (here === visit.current) await drawNew();
		},
		[drawNew],
	);

	const removePhone = useCallback(async () => {
		if (!codes || (state.kind !== "used" && state.kind !== "paired")) return;
		let removed = false;
		await run("remove", async (here) => {
			await codes.remove(state.device.device_id, state.device.label);
			here.pending = undefined;
			removed = here.open;
		});
		if (removed) await drawNew();
	}, [codes, drawNew, run, state]);

	// A phone the list identified may still be installing its keys, even
	// if the hub can no longer answer when the step closes.
	const wasUsed = useEffectEvent(() => taken);
	useEffect(() => {
		setCode(undefined);
		setFailure(undefined);
		if (!codes) return;
		const here: Visit = { open: true, busy: false, pending: visit.current.pending };
		visit.current = here;
		void drawNew();
		return () => {
			here.open = false;
			if (wasUsed()) here.pending = undefined;
			if (!here.busy) void leave(codes, here);
		};
	}, [codes, drawNew]);

	return { code, state, taken, drawing, failure, drawNew, drawAfter, removePhone };
}

async function leave(codes: OneTimeCodes, here: Visit) {
	if (here.pending) {
		// A hub that can't be told drops the code itself once its time is up.
		await withdraw(codes, here.pending).catch(() => undefined);
	}
	codes.left?.();
}
