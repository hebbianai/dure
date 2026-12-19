import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { followHostAlertChoices } from "@/lib/hub/hostAlertChoices";
import type { HubAlertRules } from "@/lib/ipc/system";
import { useStore } from "@/store";

type StoreState = ReturnType<typeof useStore.getState>;

const SERVER = "ssh-build";
const OTHER = "ssh-other";

const initial = useStore.getState();

function setPrefs(prefs: Partial<StoreState["notifyPrefs"]>) {
	useStore.setState({
		notifyPrefs: { ...useStore.getState().notifyPrefs, ...prefs },
	});
}

const settled = () => vi.advanceTimersByTimeAsync(0);

beforeEach(() => {
	vi.useFakeTimers();
	vi.spyOn(console, "warn").mockImplementation(() => {});
	setPrefs({ enabled: true, agentMessage: true, managedAgentDone: false });
});

afterEach(() => {
	vi.useRealTimers();
	vi.restoreAllMocks();
	useStore.setState({
		agents: initial.agents,
		notifyPrefs: initial.notifyPrefs,
	});
});

describe("followHostAlertChoices", () => {
	it("tells a Host the rules as its connection opens", async () => {
		const send = vi.fn(async () => {});
		const choices = followHostAlertChoices(send);
		expect(send).not.toHaveBeenCalled();
		choices.opened(SERVER);
		await settled();
		expect(send.mock.calls).toEqual([
			[SERVER, { managedAgentDone: false, agentMessages: true }],
		]);
		choices.stop();
	});

	it("tells each Host what changed, while its connection is open", async () => {
		const send = vi.fn(async (_to: string, _choices: HubAlertRules) => {});
		const choices = followHostAlertChoices(send);
		choices.opened(SERVER);
		choices.opened(OTHER);
		await settled();
		send.mockClear();

		// What changes no rule is not told.
		useStore.setState({ agents: [...useStore.getState().agents] });
		setPrefs({ managedAgentDone: false });
		await settled();
		expect(send).not.toHaveBeenCalled();

		choices.withdraw(OTHER);
		setPrefs({ managedAgentDone: true });
		await settled();
		expect(send.mock.calls.map(([to]) => to)).toEqual([SERVER]);

		// Another computer may have told it otherwise meanwhile.
		choices.opened(OTHER);
		await settled();
		expect(send.mock.calls.map(([to]) => to)).toEqual([SERVER, OTHER]);

		choices.stop();
		send.mockClear();
		setPrefs({ managedAgentDone: false });
		await settled();
		expect(send).not.toHaveBeenCalled();
	});

	it("sends one at a time, so the last choice is the one that stays", async () => {
		const answers: (() => void)[] = [];
		const send = vi.fn(
			(_to: string, _choices: HubAlertRules) =>
				new Promise<void>((resolve) => answers.push(resolve)),
		);
		const choices = followHostAlertChoices(send);
		choices.opened(SERVER);
		setPrefs({ agentMessage: false });
		setPrefs({ managedAgentDone: true });
		await settled();
		expect(send).toHaveBeenCalledTimes(1);
		answers.shift()?.();
		await settled();
		expect(send).toHaveBeenCalledTimes(2);
		expect(send.mock.calls[1][1]).toEqual({ managedAgentDone: true, agentMessages: false });
		answers.shift()?.();
		await settled();
		expect(send).toHaveBeenCalledTimes(2);
		choices.stop();
	});

	it("tells a choice taken back again when the last answer was lost", async () => {
		// What the Host follows: it takes each one, also when its answer is lost.
		let follows: boolean | undefined;
		let answers = true;
		const send = vi.fn(async (_to: string, rules: HubAlertRules) => {
			follows = rules.managedAgentDone;
			if (!answers) throw "backend_transport_timeout";
		});
		const choices = followHostAlertChoices(send);
		choices.opened(SERVER);
		await settled();
		answers = false;
		setPrefs({ managedAgentDone: true });
		await settled();
		expect(follows).toBe(true);
		answers = true;
		setPrefs({ managedAgentDone: false });
		await settled();
		expect(follows).toBe(false);
		choices.stop();
	});

	it("tries a Host again that could not be told, until its connection ends", async () => {
		const send = vi
			.fn(async (_to: string, _choices: HubAlertRules) => {})
			.mockRejectedValueOnce("phone_hub_not_hosted");
		const choices = followHostAlertChoices(send);
		choices.opened(SERVER);
		await settled();
		expect(send).toHaveBeenCalledTimes(1);
		await vi.advanceTimersByTimeAsync(1_000);
		expect(send).toHaveBeenCalledTimes(2);

		send.mockRejectedValue("backend_transport_unavailable");
		setPrefs({ managedAgentDone: true });
		await settled();
		expect(send).toHaveBeenCalledTimes(3);
		choices.withdraw(SERVER);
		await vi.advanceTimersByTimeAsync(10 * 60_000);
		expect(send).toHaveBeenCalledTimes(3);
		choices.stop();
	});
});
