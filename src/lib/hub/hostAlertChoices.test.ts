import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { followHostAlertChoices } from "@/lib/hub/hostAlertChoices";
import type { HostAlertChoices } from "@/lib/ipc/system";
import { useStore } from "@/store";

type StoreState = ReturnType<typeof useStore.getState>;

const SERVER = "ssh-build";
const OTHER = "ssh-other";

const initial = useStore.getState();

/** Agents by id, each with the backend profile it runs on and its mute. */
function withAgents(agents: Record<string, { on?: string; muted?: true }>) {
	useStore.setState({
		agents: Object.entries(agents).map(([id, { on, muted }]) => ({
			id,
			sessionId: `s.${id}`,
			...(muted ? { notificationsMuted: muted } : {}),
			...(on
				? {
						runtimeBinding: {
							runtime: "hmux_managed_v1",
							source: "ssh",
							backendProfileId: on,
						},
					}
				: {}),
		})) as unknown as StoreState["agents"],
	});
}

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
	it("tells a Host the rules and its own muted agents as its connection opens", async () => {
		withAgents({
			"agent-b": { on: SERVER, muted: true },
			"agent-a": { on: SERVER, muted: true },
			"agent-loud": { on: SERVER },
			"agent-other": { on: OTHER, muted: true },
			"agent-here": { muted: true },
		});
		const send = vi.fn(async () => {});
		const choices = followHostAlertChoices(send);
		expect(send).not.toHaveBeenCalled();
		choices.opened(SERVER);
		await settled();
		expect(send.mock.calls).toEqual([
			[
				SERVER,
				{
					managedAgentDone: false,
					agentMessages: true,
					muted: ["agent-a", "agent-b"],
				},
			],
		]);
		choices.stop();
	});

	it("tells each Host only what changed for it, while its connection is open", async () => {
		withAgents({ "agent-1": { on: SERVER }, "agent-2": { on: OTHER } });
		const send = vi.fn(async (_to: string, _choices: HostAlertChoices) => {});
		const choices = followHostAlertChoices(send);
		choices.opened(SERVER);
		choices.opened(OTHER);
		await settled();
		send.mockClear();

		withAgents({
			"agent-1": { on: SERVER, muted: true },
			"agent-2": { on: OTHER },
		});
		await settled();
		expect(send.mock.calls.map(([to, { muted }]) => [to, muted])).toEqual([
			[SERVER, ["agent-1"]],
		]);

		choices.withdraw(OTHER);
		send.mockClear();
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
		withAgents({ "agent-1": { on: SERVER } });
		const answers: (() => void)[] = [];
		const send = vi.fn(
			(_to: string, _choices: HostAlertChoices) =>
				new Promise<void>((resolve) => answers.push(resolve)),
		);
		const choices = followHostAlertChoices(send);
		choices.opened(SERVER);
		withAgents({ "agent-1": { on: SERVER, muted: true } });
		setPrefs({ managedAgentDone: true });
		await settled();
		expect(send).toHaveBeenCalledTimes(1);
		answers.shift()?.();
		await settled();
		expect(send).toHaveBeenCalledTimes(2);
		expect(send.mock.calls[1][1]).toEqual({
			managedAgentDone: true,
			agentMessages: true,
			muted: ["agent-1"],
		});
		answers.shift()?.();
		await settled();
		expect(send).toHaveBeenCalledTimes(2);
		choices.stop();
	});

	it("tells a choice taken back again when the last answer was lost", async () => {
		withAgents({ "agent-1": { on: SERVER } });
		// What the Host follows: it takes each one, also when its answer is lost.
		let follows: readonly string[] = [];
		let answers = true;
		const send = vi.fn(async (_to: string, choices: HostAlertChoices) => {
			follows = choices.muted;
			if (!answers) throw "backend_transport_timeout";
		});
		const choices = followHostAlertChoices(send);
		choices.opened(SERVER);
		await settled();
		answers = false;
		withAgents({ "agent-1": { on: SERVER, muted: true } });
		await settled();
		expect(follows).toEqual(["agent-1"]);
		answers = true;
		withAgents({ "agent-1": { on: SERVER } });
		await settled();
		expect(follows).toEqual([]);
		choices.stop();
	});

	it("tries a Host again that could not be told, until its connection ends", async () => {
		withAgents({ "agent-1": { on: SERVER, muted: true } });
		const send = vi
			.fn(async (_to: string, _choices: HostAlertChoices) => {})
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
