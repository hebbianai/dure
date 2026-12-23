import { useCallback, useEffect, useState } from "react";
import { useDocumentVisible } from "@/components/common/useDocumentVisible";
import { hubDevices, type PairedDevice } from "@/lib/ipc/system";
import {
	clearMaintenanceLaneInterval,
	setMaintenanceLaneInterval,
} from "@/lib/scheduling/maintenanceLaneInterval";

/** A person who has just paired a phone looks at the window: soon enough. */
const READ_EVERY_MS = 5_000;
const NONE: readonly PairedDevice[] = [];

/** The paired phones the person has not allowed to answer for them, in the
 *  order they were paired, while `asking`: the main window asks. Read while
 *  the window is on screen. A read that fails keeps what the last one said. */
export function usePhonesToAllow(asking: boolean) {
	const [phones, setPhones] = useState(NONE);
	const watching = useDocumentVisible() && asking;
	const read = useCallback(
		() =>
			hubDevices().then(
				(devices) => {
					const waiting = devices.filter((device) => device.answers_allowed === false);
					setPhones((before) =>
						JSON.stringify(before) === JSON.stringify(waiting) ? before : waiting,
					);
				},
				() => {},
			),
		[],
	);
	useEffect(() => {
		if (!watching) return;
		// One at a time: a slow answer is not asked for again.
		let reading = false;
		const next = () => {
			if (reading) return;
			reading = true;
			void read().finally(() => {
				reading = false;
			});
		};
		next();
		const timer = setMaintenanceLaneInterval(next, READ_EVERY_MS, "phones-to-allow");
		return () => clearMaintenanceLaneInterval(timer);
	}, [watching, read]);
	return { phones: asking ? phones : NONE, read };
}
