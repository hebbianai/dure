import { useCallback, useEffect, useRef, useState } from "react";
import { mobilePairingQr, type PairingOffer, type QrMatrix } from "@/lib/ipc";
import { momentAfter, momentNow, type PairingCode } from "@/lib/settings/mobilePairing";

export interface OneTimeCode extends PairingCode {
	readonly matrix: QrMatrix;
	readonly payload: string;
	readonly lifetimeMinutes: number;
}

/** What a hub does with its one-time codes. One object per hub: another one
 *  begins anew. */
export interface OneTimeCodes {
	draw(): Promise<PairingOffer>;
	/** Take a code back, unless a phone has used it. */
	withdraw(deviceId: string): Promise<"withdrawn" | "redeemed" | "gone">;
	/** Remove the phone that used a code. */
	remove(deviceId: string): Promise<unknown>;
	/** The step closed, and its code is settled as far as the hub can be
	 *  reached: a phone may have used it. */
	left(): void;
}

/** What went wrong, and what trying again has to do. */
export interface OneTimeCodeFailure {
	readonly action: "draw" | "remove";
	readonly cause: unknown;
}

/** One visit to the pairing step. A code is good only while it is open. */
interface Visit {
	open: boolean;
	busy: boolean;
	/** The code drawn last, unless it was taken back, and what is shown of it. */
	deviceId?: string;
	code?: OneTimeCode;
}

/**
 * The one-time code a pairing step shows, drawn as the step opens and taken
 * back as it closes, unless a phone has used it. One whose drawing outlasts the
 * step goes back unseen. The hub drops a code it can't be told about once its
 * time is up.
 *
 * This computer's own step still has codes of the other kind beside these
 * (#1407), so it keeps its own flow until they go.
 */
export function useOneTimeCode(codes: OneTimeCodes) {
	const [code, setCode] = useState<OneTimeCode | undefined>();
	const [failure, setFailure] = useState<OneTimeCodeFailure | undefined>();
	const visit = useRef<Visit>({ open: false, busy: false });

	/** Do `work` unless something is under way, and settle the visit after it
	 *  where the step closed meanwhile. */
	const run = useCallback(
		async (action: OneTimeCodeFailure["action"], work: (here: Visit) => Promise<void>) => {
			const here = visit.current;
			if (!here.open || here.busy) return;
			here.busy = true;
			setFailure(undefined);
			try {
				await work(here);
			} catch (cause) {
				if (here.open) setFailure({ action, cause });
			} finally {
				here.busy = false;
				if (!here.open) void leave(codes, here);
			}
		},
		[codes],
	);

	const draw = useCallback(
		async (here: Visit) => {
			if (!here.open) return;
			const asked = momentNow();
			const made = await codes.draw();
			const answered = momentNow();
			here.deviceId = made.device_id;
			const matrix = await mobilePairingQr(made.payload);
			if (!here.open) return;
			const left = made.redeemable_for_ms ?? 0;
			here.code = {
				deviceId: made.device_id,
				matrix,
				payload: made.payload,
				endsAt: momentAfter(asked, left),
				takenUntil: momentAfter(answered, left),
				lifetimeMinutes: Math.round(left / 60_000),
			};
			setCode(here.code);
		},
		[codes],
	);

	/** Show another code. Nobody can trust the one on screen while it is taken
	 *  back, so it goes first. It comes back only if a phone had used it: then
	 *  the step shows that phone, never a new code. */
	const drawNew = useCallback(
		() =>
			run("draw", async (here) => {
				setCode(undefined);
				if (here.deviceId !== undefined) {
					const outcome = await codes.withdraw(here.deviceId);
					if (outcome === "redeemed" && here.code) {
						here.code = { ...here.code, used: true };
						if (here.open) setCode(here.code);
						return;
					}
					here.deviceId = undefined;
					here.code = undefined;
				}
				await draw(here);
			}),
		[codes, draw, run],
	);

	/** Remove the phone that used the code, and show another code. The phone
	 *  stays on screen until it is gone. */
	const removePhone = useCallback(async () => {
		let removed = false;
		await run("remove", async (here) => {
			if (here.deviceId !== undefined) await codes.remove(here.deviceId);
			here.deviceId = undefined;
			here.code = undefined;
			removed = true;
		});
		if (removed) await drawNew();
	}, [codes, drawNew, run]);

	useEffect(() => {
		const here: Visit = { open: true, busy: false };
		visit.current = here;
		setCode(undefined);
		void drawNew();
		return () => {
			here.open = false;
			if (!here.busy) void leave(codes, here);
		};
	}, [codes, drawNew]);

	return { code, failure, drawNew, removePhone };
}

/** The step closed: nobody needs its code any more. */
async function leave(codes: OneTimeCodes, visit: Visit) {
	const { deviceId } = visit;
	visit.deviceId = undefined;
	if (deviceId !== undefined) {
		// A hub that can't be told drops it itself once its time is up.
		await codes.withdraw(deviceId).catch(() => undefined);
	}
	codes.left();
}
