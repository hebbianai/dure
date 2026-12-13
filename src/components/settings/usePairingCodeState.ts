import { useEffect, useState } from "react";
import { useDocumentVisible } from "@/components/common/useDocumentVisible";
import { hubDevices } from "@/lib/ipc";
import {
	clearMaintenanceLaneInterval,
	setMaintenanceLaneInterval,
} from "@/lib/scheduling/maintenanceLaneInterval";
import {
	codeEnded,
	momentNow,
	type PairingCode,
	type PairingCodeState,
	pairingCodeSettled,
	pairingCodeState,
} from "@/lib/settings/mobilePairing";

const READ_EVERY_MS = 2000;
const OPEN: PairingCodeState = { kind: "open" };

/**
 * What has become of the one-time code on screen, read from the device list
 * every two seconds while the window shows it, until the code ran out, its
 * phone connected, or that phone has been quiet for a while
 * ([`pairingCodeSettled`]). A read that fails keeps the last answer.
 */
export function usePairingCodeState(code: PairingCode | undefined): PairingCodeState {
	const [read, setRead] = useState<{
		deviceId: string;
		state: PairingCodeState;
		settled: boolean;
	}>();
	const visible = useDocumentVisible();
	const current = read && read.deviceId === code?.deviceId ? read : undefined;
	const state = current?.state ?? OPEN;
	const watching = visible && code?.endsAt !== undefined && !current?.settled;

	useEffect(() => {
		if (!watching || code === undefined) return;
		let alive = true;
		let reading = false;
		const look = async () => {
			if (reading) return;
			reading = true;
			// Before the list is read: a list read after the code ended holds
			// every phone that redeemed it.
			const ended = codeEnded(code, momentNow());
			try {
				const devices = await hubDevices();
				if (alive) {
					const next = pairingCodeState(code, devices, ended);
					setRead({
						deviceId: code.deviceId,
						state: next,
						settled: pairingCodeSettled(next, Date.now()),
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
	}, [watching, code]);

	return state;
}
