// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { WorkReviewAsks } from "@/components/work/WorkAgentAsks";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { readNeedsPerson } from "@/lib/agents/needsPersonFacts";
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
};
const update = (patch: Partial<AppWriteRequest>) =>
	act(() => useAgentAttention.setState({ appWrites: [{ ...request, ...patch }] }));
const stand = () => act(() => { vi.advanceTimersByTime(501); });
const allow = () => screen.getByRole("button", { name: t("agents.chat.allow") });

beforeEach(() => {
	vi.useFakeTimers();
	answer.mockReset().mockResolvedValue(true);
	useStore.setState({ agents: [agent], projects: [{ id: agent.projectId, name: "Garden", kind: "local", isRepo: true, path: "/garden" }] });
	useAgentAttention.setState({ appWrites: [request] });
});
afterEach(() => {
	cleanup();
	vi.useRealTimers();
	useAgentAttention.setState(useAgentAttention.getInitialState(), true);
	useStore.setState({ agents: [], projects: [] });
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
	expect(screen.getAllByRole("button")).toHaveLength(2);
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
	fireEvent.pointerDown(allow());
	stand();
	fireEvent.click(allow());
	expect(answer).not.toHaveBeenCalled();
	fireEvent.click(allow());
	fireEvent.click(allow());
	expect(answer).toHaveBeenCalledExactlyOnceWith("b".repeat(32), true);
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
	expect(answer).toHaveBeenCalledExactlyOnceWith(request.id, false);
});

it.each(["sending", "allowed", "denied", "withdrawn", "reconnect", "refused", "changed", "noAccess", "uncertain"] as const)(
	"withdraws attention and both choices for %s", (status) => {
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
