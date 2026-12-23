import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
	renameAgentDisplayName,
	suggestAgentDisplayName,
} from "@/lib/agents/agentDisplayNameState";
import {
	AGENT_NAME_RETRY_MS,
	type AgentNameSync,
	installAgentNameSync,
} from "@/lib/agents/agentNameSync";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import type { AgentNameChangeV1 } from "@/lib/ipc/dureAgentManager";
import { t } from "@/lib/i18n";
import { showErrorToast } from "@/lib/toast";
import { chosenAgentTitle, resolveAgentPaneTitle } from "@/lib/workspace/pane/paneTitle";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";

vi.mock("@/lib/toast", () => ({ showErrorToast: vi.fn() }));

const ID = "agent-1";
const RUN_NAME = "claude-1";
const initialAgents = useStore.getState().agents;

const unreachable = new DureBackendRequestError("backend_transport_unreachable", "down", {
	kind: "transport",
});
const unknownAgent = new DureBackendRequestError("agent_name_agent_not_found", "unknown", {
	kind: "operation",
	disposition: "terminal",
});

const requestInvalid = new DureBackendRequestError("backend_request_invalid", "invalid", {
	kind: "operation",
	disposition: "terminal",
});

/** The `agent_name.set` body v0.3.28 decodes: a name that is text, and no
 * field it doesn't know. */
function takenByOlder(change: AgentNameChangeV1): boolean {
	return (
		typeof change.name === "string" &&
		Object.keys(change).every((key) => ["agentId", "name", "caller", "by"].includes(key))
	);
}

/** A backend that keeps the Agent's name as the real one does (`agent_name.rs`). */
class Backend {
	given: { name: string; by: "person" | "agent" } | undefined;
	/** The Agent's Run was given its name. */
	runNamed = false;
	failure: unknown;
	/** A Dure from before a name could be taken back (v0.3.28). */
	predates = false;
	changes: AgentNameChangeV1[] = [];

	get called(): string | null {
		return this.given?.name ?? (this.runNamed ? RUN_NAME : null);
	}
	set = async (_profile: string, change: AgentNameChangeV1) => {
		this.changes.push(change);
		if (this.failure) throw this.failure;
		if (this.predates && !takenByOlder(change)) throw requestInvalid;
		const stands = change.initial
			? this.given !== undefined
			: change.by === "agent" && this.given?.by === "person";
		if (!stands) {
			this.given =
				change.name === null
					? undefined
					: { name: change.name, by: change.by ?? "person" };
		}
		return this.called;
	};
}

let backend: Backend;
let sync: AgentNameSync | undefined;

const agent = () => useStore.getState().agents[0];
const title = () => chosenAgentTitle(agent());
const settle = () => vi.advanceTimersByTimeAsync(0);

/** The app starts with this record of the Agent. */
function start(record: Partial<Agent> = {}) {
	sync?.stop();
	useStore.setState({
		agents: [managedAgentFixture({ id: ID, name: RUN_NAME, ...record })],
	});
	sync = installAgentNameSync(backend.set);
}

/** The app reads what the backend calls the Agent, as at its start and after
 * each change the backend announces. */
async function read() {
	sync?.ask([ID])(new Map([[ID, backend.called]]));
	await settle();
}

describe("agent name sync", () => {
	beforeEach(() => {
		vi.useFakeTimers();
		backend = new Backend();
		vi.mocked(showErrorToast).mockClear();
	});
	afterEach(() => {
		sync?.stop();
		sync = undefined;
		useStore.setState({ agents: initialAgents });
		vi.useRealTimers();
	});

	it("shows a name given elsewhere, and drops one taken back elsewhere", async () => {
		start();
		await read();
		expect(title()).toBeUndefined();
		backend.given = { name: "서버 메시지", by: "agent" };
		await read();
		expect(title()).toBe("서버 메시지");
		backend.given = undefined;
		await read();
		expect(title()).toBeUndefined();
		expect(backend.changes).toEqual([]);
	});

	it("tells the backend a name given here, and that it was taken back", async () => {
		start();
		await read();
		renameAgentDisplayName(ID, "Phone messages");
		await settle();
		renameAgentDisplayName(ID, "");
		await settle();
		expect(backend.changes).toEqual([
			{ agentId: ID, name: "Phone messages" },
			{ agentId: ID, name: null },
		]);
		expect(title()).toBeUndefined();
	});

	it("titles an Agent by the name its Run was given, also once a name is taken back", async () => {
		backend.runNamed = true;
		start();
		await read();
		expect(title()).toBe(RUN_NAME);
		renameAgentDisplayName(ID, "Phone messages");
		await settle();
		renameAgentDisplayName(ID, "");
		await settle();
		expect(title()).toBe(RUN_NAME);
		expect(backend.given).toBeUndefined();
	});

	it("shows a Run's name longer than one can be given, and tells nobody", async () => {
		const name = "a".repeat(64);
		start({ name });
		sync?.ask([ID])(new Map([[ID, name]]));
		await settle();
		expect(title()).toBe(name);
		expect(backend.changes).toEqual([]);
	});

	it("takes a title Dure made up for the person's once they give it", async () => {
		start();
		await read();
		suggestAgentDisplayName(ID, "Fix the login");
		await settle();
		renameAgentDisplayName(ID, "Login");
		await settle();
		renameAgentDisplayName(ID, "Fix the login");
		await settle();
		expect(title()).toBe("Fix the login");
		expect(backend.given).toEqual({ name: "Fix the login", by: "person" });
	});

	it("keeps a name a backend put back to an older Dure can't clear, and says so once", async () => {
		start();
		await read();
		renameAgentDisplayName(ID, "Phone messages");
		await settle();
		backend.predates = true;
		renameAgentDisplayName(ID, "");
		await vi.advanceTimersByTimeAsync(3 * AGENT_NAME_RETRY_MS);
		expect([title(), backend.called]).toEqual(["Phone messages", "Phone messages"]);
		expect(backend.changes.slice(1)).toEqual([{ agentId: ID, name: null }]);
		expect(vi.mocked(showErrorToast).mock.calls).toEqual([
			[t("agents.clearName.backendOutdated")],
		]);
		// It still takes another name.
		renameAgentDisplayName(ID, "Release");
		await settle();
		expect([title(), backend.called]).toEqual(["Release", "Release"]);
	});

	it("lets go of a name cleared before an older backend ever held it", async () => {
		start({ displayName: "Login" });
		backend.failure = unreachable;
		await read();
		backend.failure = undefined;
		backend.predates = true;
		renameAgentDisplayName(ID, "");
		await vi.advanceTimersByTimeAsync(3 * AGENT_NAME_RETRY_MS);
		expect(backend.changes.filter(({ name }) => name === null)).toHaveLength(1);
		expect(agent().displayName).toBeUndefined();
		expect(showErrorToast).not.toHaveBeenCalled();
	});

	it("drops an initial name an older backend refuses, without a word or a retry", async () => {
		backend.predates = true;
		start({ displayName: "Login" });
		await read();
		await vi.advanceTimersByTimeAsync(3 * AGENT_NAME_RETRY_MS);
		expect(backend.changes).toEqual([{ agentId: ID, name: "Login", initial: true }]);
		expect(title()).toBe("Login");
		expect(showErrorToast).not.toHaveBeenCalled();
	});

	it("titles a scheduled Run by its schedule until that is gone, and tells nobody", async () => {
		const name = "scheduled-aaaaaaaaaaaa";
		start({ name });
		const original = resolveAgentPaneTitle({ agent: agent() });
		const says = (schedules: [string, string][]) =>
			sync?.ask([ID])(new Map([[ID, null]]), new Map(schedules));
		says([[ID, "Morning triage"]]);
		await settle();
		expect(resolveAgentPaneTitle({ agent: agent() })).toBe("Morning triage");
		expect([agent().nameSupplied, chosenAgentTitle(agent())]).toEqual([false, undefined]);
		says([]);
		await settle();
		expect(resolveAgentPaneTitle({ agent: agent() })).toBe(original);
		expect(backend.changes).toEqual([]);
	});

	it("keeps this app's name where the backend says nothing of names", async () => {
		start({ displayName: "Login" });
		renameAgentDisplayName(ID, "Sign-in");
		sync?.ask([ID])(new Map());
		await vi.advanceTimersByTimeAsync(AGENT_NAME_RETRY_MS);
		expect(title()).toBe("Sign-in");
		expect(backend.changes).toEqual([]);
	});

	it.each([
		["nobody", undefined, "Login"],
		["an agent", { name: "Worker 3", by: "agent" as const }, "Worker 3"],
		["a person", { name: "Release", by: "person" as const }, "Release"],
	])("hands over a name kept from before where %s named the Agent", async (_who, given, stands) => {
		backend.given = given;
		start({ displayName: "Login" });
		await read();
		expect(backend.changes).toEqual([{ agentId: ID, name: "Login", initial: true }]);
		expect([title(), backend.called]).toEqual([stands, stands]);
		// Once: after a restart a name taken back elsewhere is not given again.
		backend.given = undefined;
		start(agent());
		await read();
		expect(title()).toBeUndefined();
		expect(backend.changes).toHaveLength(1);
	});

	it("says that Dure made a title up, so a person's name stands over it", async () => {
		start();
		await read();
		backend.given = { name: "Release", by: "person" };
		suggestAgentDisplayName(ID, "Fix the login");
		await settle();
		expect(backend.changes).toEqual([
			{ agentId: ID, name: "Fix the login", by: "agent", initial: true },
		]);
		expect(title()).toBe("Release");
	});

	it("takes a name given elsewhere over a title Dure made up before", async () => {
		backend.given = { name: "Release", by: "agent" };
		start({ displayName: "Fix the login", suggestedName: "Fix the login" });
		await read();
		expect(title()).toBe("Release");
		expect(backend.changes).toEqual([]);
	});

	it("tells a backend that was away once it is back, also after a restart", async () => {
		start();
		await read();
		backend.failure = unreachable;
		renameAgentDisplayName(ID, "Phone messages");
		await settle();
		expect(title()).toBe("Phone messages");
		start(agent());
		await settle();
		backend.failure = undefined;
		await vi.advanceTimersByTimeAsync(AGENT_NAME_RETRY_MS);
		expect(backend.called).toBe("Phone messages");
		const told = backend.changes.length;
		await vi.advanceTimersByTimeAsync(5 * AGENT_NAME_RETRY_MS);
		expect(backend.changes).toHaveLength(told);
	});

	it("keeps the name here and stops telling a backend that lost the Agent", async () => {
		start();
		await read();
		backend.failure = unknownAgent;
		renameAgentDisplayName(ID, "Phone messages");
		await vi.advanceTimersByTimeAsync(3 * AGENT_NAME_RETRY_MS);
		expect(title()).toBe("Phone messages");
		expect(backend.changes).toHaveLength(1);
	});

	it("lets no answer from before a rename put the old name back", async () => {
		backend.given = { name: "Old", by: "person" };
		start();
		await read();
		const late = sync?.ask([ID]);
		renameAgentDisplayName(ID, "New");
		late?.(new Map([[ID, "Old"]]));
		await settle();
		expect([title(), backend.called]).toEqual(["New", "New"]);
		const later = sync?.ask([ID]);
		renameAgentDisplayName(ID, "Newest");
		await settle();
		later?.(new Map([[ID, "New"]]));
		await settle();
		expect([title(), backend.called]).toEqual(["Newest", "Newest"]);
	});

	it("keeps a name given while the first answer was on its way", async () => {
		start();
		const late = sync?.ask([ID]);
		renameAgentDisplayName(ID, "Phone messages");
		late?.(new Map([[ID, null]]));
		await settle();
		expect(backend.changes).toEqual([{ agentId: ID, name: "Phone messages" }]);
		expect(title()).toBe("Phone messages");
	});
});
