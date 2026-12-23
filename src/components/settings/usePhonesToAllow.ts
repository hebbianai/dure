import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useDocumentVisible } from "@/components/common/useDocumentVisible";
import { hubDevices } from "@/lib/ipc/system";
import {
	clearMaintenanceLaneInterval,
	setMaintenanceLaneInterval,
} from "@/lib/scheduling/maintenanceLaneInterval";
import { onAskAboutPhone, type PhoneToAllow } from "@/lib/settings/settingsBus";

/** A person who has just paired a phone looks at the window: soon enough. */
const READ_EVERY_MS = 5_000;
const NONE: readonly PhoneToAllow[] = [];

/** The paired phones to ask the person about, in the order they were paired,
 *  while `asking`: the main window asks. Those are the phones the person has
 *  given no answer about, and first the one they asked for in Settings. Read
 *  while the window is on screen. A read that fails keeps what the last one
 *  said.
 *
 *  A phone of a server is asked about only when the person asks for it: reading
 *  the servers' phones takes a connection to each. */
export function usePhonesToAllow(asking: boolean) {
	const [refused, setRefused] = useState(NONE);
	const [wanted, setWanted] = useState<string>();
	const [onServer, setOnServer] = useState<PhoneToAllow>();
	const watching = useDocumentVisible() && asking;
	const reads = useRef(0);
	const read = useCallback(async () => {
		reads.current += 1;
		const mine = reads.current;
		const devices = await hubDevices().catch(() => undefined);
		// A list read before the person answered comes too late.
		if (!devices || mine !== reads.current) return;
		const waiting = devices.filter((device) => device.answers_allowed === false);
		setRefused((before) => (JSON.stringify(before) === JSON.stringify(waiting) ? before : waiting));
	}, []);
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
	useEffect(() => {
		if (!asking) return;
		return onAskAboutPhone((phone) => {
			setOnServer(phone.server && phone);
			if (phone.server) return;
			setWanted(phone.device_id);
			void read();
		});
	}, [asking, read]);
	const phones = useMemo(() => {
		if (!asking) return NONE;
		const first = refused.filter((phone) => phone.device_id === wanted);
		return [
			...(onServer ? [onServer] : []),
			...first,
			...refused.filter((phone) => phone.device_id !== wanted && !phone.answers_declined),
		];
	}, [asking, refused, wanted, onServer]);
	// Another may have been asked about while a server took its time.
	const takeOff = useCallback(
		(phone: PhoneToAllow) =>
			setOnServer((now) =>
				now?.device_id === phone.device_id &&
				now.server?.profileId === phone.server?.profileId
					? undefined
					: now,
			),
		[],
	);
	const answered = useCallback(
		async (phone: PhoneToAllow) => {
			if (phone.server) return takeOff(phone);
			const deviceId = phone.device_id;
			// Off the card at once, whatever becomes of the next read.
			setRefused((before) => before.filter((phone) => phone.device_id !== deviceId));
			setWanted((now) => (now === deviceId ? undefined : now));
			return read();
		},
		[read, takeOff],
	);
	/** The answer didn't get through: the phone may be gone. A server's phone is
	 *  asked about again from Settings, which then reads the server. */
	const failed = useCallback(
		async (phone: PhoneToAllow) => (phone.server ? takeOff(phone) : read()),
		[read, takeOff],
	);
	return { phones, answered, failed };
}
