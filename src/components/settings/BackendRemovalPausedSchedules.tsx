import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { DureLoader } from "@/components/ui/dure-loader";
import { ErrorText } from "@/components/ui/error-text";
import { t } from "@/lib/i18n";
import { createScheduleClient } from "@/lib/ipc/dureSchedule";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import {
	readRemovalPausedSchedules,
	type RemovalPausedSnapshot,
	resumeRemovalPausedSchedules,
} from "@/lib/settings/removalPausedSchedules";

/** How often the row re-reads removal-paused schedules while Settings is open,
 * matching `BackendMessages` so changes from another window or CLI show up. */
const REREAD_MS = 15_000;

function canReadSchedules(kind: BackendStatus["kind"]): boolean {
	return kind === "current" || kind === "behind" || kind === "outdated";
}

/** State row for schedules paused by an earlier backend removal (#5213).
 * Reads directly from the backend so the row stays across restarts and windows
 * until the schedules are turned on again, and hides itself if the list cannot
 * be read. */
export function BackendRemovalPausedSchedules({
	backend,
}: {
	backend: BackendStatus;
}) {
	const readable = canReadSchedules(backend.kind);
	const client = useMemo(
		() => createScheduleClient({ profileId: backend.profileId }),
		[backend.profileId],
	);
	const [snapshot, setSnapshot] = useState<RemovalPausedSnapshot | null>(null);
	const [turningOn, setTurningOn] = useState(false);
	const [failed, setFailed] = useState(false);
	const mounted = useRef(true);
	const latest = useRef(0);
	const turningOnRef = useRef(false);

	const reload = useCallback(async () => {
		if (!readable || turningOnRef.current) return;
		const request = ++latest.current;
		const next = await readRemovalPausedSchedules(client);
		if (!mounted.current || request !== latest.current) return;
		setSnapshot(next);
		if (!next || next.schedules.length === 0) {
			setFailed(false);
		}
	}, [client, readable]);

	useEffect(() => {
		mounted.current = true;
		latest.current += 1;
		turningOnRef.current = false;
		setTurningOn(false);
		setSnapshot(null);
		setFailed(false);
		if (!readable) {
			return () => {
				mounted.current = false;
			};
		}
		void reload();
		const onFocus = () => void reload();
		window.addEventListener("focus", onFocus);
		const timer = setInterval(() => void reload(), REREAD_MS);
		return () => {
			mounted.current = false;
			window.removeEventListener("focus", onFocus);
			clearInterval(timer);
		};
	}, [readable, reload]);

	if (!readable || !snapshot || snapshot.schedules.length === 0) {
		return null;
	}

	const count = snapshot.schedules.length;
	const turnOn = async () => {
		if (turningOnRef.current) return;
		turningOnRef.current = true;
		setTurningOn(true);
		setFailed(false);
		const request = ++latest.current;
		try {
			const result = await resumeRemovalPausedSchedules(client, snapshot);
			if (!mounted.current || request !== latest.current) return;
			setSnapshot(result.snapshot);
			setFailed(result.failed);
		} finally {
			if (request === latest.current) {
				turningOnRef.current = false;
				if (mounted.current) setTurningOn(false);
			}
		}
	};

	return (
		<div
			className="flex flex-col gap-1.5"
			data-backend-paused-schedules={count}
		>
			<div className="flex items-start justify-between gap-3">
				<p className="min-w-0 text-xs text-foreground">
					{t(
						count === 1
							? "settings.backends.pausedByRemoval.one"
							: "settings.backends.pausedByRemoval.many",
						{ count },
					)}
				</p>
				<Button
					size="sm"
					variant="outline"
					className="shrink-0 aria-busy:pointer-events-none"
					aria-busy={turningOn}
					aria-disabled={turningOn}
					onClick={() => {
						if (!turningOn) void turnOn();
					}}
				>
					{turningOn && <DureLoader decorative />}
					{t("settings.backends.pausedByRemoval.action")}
				</Button>
			</div>
			{failed && (
				<ErrorText>{t("settings.backends.pausedByRemoval.failed")}</ErrorText>
			)}
		</div>
	);
}
