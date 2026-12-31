import { useEffect, useMemo, useRef, useState } from "react";
import { record } from "@/lib/team/client/wireReaders";
import type { ServerAction, ServerCard, ServerOnce, ServerPreview, TeamMessage } from "@/lib/team/teamModel";

type Problem = "serverUpdate" | "serverChanged" | "serverCheck" | "serverTakeBack";

function problem(error: unknown): Problem {
	switch (record(error)?.because) {
		case "server_update": return "serverUpdate";
		case "server_changed": return "serverChanged";
		default: return "serverCheck";
	}
}

/** Each new card or destination starts with an empty field and an inspection.
 * A missing receipt permits only a read. Only another press can give again. */
export function useServerOnce(exchange: ServerOnce | undefined, message: TeamMessage, agent: string | undefined) {
	const { id, conversation, seq, ask } = message;
	const response = ask?.response;
	const fields = response?.kind === "secret" ? response : undefined;
	const { name, command, folder, label } = fields ?? {};
	const target = useMemo(() => {
		if (!exchange || !agent || !name || !command || !folder || !label) return;
		const card: ServerCard = { message: id, conversation, seq, agent, name, command, folder, label };
		return { call: (action: ServerAction, binding?: string) => exchange(card, action, binding), submissionId: crypto.randomUUID() };
	}, [exchange, agent, name, command, folder, label, id, conversation, seq]);
	const [state, set] = useState<{ target: typeof target; preview?: ServerPreview; problem?: Problem; busy?: boolean }>();
	const counter = useRef(0);
	const active = state?.target === target ? state : undefined;
	const preview = active?.preview;

	useEffect(() => {
		if (!target || ask?.state === "withdrawn" || ask?.state === "passed") return;
		const request = ++counter.current;
		void target.call({ inspect: {} }).then(
			(preview) => { if (counter.current === request) set({ target, preview }); },
			(error) => { if (counter.current === request) set({ target, problem: problem(error) }); },
		);
		return () => { ++counter.current; };
	}, [target, ask?.state]);

	const send = async (action: ServerAction) => {
		if (!target || active?.busy || (!preview && !("inspect" in action))) return;
		const request = ++counter.current;
		set({ target, preview, busy: true });
		try {
			const reply = await target.call(action, preview?.binding);
			if (counter.current === request) set({ target, preview: reply });
		} catch (error) {
			if (counter.current !== request) return;
			if ("takeBack" in action) {
				set({ target, preview, problem: "serverTakeBack" });
				return;
			}
			if ("give" in action) {
				try {
					const checked = await target.call({ inspect: {} }, preview?.binding);
					if (counter.current === request) set({ target, preview: checked, problem: checked.ready ? "serverCheck" : undefined });
					return;
				} catch (failure) {
					error = failure;
				}
			}
			if (counter.current === request) set({ target, problem: problem(error) });
		}
	};
	return {
		...active,
		pending: !!target && !active,
		give: async (value: string) => {
			if (target && preview?.ready) await send({ give: { value, submissionId: target.submissionId } });
			return undefined;
		},
		takeBack: () => send({ takeBack: {} }),
		retry: () => send({ inspect: {} }),
	};
}
