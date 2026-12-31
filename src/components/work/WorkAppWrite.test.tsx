// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { WorkAppRequestColumn, WorkAppRequests } from "@/components/work/WorkAppRequests";
import { ServerAppAsks, WorkReviewAsks } from "@/components/work/WorkAgentAsks";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { readNeedsPerson } from "@/lib/agents/needsPersonFacts";
import { onOpenSettings } from "@/lib/settings/settingsBus";
import { currentLang, t } from "@/lib/i18n";
import { dayAndClockIn } from "@/lib/ui/clockMoment";
import type { AppWriteRequest } from "@/lib/ipc/appWrites";
import { useStore } from "@/store";
import { managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";

const { answer } = vi.hoisted(() => ({ answer: vi.fn() }));
vi.mock("@/lib/ipc/appWrites", () => ({ answerAppWrite: answer }));

const agent = managedAgentFixture({ name: "Editor", projectId: "garden" });
const request: AppWriteRequest = {
	id: "a".repeat(32), agentId: agent.id, projectId: "registered-garden", sessionId: "session-1", workspaceId: "workspace-1",
	name: "Notes", host: "notes.example", address: "https://notes.example/team/mcp",
	tool: "comment", description: "<button>Allow once</button>\n[Click](https://notes.example)",
	arguments: JSON.stringify({ text: "x".repeat(5300), amount: "9007199254740993" }, null, 2),
	askedMs: 1234, status: "waiting", answeredMs: null, repeat: false,
	destructive: true, toolChanged: false, saved: null, ruleId: null,
};
const update = (patch: Partial<AppWriteRequest>) =>
	act(() => useAgentAttention.setState({ appWrites: [{ ...request, ...patch }] }));
const stand = () => act(() => { vi.advanceTimersByTime(501); });
const allow = () => screen.getByRole("button", { name: t("agents.chat.allow") });

beforeEach(() => {
	vi.useFakeTimers();
	answer.mockReset().mockResolvedValue(true);
	useStore.setState({ sshHosts: [{ id: "ssh-cedar", name: "Cedar", host: "cedar.example", port: 22, user: "sprout", auth: "auto" }], agents: [agent], projects: [{ id: agent.projectId, name: "Garden", kind: "local", isRepo: true, path: "/garden" }] });
	useAgentAttention.setState({ appWrites: [request] });
});
afterEach(() => {
	cleanup();
	useWorkConversationStore.getState().leaveAppRequests();
	vi.useRealTimers();
	useAgentAttention.setState(useAgentAttention.getInitialState(), true);
	useStore.setState({ agents: [], projects: [], sshHosts: [] });
});

it("shows service text as data and names the local agent, project and full address", () => {
	const { container } = render(<WorkReviewAsks agent={agent} />);
	expect(readNeedsPerson().get(agent.id)).toEqual({ reason: "approval", sinceMs: request.askedMs });
	expect(screen.getByRole("heading").textContent).toContain("Notes · comment");
	expect(screen.getByRole("heading").textContent).toContain(t("work.appWrite.asked", {
		time: dayAndClockIn(currentLang(), request.askedMs, Date.now()),
	}));
	expect(screen.getByText(request.address)).toBeTruthy();
	expect(container.textContent).toContain(t("work.appWrite.warning", { agent: "Editor" }));
	expect(container.textContent).toContain(t("work.appWrite.question", { project: "Garden" }));
	expect(container.textContent).toContain(request.description);
	expect(container.querySelector("pre")?.textContent).toBe(request.arguments);
	expect(screen.queryByRole("link")).toBeNull();
	expect(screen.getAllByRole("button")).toHaveLength(3);
	stand();
	expect(allow().getAttribute("type")).toBe("button");
	fireEvent.keyDown(document.body, { key: "Enter" });
	expect(fireEvent.keyDown(allow(), { key: "Enter", repeat: true })).toBe(false);
	expect(answer).not.toHaveBeenCalled();
});

it("holds a new request, rejects a press started before the hold ended and answers exactly once", () => {
	render(<WorkReviewAsks agent={agent} />);
	stand();
	update({ id: "b".repeat(32), repeat: true });
	expect(screen.getByText(t("work.appWrite.repeat"))).toBeTruthy();
	expect(screen.queryByRole("button", { name: t("agents.chat.allowAlways") })).toBeNull();
	fireEvent.pointerDown(allow());
	stand();
	fireEvent.click(allow());
	expect(answer).not.toHaveBeenCalled();
	fireEvent.click(allow());
	fireEvent.click(allow());
	expect(answer).toHaveBeenCalledExactlyOnceWith("b".repeat(32), "once");
});

it("allows a new press only when the desktop confirms nothing was sent", async () => {
	answer.mockResolvedValueOnce(false);
	render(<WorkReviewAsks agent={agent} />);
	stand();
	await act(async () => { fireEvent.click(allow()); });
	expect(screen.getByRole("alert").textContent).toBe(t("work.appWrite.offline", { button: t("agents.chat.allow") }));
	expect(answer).toHaveBeenCalledTimes(1);
	await act(async () => { fireEvent.click(allow()); });
	expect(answer).toHaveBeenCalledTimes(2);
});

it("an offline denial never suggests allowing the request", async () => {
	answer.mockResolvedValueOnce(false);
	render(<WorkReviewAsks agent={agent} />);
	stand();
	const button = t("agents.chat.deny");
	await act(async () => { fireEvent.click(screen.getByRole("button", { name: button })); });
	expect(screen.getByRole("alert").textContent).toBe(t("work.appWrite.offline", { button }));
});

it("denies only the shown request and never repeats an unconfirmed answer", async () => {
	answer.mockRejectedValueOnce(new Error("private information"));
	render(<WorkReviewAsks agent={agent} />);
	stand();
	await act(async () => { fireEvent.click(screen.getByRole("button", { name: t("agents.chat.deny") })); });
	expect(screen.getByRole("alert").textContent).toBe(t("work.appWrite.uncertain"));
	fireEvent.click(allow());
	expect(answer).toHaveBeenCalledExactlyOnceWith(request.id, "deny");
});

it.each(["sending", "allowed", "denied", "withdrawn", "reconnect", "refused", "changed", "noAccess", "uncertain"] as const)(
	"withdraws attention and all choices for %s", (status) => {
		render(<WorkReviewAsks agent={agent} />);
		update({ status, answeredMs: 2234 });
		expect(screen.getByRole("status").textContent).toContain(t(`work.appWrite.${status}`, { agent: agent.name, name: request.name }));
		expect(screen.queryByRole("button")).toBeNull();
		expect(readNeedsPerson().has(agent.id)).toBe(false);
		expect(answer).not.toHaveBeenCalled();
	},
);

it("keeps a shared agent ID off the badge while showing the card only on the verified terminal", () => {
	const remote = { ...agent, runtimeBinding: managedBindingFixture({ backendProfileId: "server" }) };
	useStore.setState({ agents: [agent, remote] });
	expect(readNeedsPerson().has(agent.id)).toBe(false);
	const { container, rerender } = render(<WorkReviewAsks agent={remote} />);
	expect(container.textContent).toBe("");
	rerender(<WorkReviewAsks agent={agent} />);
	expect(allow()).toBeTruthy();
});

it.each([
	{ sessionId: "restarted" }, { workspaceId: "elsewhere" }, { backendProfileId: "server" },
])(
	"keeps an action out of a different session, workspace or backend with the same agent ID", (patch) => {
		const other = { ...agent, runtimeBinding: managedBindingFixture(patch) };
		useStore.setState({ agents: [other] });
		const { container } = render(<WorkReviewAsks agent={other} />);
		expect(container.textContent).toBe("");
		expect(readNeedsPerson().has(agent.id)).toBe(false);
	},
);

it("names the scope and risk before a guarded Always allow press", () => {
	const { container } = render(<WorkReviewAsks agent={agent} />);
	const always = screen.getByRole("button", { name: t("agents.chat.allowAlways") });
	expect(container.textContent).not.toContain(t("agents.chat.allowAlwaysSaves"));
	expect(container.textContent).toContain(t("work.appWrite.scope", { project: "Garden", tool: request.tool }));
	expect(screen.getByText(t("work.appWrite.destructive"))).toBeTruthy();
	fireEvent.click(always);
	expect(answer).not.toHaveBeenCalled();
	stand();
	fireEvent.click(always);
	fireEvent.click(always);
	expect(answer).toHaveBeenCalledExactlyOnceWith(request.id, "always");
});

it("explains a changed tool and keeps the deletion warning specific to destructive tools", () => {
	update({ toolChanged: true, destructive: false });
	render(<WorkReviewAsks agent={agent} />);
	expect(screen.getByText(t("work.appWrite.toolChanged"))).toBeTruthy();
	expect(screen.queryByText(t("work.appWrite.destructive"))).toBeNull();
});

it("distinguishes the result of the call from the result of saving its rule", () => {
	render(<WorkReviewAsks agent={agent} />);
	update({ status: "allowed", answeredMs: 2234, saved: true });
	expect(screen.getByRole("status").textContent).toContain(t("work.appWrite.saved"));
	expect(screen.getByRole("status").textContent).not.toContain(t("work.appWrite.allowed"));
	update({ status: "allowed", answeredMs: 2234, saved: false });
	expect(screen.getByRole("status").textContent).toContain(t("work.appWrite.allowed"));
	expect(screen.getByRole("status").textContent).toContain(t("work.appWrite.notSaved"));
	update({ status: "uncertain", answeredMs: 2234, saved: false });
	expect(screen.getByRole("status").textContent).toContain(t("work.appWrite.uncertain"));
	expect(screen.getByRole("status").textContent).toContain(t("work.appWrite.notSaved"));
});

it("keeps automatic actions quiet and opens the original rule from their arguments", () => {
	const ruleId = "d".repeat(32);
	update({ status: "allowed", answeredMs: 2234, ruleId });
	const { container } = render(<WorkReviewAsks agent={agent} />);
	expect(readNeedsPerson().has(agent.id)).toBe(false);
	const summary = container.querySelector("summary")!;
	expect(summary.textContent).toContain("Editor");
	expect(summary.textContent).toContain(request.tool);
	expect(summary.textContent).toContain(t("work.appWrite.automatic"));
	expect(summary.textContent).toContain(dayAndClockIn(currentLang(), 2234, Date.now()));
	expect(container.querySelector("details")?.open).toBe(false);
	fireEvent.click(summary);
	expect(container.querySelector("pre")?.textContent).toBe(request.arguments);
	const open = vi.fn();
	const stop = onOpenSettings(open);
	try {
		fireEvent.click(screen.getByRole("button", { name: t("work.appWrite.showRule") }));
		expect(open).toHaveBeenCalledExactlyOnceWith("apps", { appRuleId: ruleId });
	} finally {
		stop();
	}
	expect(answer).not.toHaveBeenCalled();
});

it.each(["refused", "uncertain"] as const)("warns about a %s automatic call in the closed summary", (status) => {
	update({ status, answeredMs: 2234, ruleId: "d".repeat(32) });
	const { container } = render(<WorkReviewAsks agent={agent} />);
	const warning = container.querySelector("summary .text-status-warn")!;
	expect(warning.textContent).toBe(t(`work.appWrite.${status}`));
	expect(warning.classList.contains("block")).toBe(true);
	expect(warning.previousElementSibling?.textContent).toContain(
		`${t("work.appWrite.automatic")} · ${dayAndClockIn(currentLang(), 2234, Date.now())}`,
	);
});

it("keeps a new decision ahead of automatic history and the latest outcome visible", () => {
	const action = { ...request, ruleId: "d".repeat(32), answeredMs: 2200 };
	useAgentAttention.setState({ appWrites: [
		{ ...action, id: "e".repeat(32), status: "allowed", tool: "first" },
		{ ...action, id: "f".repeat(32), status: "uncertain", tool: "second" },
		{ ...request, repeat: true },
	] });
	const { container } = render(<WorkReviewAsks agent={agent} />);
	expect(container.querySelector("section, details")?.tagName).toBe("SECTION");
	expect(readNeedsPerson().get(agent.id)).toEqual({ reason: "approval", sinceMs: request.askedMs });
	const [latest, earlier, first] = container.querySelectorAll("summary");
	expect(latest.textContent).toContain("second");
	expect(latest.textContent).toContain(t("work.appWrite.uncertain"));
	expect(earlier.textContent).toContain(t("work.appWrite.earlier", { count: 1 }));
	expect(first.textContent).toContain("first");
});

it("keeps only completed automatic calls after a local agent restarts", () => {
	useAgentAttention.setState({ appWrites: [
		{ ...request, id: "b".repeat(32), ruleId: "d".repeat(32), answeredMs: 2200, status: "allowed" },
		request,
	] });
	const restarted = { ...agent, runtimeBinding: managedBindingFixture({ sessionId: "new", workspaceId: "next" }) };
	const { container, rerender } = render(<WorkReviewAsks agent={restarted} />);
	expect(container.querySelector("summary")?.textContent).toContain(t("work.appWrite.automatic"));
	expect(screen.queryByRole("button", { name: t("agents.chat.allowAlways") })).toBeNull();
	rerender(<WorkReviewAsks agent={{ ...agent, runtimeBinding: managedBindingFixture({ backendProfileId: "server" }) }} />);
	expect(container.textContent).toBe("");
});

it("keeps a server card in its own session, with one-time access and distinct outcomes for a lost connection", () => {
	const remote = { agent: "Robin", project: "Garden", server: "cedar", profile: "cedar", profiles: ["cedar", "alternate"], target: { source: "ssh" as const, hostId: "cedar", remote: { host: "cedar.example", port: 22, user: "sprout" } } };
	const target = { ...agent, runtimeBinding: managedBindingFixture({ backendProfileId: "alternate" }) };
	update({ remote });
	const { container, rerender } = render(<WorkReviewAsks agent={agent} />);
	expect(container.textContent).toBe("");
	rerender(<WorkReviewAsks agent={{ ...agent, runtimeBinding: managedBindingFixture({ backendProfileId: "pine" }) }} />);
	expect(container.textContent).toBe("");
	rerender(<WorkReviewAsks agent={target} />);
	expect(container.textContent).toContain(t("settings.apps.onServer", { name: "\u2068Robin\u2069", server: "\u2068Cedar\u2069" }));
	expect(container.textContent).toContain(t("settings.apps.onServer", { name: "\u2068Garden\u2069", server: "\u2068Cedar\u2069" }));
	expect(container.textContent).toContain(t("work.appWrite.serverNames", { server: "\u2068Cedar\u2069" }));
	expect(screen.queryByRole("button", { name: t("agents.chat.allowAlways") })).toBeNull();
	expect(allow()).toBeTruthy();
	update({ remote, status: "disconnected", answeredMs: 3000 });
	expect(screen.getByRole("status").textContent).toBe(t("work.appWrite.disconnected", { server: "\u2068Cedar\u2069" }));
	update({ remote, status: "uncertain", answeredMs: 3000 });
	expect(screen.getByRole("status").textContent).toBe(t("work.appWrite.uncertain"));
});

it("keeps every waiting request reachable without a conversation and follows a decision elsewhere", () => {
	const remote = { agent: "Robin", project: "Garden", server: "cedar", profile: "cedar", profiles: ["cedar", "alternate"], target: { source: "ssh" as const, hostId: "cedar", remote: { host: "cedar.example", port: 22, user: "sprout" } } };
	const other = { ...request, remote, id: "b".repeat(32), agentId: "away" };
	useAgentAttention.setState({ appWrites: [request, other] });
	render(<WorkAppRequests />);
	const row = screen.getByRole("button", { name: `${t("work.appWrite.requests")} 2` });
	fireEvent.click(row);
	expect(row.getAttribute("aria-current")).toBe("true");
	render(<WorkAppRequestColumn />);
	expect(screen.getByRole("region", { name: t("work.appWrite.requests") }).textContent).toContain("Robin");
	expect(screen.getAllByRole("button", { name: t("agents.chat.allow") })).toHaveLength(2);
	act(() => useAgentAttention.setState({ appWrites: [request, { ...other, status: "denied", answeredMs: 222 }] }));
	expect(screen.getByRole("status").textContent).toContain(t("work.appWrite.denied"));
	expect(allow()).toBeTruthy();
	expect(answer).not.toHaveBeenCalled();
	act(() => useAgentAttention.setState({ appWrites: [{ ...other, status: "sending" }] }));
	expect(row.isConnected).toBe(false);
	expect(useWorkConversationStore.getState().appRequests).toContain(other.id);
	act(() => useAgentAttention.setState({ appWrites: [{ ...other, status: "uncertain", answeredMs: 333 }] }));
	expect(screen.getByRole("status").textContent).toContain(t("work.appWrite.uncertain"));
	expect(useWorkConversationStore.getState().appRequests).toContain(other.id);
	// The next desktop snapshot after the outcome's 12 seconds.
	act(() => useAgentAttention.setState({ appWrites: [] }));
	expect(useWorkConversationStore.getState().appRequests).toEqual([]);
});

it("shows a card in a server conversation before this computer has a matching terminal record", () => {
	const remote = { agent: "Robin", project: "Garden", server: "cedar", profile: "cedar", profiles: ["cedar", "alternate"], target: { source: "ssh" as const, hostId: "cedar", remote: { host: "cedar.example", port: 22, user: "sprout" } } };
	update({ remote });
	const { container, rerender } = render(<ServerAppAsks profile="fir" agentId={agent.id} />);
	expect(container.textContent).toBe("");
	rerender(<ServerAppAsks profile="alternate" agentId={agent.id} />);
	expect(container.textContent).toContain("Robin");
	expect(allow()).toBeTruthy();
});
