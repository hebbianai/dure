import { useEffect, useEffectEvent, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { createValueStore } from "@/lib/state/broadcast";
import { readTeamError } from "@/lib/team/client/contract";
import { record } from "@/lib/team/client/wireReaders";
import type { ServerAction, ServerCard } from "@/lib/team/direct/serverSecret";
import type { GivenSecret, ServerPreview, TeamOutcome, TeamChannelsActions, TeamMessage } from "@/lib/team/teamModel";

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

function deadline(receipt?: Receipt) {
	const held = receipt?.preview?.held;
	return receipt?.uncertainUntil ?? (held?.state === "held" ? held.untilMs : undefined);
}

interface Request {
	passive: boolean;
	again?: () => void;
}

function delivery() {
	return {
		receipt: createValueStore<Receipt | undefined>(undefined),
		submissionId: crypto.randomUUID(),
		request: undefined as Request | undefined,
		timer: undefined as number | undefined,
	};
}

// Only active deliveries outlive the card in this window. The key names
// the exact request and profile. The native binding still gates every call.
const pending = new Map<string, ReturnType<typeof delivery>>();
const empty = createValueStore<Receipt | undefined>(undefined);

function remember(key: string, current: ReturnType<typeof delivery>, until?: number, offset = 0) {
	window.clearTimeout(current.timer);
	if (until === undefined || until <= Date.now() + offset) {
		if (pending.get(key) === current) pending.delete(key);
		return;
	}
	pending.set(key, current);
	current.timer = window.setTimeout(() => remember(key, current), Math.min(HOUR + CLOCK_SKEW, until - offset - Date.now()));
}

/** Only another press can give again. A changed card starts over, but the
 * watch announcing an answer must never cancel a give or take-back. */
export function useServerOnce(
	server: TeamChannelsActions["serverOnce"], message: TeamMessage, agent: string | undefined,
	heard: readonly TeamMessage[] | undefined,
) {
	const { id, conversation, seq, ask } = message;
	const response = ask?.response;
	const fields = response?.kind === "secret" ? response : undefined;
	const { name, command, folder, label } = fields ?? {};
	const target = useMemo(() => {
		if (!server || !agent || !name || !command || !folder || !label) return;
		const card: ServerCard = { message: id, conversation, seq, agent, name, command, folder, label };
		const key = JSON.stringify([server.profile, card]);
		return {
			key,
			current: pending.get(key) ?? delivery(),
			call: (action: ServerAction, binding?: string) => server.exchange(card, action, binding),
		};
	}, [server, agent, name, command, folder, label, id, conversation, seq]);
	const store = target?.current.receipt ?? empty;
	const active = useSyncExternalStore(store.subscribe, store.get);
	const [reads, refreshAgain] = useState(0);
	const preview = active?.preview;
	const until = deadline(active);
	const [now, setNow] = useState(() => Date.now());
	const nowMs = now + (active?.offset ?? 0);
	const answer = ask?.settledBy && heard?.find((item) => item.seq === ask.settledBy);
	const value = answer ? answer.answers?.value : undefined;
	const settled = ask?.settledAtMs ?? (answer ? answer.createdAtMs : undefined);
	const answered = ask?.state === "answered" && !(value?.kind === "secret" && !value.given);
	const eligible = ask?.state === "open" || (answered && settled !== undefined
		&& settled + HOUR + CLOCK_SKEW > nowMs);

	const send = async (action: ServerAction, passive = false): Promise<TeamOutcome | undefined> => {
		if (!target || store.get()?.busy || (!preview && !("inspect" in action))) return;
		const { current, key } = target;
		// Reopening shares an inspection already under way. Its reply may
		// be the last one to reach us before the server goes offline.
		if (passive && current.request?.passive) {
			current.request.again = () => refreshAgain((n) => n + 1);
			return;
		}
		const request: Request = { passive };
		current.request = request;
		const update = (next: Receipt) => {
			if (current.request !== request) return;
			setNow(Date.now());
			if (pending.get(key) === current) remember(key, current, deadline(next), next.offset);
			store.set(next);
		};
		// A snapshot taken before a delayed submission reserves its slot
		// cannot rule out delivery. Wait for a receipt or the server cutoff.
		const checked = (reply: ServerPreview, limit?: number) => {
			const uncertain = limit !== undefined && !reply.held && reply.nowMs <= limit - HOUR;
			update({
				...receipt(reply.notice || !preview?.notice ? reply : { ...reply, notice: preview.notice }),
				uncertainUntil: uncertain ? limit : undefined,
				problem: uncertain && active?.problem === "serverTakeBack" ? "serverTakeBack"
					: limit !== undefined && !reply.held ? "serverCheck" : undefined,
			});
		};
		if (!("inspect" in action)) remember(key, current, "give" in action ? action.give.latestStartMs + HOUR : until, active?.offset);
		if (!passive) store.set({ ...active, busy: true });
		try {
			const reply = await target.call(action, preview?.binding);
			checked(reply, active?.uncertainUntil);
		} catch (error) {
			if (current.request !== request) return;
			const notice = readTeamError(error).refused;
			if ("give" in action && notice.reason.startsWith("hosting.kept_")) {
				if (notice.reason === "hosting.kept_moved") update({ problem: "serverChanged" });
				else update({ ...active, busy: false });
				return { taken: false, notice };
			}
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
			if (current.request === request) {
				current.request = undefined;
				const held = store.get()?.preview?.held;
				if (!held || held.state === "held") request.again?.();
			}
		}
	};

	const refresh = useEffectEvent((initial: boolean) => {
		if ((initial && eligible) || until !== undefined) void send({ inspect: {} }, true);
	});
	useEffect(() => { refresh(true); }, [target, ask?.state, settled, reads]);
	const previous = useRef(heard);
	useEffect(() => {
		if (previous.current !== heard) refresh(false);
		previous.current = heard;
	}, [heard]);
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
		give: async (value: GivenSecret) => {
			if (target && preview?.ready && !active?.uncertainUntil) {
				// A minute for the login. The holder checks this cutoff under
				// its lock, so even a lost reply has a known latest expiry.
				const latestStartMs = Date.now() + (active?.offset ?? 0) + 60_000;
				return send({ give: { value, submissionId: target.current.submissionId, latestStartMs } });
			}
			return undefined;
		},
		takeBack: () => send({ takeBack: {} }),
		retry: () => send({ inspect: {} }),
	};
}
