/**
 * The account sheet's other provider (#2857), for `accounts.html`:
 * `&state=move|moveClaude|moveConfirm|moveConfirmDefault|moveWaits|movePlan|moveEnded|moveUnread`.
 */
import type { AccountSheetModel } from "../src/accountSwitchView";
import type { ProviderMoveOffer } from "../src/providerMoveWire";
import type { SessionAccountChoice } from "../src/sessionAccountWire";

type ReadyStage = Extract<AccountSheetModel["stage"], { kind: "ready" }>;

const full = (id: string, current: boolean, resets_in: string): SessionAccountChoice => ({
	account_id: `acct-${id}`,
	label: id,
	current,
	pending: false,
	usage: { used_percent: 100, window: "weekly", resets_in },
	agent_ran: true,
});
const ready = (id: string, current = false): SessionAccountChoice => ({
	...full(id, current, "4d 3h"),
	usage: { used_percent: 23, window: "weekly", resets_in: "4d 3h" },
});

const toCodex: ProviderMoveOffer = {
	agent_id: "agent-review",
	from_provider: "claude",
	to_provider: "codex",
	after: "goes_on",
	logins: [
		{ selectable: true, usage: { used_percent: 8, window: "five_hour", resets_in: "3h 10m" } },
		{ account_id: "codex-work", label: "work", selectable: true, usage: { used_percent: 31, window: "weekly", resets_in: "5d 2h" } },
		{ account_id: "codex-spare", label: "spare", selectable: false, reason: "signed_out", signed_out: { last_seen: "login_refused" } },
		{ account_id: "codex-personal", label: "personal", selectable: false, reason: "outside_project", outside_project: "cedar" },
	],
};
const toClaude: ProviderMoveOffer = {
	...toCodex,
	from_provider: "codex",
	to_provider: "claude",
	logins: [{ account_id: "acct-work", label: "work", selectable: true, usage: { used_percent: 23, window: "weekly", resets_in: "4d 3h" } }],
};

/** The sheet of `state`, or nothing for a state of the accounts alone. */
export function providerMoveState(state: string | null, computer: string): AccountSheetModel | undefined {
	const claude = (stage: Partial<ReadyStage>, accounts = [full("work", true, "2d 4h"), full("home", false, "1d 6h")]): AccountSheetModel => ({
		session: "claude-review",
		computer,
		provider: "claude",
		stage: { kind: "ready", accounts, ...stage },
	});
	const offer = (change: Partial<ProviderMoveOffer> = {}) => ({ kind: "offer", offer: { ...toCodex, ...change } }) as const;
	switch (state) {
		case "move":
			return claude({ move: offer() });
		case "moveClaude":
			return {
				session: "codex-review",
				computer,
				provider: "codex",
				stage: {
					kind: "ready",
					accounts: [full("work", true, "2d 4h")],
					move: { kind: "offer", offer: toClaude },
					moveConfirm: toClaude.logins[0],
				},
			};
		case "moveConfirm":
			return claude({ move: offer(), moveConfirm: toCodex.logins[1] });
		case "moveConfirmDefault":
			return claude({ move: offer(), moveConfirm: toCodex.logins[0] });
		case "moveWaits":
			return claude({ move: offer({ after: "when_turn_ends", waiting: { change_id: "change-1", account_id: "codex-work" } }) }, [ready("work", true), ready("home")]);
		case "movePlan":
			return claude({ move: offer({ held: "plan", logins: [] }) }, [ready("work", true), ready("home")]);
		case "moveEnded":
			return claude({ move: offer({ ended: document.documentElement.lang === "ko" ? "하루가 지나도 에이전트가 계속 작업 중이었습니다." : "The agent was still working a day later." }) });
		case "moveUnread":
			return claude({ move: { kind: "failed" } });
		default:
			return undefined;
	}
}
