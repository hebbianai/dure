import { useEffect, useState } from "react";
import { useDocumentVisible } from "@/components/common/useDocumentVisible";
import { hubDevices } from "@/lib/ipc";
import {
	clearMaintenanceLaneInterval,
	setMaintenanceLaneInterval,
} from "@/lib/scheduling/maintenanceLaneInterval";
import {
	type PairingCode,
	type PairingCodeState,
	pairingCodeState,
} from "@/lib/settings/mobilePairing";

const READ_EVERY_MS = 2000;
const OPEN: PairingCodeState = { kind: "open" };

/**
 * What has become of the code on screen, read from the device list until
 * nothing about it can change any more. A read that fails keeps the last
 * answer: the next one is two seconds away.
 */
export function usePairingCodeState(code: PairingCode | undefined): PairingCodeState {
	const [read, setRead] = useState<{ deviceId: string; state: PairingCodeState }>();
	const visible = useDocumentVisible();
	const deviceId = code?.deviceId;
	const until = code?.redeemableUntilMs;
	const state = read && read.deviceId === deviceId ? read.state : OPEN;
	const watching =
		visible && until !== undefined && state.kind !== "expired" && state.kind !== "paired";

	useEffect(() => {
		if (!watching || deviceId === undefined) return;
		let alive = true;
		let reading = false;
		const look = async () => {
			if (reading) return;
			reading = true;
			// Before the list is read: a list read after the code ended holds
			// every phone that redeemed it.
			const askedMs = Date.now();
			try {
				const devices = await hubDevices();
				if (alive) {
					setRead({
						deviceId,
						state: pairingCodeState({ deviceId, redeemableUntilMs: until }, devices, askedMs),
					});
				}
			} catch {
				// The page reports a list it cannot read when it shows the list.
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
	}, [watching, deviceId, until]);

	return state;
}
