// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { publishConversationPlace } from "@/lib/agents/chat/conversationPresentationState";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { installWaitingReviews } from "@/lib/agents/waitingReviews";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { waitingReview } from "@/test/waitingReviewFixture";
import { setLang } from "@/lib/i18n";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";
import { testDureBackendProfile, testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { openSelect } from "@/test/select";
import type { Agent } from "@/types";
import { ProjectReaderSection } from "./ProjectReaderSection";

const request = vi.hoisted(() => vi.fn());
vi.mock("@/lib/ipc/dureBackend", async (original) => ({
	...(await original<object>()),
	createDureBackendRequester: () => request,
}));

const authority = testDureBackendRouteAuthority("dure-local", "generation");
const project = { id: "desktop", path: "/work/shop", name: "Shop", kind: "local" as const, isRepo: true };
const off = {
	schemaVersion: 1, projectId: "shop", reader: null, readerId: null,
	ended: false, unavailable: null, question: null, paths: ["all files (no CODEOWNERS)"],
};
const chosen = { ...off, readerId: "bird-2", reader: "Finch" };
const agent = (id: string, profile = "local"): Agent => ({
	id, projectId: project.id, name: id, displayName: "Finch", provider: "codex",
	worktreePath: project.path, branch: "main", sessionId: id, sessionKind: "pty",
	runtimeBinding: {
		schemaVersion: 1, runtime: "hmux_managed_v1", source: "local", hostId: "local",
		backendProfileId: profile, workspaceId: "work", sessionId: id,
	},
});

beforeEach(() => {
	setLang("en");
	useStore.setState({
		projects: [project, { ...project, id: "remote", kind: "ssh" }, { ...project, id: "folder", isRepo: false }],
		agents: [agent("bird-1"), agent("bird-2"), agent("ended"), agent("remote", "studio"), agent("cloud")],
		agentActivity: { ended: "exited" },
	});
	publishConversationPlace("cloud", "cloud");
	request.mockReset().mockResolvedValueOnce({
		routeAuthority: authority, result: { schemaVersion: 1, project: { id: "shop" }, root: project.path },
	});
});

afterEach(() => {
	cleanup();
	vi.useRealTimers();
	publishConversationPlace("cloud", undefined);
});

it("focuses the requested app project's selector as its row arrives among other projects", async () => {
	useStore.setState({ projects: [project, { ...project, id: "other", name: "Market", path: "/work/market" }] });
	request.mockResolvedValueOnce({ routeAuthority: authority, result: { project: { id: "market" }, root: "/work/market" } })
		.mockImplementation(async (_, body) => ({ result: { ...off, projectId: body.projectId } }));
	const view = render(<ProjectReaderSection readerProject="other" />);
	expect(await screen.findByRole("combobox", { name: "Shop" })).toBeTruthy();
	const market = await screen.findByRole("combobox", { name: "Market" });
	await waitFor(() => expect(document.activeElement).toBe(market));
	view.rerender(<ProjectReaderSection readerProject="desktop" />);
	expect(document.activeElement).toBe(screen.getByRole("combobox", { name: "Shop" }));
});

it("reads waiting reviews immediately after a successful handover, never on a refusal", async () => {
	request.mockResolvedValueOnce({ result: chosen });
	render(<ProjectReaderSection />);
	const trigger = await screen.findByRole("combobox");
	useBackendCompatibilityStore.setState({ profiles: [testDureBackendProfile("local", "local")] });
	const list = (questions: unknown[]) => ({ routeAuthority: authority, result: { schemaVersion: 1, questions, canAnswer: false } });
	request.mockResolvedValueOnce(list([waitingReview]));
	const stop = installWaitingReviews();
	try {
		const waiting = () => useAgentAttention.getState().waitingReviews;
		await waitFor(() => expect(waiting()).toHaveLength(1));
		const count = () => request.mock.calls.filter(([op]) => op === "agent_runtime.pr_review.waiting.v1").length;
		request.mockResolvedValueOnce({ result: { state: "refused", message: "Try again." } });
		openSelect(trigger);
		fireEvent.click(screen.getAllByRole("option")[1]);
		expect(await screen.findByText("Try again.")).toBeTruthy();
		expect(count()).toBe(1);
		request.mockResolvedValueOnce({ result: { ...chosen, readerId: "bird-1" } }).mockResolvedValueOnce(list([]));
		openSelect(trigger);
		fireEvent.click(screen.getAllByRole("option")[1]);
		await waitFor(() => expect(count()).toBe(2));
		expect(waiting()).toEqual([]);
	} finally {
		stop();
		useBackendCompatibilityStore.setState({ profiles: [] });
		useAgentAttention.setState({ waitingReviews: [] });
	}
});

it("chooses by ID among local readers with the same name and turns the setting off", async () => {
	request.mockResolvedValueOnce({ result: off }).mockResolvedValueOnce({ result: chosen }).mockResolvedValueOnce({ result: off });
	render(<ProjectReaderSection />);
	const trigger = await screen.findByRole("combobox", { name: "Shop" });
	expect(trigger.textContent).toBe("Off");
	expect(screen.getByText("All files")).toBeTruthy();
	expect(request).toHaveBeenCalledWith("projects.resolve", { schemaVersion: 1, path: project.path }, expect.anything());
	openSelect(trigger);
	const options = screen.getAllByRole("option");
	expect(options.map((item) => item.dataset.value)).toEqual(["", "bird-1", "bird-2"]);
	expect(options[1].textContent).not.toBe(options[2].textContent);
	for (const option of options.slice(1)) {
		expect(option.textContent).toContain(option.dataset.value);
		expect(option.className).toContain("overflow-wrap:anywhere");
		expect(option.className).not.toContain("whitespace-nowrap");
	}
	fireEvent.click(options[2]);
	await waitFor(() => expect(trigger.textContent).toContain("Finch"));
	expect(request).toHaveBeenLastCalledWith("projects.reader", { schemaVersion: 1, projectId: "shop", readerId: "bird-2", backend: "local" }, { kind: "exact", authority });
	openSelect(trigger);
	fireEvent.click(screen.getByRole("option", { name: "Off" }));
	await waitFor(() => expect(trigger.textContent).toBe("Off"));
	expect(request).toHaveBeenLastCalledWith("projects.reader", { schemaVersion: 1, projectId: "shop", off: true }, { kind: "exact", authority });
});

it("shows an ended reader, every whole path and one warning about GitHub for all projects", async () => {
	const paths = Array.from({ length: 12 }, (_, i) => `/payments/${"history/".repeat(18)}${i}`);
	useStore.setState({ projects: [project, { ...project, id: "two", name: "Bank", path: "/work/bank" }] });
	request.mockResolvedValueOnce({ routeAuthority: authority, result: { project: { id: "bank" }, root: "/work/bank" } })
		.mockImplementation(async (_, body) => ({ result: body.projectId === "bank" ? { ...off, projectId: "bank" }
			: { ...chosen, ended: true, paths } }));
	render(<ProjectReaderSection />);
	const line = await screen.findByText("Finch has ended. Choose another reader.");
	expect(line.className).toContain("text-status-warn");
	expect(screen.getAllByRole("combobox")).toHaveLength(2);
	expect(screen.getAllByText("An agent using your GitHub login can merge outside Dure.")).toHaveLength(1);
	const shown = [...document.querySelectorAll("li code")];
	expect(shown.map((path) => path.textContent)).toEqual(paths);
	// A line ends only after a folder, so a hyphenated name stays whole.
	expect(shown[0].querySelectorAll("wbr").length).toBeGreaterThan(0);
	openSelect(screen.getByRole("combobox", { name: "Bank" }));
	expect(screen.getAllByRole("option").map((item) => item.dataset.value)).toEqual(["", "bird-1"]);
	fireEvent.keyDown(screen.getByRole("listbox"), { key: "Escape" });
	openSelect(screen.getByRole("combobox", { name: "Shop" }));
	expect(screen.getAllByRole("option").map((item) => item.dataset.value)).toEqual(["", "bird-1"]);
});

it.each([[0, ""], [1, " 1 more waits."], [3, " 3 more wait."]] as const)("quotes availability and the queue with %i behind it", async (waiting, more) => {
	vi.useFakeTimers({ toFake: ["Date"], now: new Date(2026, 6, 20, 14, 30) });
	const sinceMs = new Date(2026, 6, 20, 14, 5).getTime();
	const unavailable = "Finch can't be woken by a message. Start it or choose another reader.";
	request.mockResolvedValue({ result: { ...chosen, unavailable, question: { number: 42, sinceMs, waiting } } });
	render(<ProjectReaderSection />);
	expect(await screen.findByText(unavailable)).toBeTruthy();
	expect(screen.getByText(`Finch has had the question about PR #42 since 2:05 PM.${more}`)).toBeTruthy();
});

it.each([
	["inside another project", { project: { id: "parent" }, root: "/work" }],
	["the backend doesn't know", { project: null, root: null }],
])("offers no reader for a folder %s", async (_, result) => {
	request.mockReset().mockResolvedValueOnce({ routeAuthority: authority, result });
	await act(async () => { render(<ProjectReaderSection />); });
	expect(request).toHaveBeenCalledTimes(1);
	expect(document.body.textContent).toBe("");
});

it("names the day of a question that was asked before today", async () => {
	vi.useFakeTimers({ toFake: ["Date"], now: new Date(2026, 6, 21, 9, 0) });
	const sinceMs = new Date(2026, 6, 20, 14, 5).getTime();
	request.mockResolvedValue({ result: { ...chosen, question: { number: 42, sinceMs, waiting: 0 } } });
	const view = render(<ProjectReaderSection />);
	expect(await screen.findByText("Finch has had the question about PR #42 since Jul 20, 2:05 PM.")).toBeTruthy();
	view.unmount();
	setLang("ko");
	request.mockReset().mockResolvedValueOnce({ routeAuthority: authority, result: { project: { id: "shop" }, root: project.path } })
		.mockResolvedValue({ result: { ...chosen, question: { number: 42, sinceMs, waiting: 0 } } });
	render(<ProjectReaderSection />);
	expect(await screen.findByText(/^Finch가 7월 20일 오후 2:05에 PR #42/)).toBeTruthy();
});

it("hides the entire section when the reader capability is missing", async () => {
	request.mockRejectedValue(new DureBackendRequestError("backend_transport_capability_missing", "old",
		{ kind: "transport" }, { capability: "projects.reader" }));
	await act(async () => { render(<ProjectReaderSection />); });
	expect(request).toHaveBeenCalledTimes(2);
	expect(document.body.textContent).toBe("");
});

it("keeps the last choice and shows the backend refusal after a failed save", async () => {
	const message = "Dure doesn't know agent bird-1.";
	request.mockResolvedValueOnce({ result: chosen }).mockResolvedValue({ result: { schemaVersion: 1, state: "refused", message } });
	render(<ProjectReaderSection />);
	const trigger = await screen.findByRole("combobox");
	const before = trigger.textContent;
	openSelect(trigger);
	fireEvent.click(screen.getAllByRole("option")[1]);
	expect((await screen.findByRole("alert")).textContent).toBe(message);
	expect(trigger.textContent).toBe(before);
	expect(before).toContain("Finch");
});
