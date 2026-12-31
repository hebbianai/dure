import { useEffect, useEffectEvent, useMemo, useRef, useState } from "react";
import { record } from "@/lib/team/client/wireReaders";
import type { ServerAction, ServerCard, ServerOnce, ServerPreview, TeamMessage } from "@/lib/team/teamModel";

const HOUR = 3_600_000;
// The transport accepts up to one minute of clock difference. Until a
// preview supplies the server clock, allow for that much on a reopened card.
const CLOCK_SKEW = 60_000;
type Problem = "serverUpdate" | "serverChanged" | "serverUnavailable" | "noRoom" | "serverCheck" | "serverTakeBack";

function problem(error: unknown): Problem {
	switch (record(error)?.because) {
		case "server_update": return "serverUpdate";
		case "secret_not_sent": return "serverChanged";
		case "no_room": return "noRoom";
		default: return "serverUnavailable";
	}
}

interface Receipt {
	preview?: ServerPreview;
	problem?: Problem;
	busy?: boolean;
	/** Upper bound only. No assertion that the server has the value. */
	uncertainUntil?: number;
	offset?: number;
}

function receipt(preview: ServerPreview): Receipt {
	return { preview, offset: preview.nowMs - Date.now() };
}

/** Only another press can give again. A changed card starts over, but the
 * watch announcing an answer must never cancel a give or take-back. */
export function useServerOnce(
	exchange: ServerOnce | undefined, message: TeamMessage, agent: string | undefined,
	heard: readonly TeamMessage[] | undefined,
) {
	const { id, conversation, seq, ask } = message;
	const response = ask?.response;
	const fields = response?.kind === "secret" ? response : undefined;
	const { name, command, folder, label } = fields ?? {};
	const target = useMemo(() => {
		if (!exchange || !agent || !name || !command || !folder || !label) return;
		const card: ServerCard = { message: id, conversation, seq, agent, name, command, folder, label };
		return { call: (action: ServerAction, binding?: string) => exchange(card, action, binding), submissionId: crypto.randomUUID() };
	}, [exchange, agent, name, command, folder, label, id, conversation, seq]);
	const [state, set] = useState<Receipt & { target: typeof target }>();
	const counter = useRef(0);
	const reading = useRef<{ request: number; again: boolean } | undefined>(undefined);
	const [reads, refreshAgain] = useState(0);
	const active = state?.target === target ? state : undefined;
	const preview = active?.preview;
	const held = preview?.held;
	const until = active?.uncertainUntil ?? (held?.state === "held" ? held.untilMs : undefined);
	const [now, setNow] = useState(() => Date.now());
	const nowMs = now + (active?.offset ?? 0);
	const answer = ask?.settledBy && heard?.find((item) => item.seq === ask.settledBy);
	const value = answer ? answer.answers?.value : undefined;
	const settled = ask?.settledAtMs ?? (answer ? answer.createdAtMs : undefined);
	const answered = ask?.state === "answered" && !(value?.kind === "secret" && !value.given);
	const eligible = ask?.state === "open" || (answered && settled !== undefined
		&& settled + HOUR + CLOCK_SKEW > nowMs);

	const send = async (action: ServerAction, passive = false) => {
		if (!target || active?.busy || (!preview && !("inspect" in action))) return;
		if (passive && reading.current?.request === counter.current) {
			reading.current.again = true;
			return;
		}
		const request = ++counter.current;
		if (passive) reading.current = { request, again: false };
		const update = (next: Receipt) => {
			if (counter.current !== request) return;
			setNow(Date.now());
			set({ ...next, target });
		};
		// A snapshot taken before a delayed submission reserves its slot
		// cannot rule out delivery. Wait for a receipt or the server cutoff.
		const checked = (reply: ServerPreview, limit?: number) => {
			const uncertain = limit !== undefined && !reply.held && reply.nowMs <= limit - HOUR;
			update({
				...receipt(reply),
				uncertainUntil: uncertain ? limit : undefined,
				problem: uncertain && active?.problem === "serverTakeBack" ? "serverTakeBack"
					: limit !== undefined && !reply.held ? "serverCheck" : undefined,
			});
		};
		if (!passive) set({ ...active, target, busy: true });
		try {
			const reply = await target.call(action, preview?.binding);
			checked(reply, active?.uncertainUntil);
		} catch (error) {
			if (counter.current !== request) return;
			if ("takeBack" in action) {
				update({ ...active, problem: "serverTakeBack" });
			} else if ("give" in action && problem(error) === "serverUnavailable") {
				try {
					checked(await target.call({ inspect: {} }, preview?.binding), action.give.latestStartMs + HOUR);
				} catch {
					update({ ...active, uncertainUntil: action.give.latestStartMs + HOUR, problem: "serverCheck" });
				}
			} else if (until !== undefined) {
				update({ ...active, problem: active?.problem ?? "serverUnavailable" });
			} else {
				update({ problem: problem(error) });
			}
		} finally {
			if (reading.current?.request === request) {
				if (reading.current.again && counter.current === request) refreshAgain((n) => n + 1);
				reading.current = undefined;
			}
		}
	};

	const refresh = useEffectEvent((initial: boolean) => {
		if ((initial && eligible) || until !== undefined) void send({ inspect: {} }, true);
	});
	useEffect(() => () => { ++counter.current; }, [target]);
	useEffect(() => { refresh(true); }, [target, ask?.state, settled, reads]);
	useEffect(() => { refresh(false); }, [heard]);
	useEffect(() => {
		if (until === undefined) return;
		const read = () => {
			setNow(Date.now());
			refresh(false);
		};
		const remaining = until - (active?.offset ?? 0) - Date.now();
		const timer = window.setTimeout(read, Math.max(0, remaining) + 100);
		const admission = active?.uncertainUntil && remaining > HOUR
			? window.setTimeout(read, remaining - HOUR + 100) : undefined;
		window.addEventListener("focus", read);
		return () => {
			window.clearTimeout(timer);
			window.clearTimeout(admission);
			window.removeEventListener("focus", read);
		};
	}, [until, active?.offset, active?.uncertainUntil]);

	return {
		...active,
		nowMs,
		pending: !!target && eligible && !active,
		canRefresh: !!target && answered && !eligible && !active,
		give: async (value: string) => {
			if (target && preview?.ready && !active?.uncertainUntil) {
				// A minute for the login. The holder checks this cutoff under
				// its lock, so even a lost reply has a known latest expiry.
				const latestStartMs = Date.now() + (active?.offset ?? 0) + 60_000;
				await send({ give: { value, submissionId: target.submissionId, latestStartMs } });
			}
			return undefined;
		},
		takeBack: () => send({ takeBack: {} }),
		retry: () => send({ inspect: {} }),
	};
}
