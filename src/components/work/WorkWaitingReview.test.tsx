// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { WorkAgentAsks } from "@/components/work/WorkAgentAsks";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { setLang } from "@/lib/i18n";
import { onOpenSettings } from "@/lib/settings/settingsBus";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useStore } from "@/store";
import { managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import { waitingReview as review } from "@/test/waitingReviewFixture";

const mocks = vi.hoisted(() => ({ request: vi.fn(), open: vi.fn() }));
vi.mock("@/lib/ipc/dureBackend", async (original) => ({
	...(await original<object>()),
	createDureBackendRequester: () => mocks.request,
}));
vi.mock("@/lib/platform/externalOpen", () => ({ openExternalUrl: mocks.open }));

const reader = managedAgentFixture({ id: review.readerId, displayName: "Finch", projectId: "elsewhere" });
const agent = managedAgentFixture({ id: review.authorId, displayName: "Orbit" });
function pendingAnswer() {
	let resolve!: (value: unknown) => void;
	const promise = new Promise((done) => { resolve = done; });
	mocks.request.mockReturnValue(promise);
	return resolve;
}
const button = (name: string) => screen.getByRole<HTMLButtonElement>("button", { name });
async function press(name: string) {
	await waitFor(() => expect(button(name).getAttribute("aria-disabled")).toBeNull());
	fireEvent.click(button(name));
}
const show = (patch: Partial<Omit<typeof review, "files">> & { files?: string[] } = {}) => {
	useAgentAttention.setState({ waitingReviews: [{ ...review, ...patch }] });
	render(<WorkAgentAsks agent={agent} title="Orbit" line={null} />);
};

beforeEach(() => {
	setLang("en");
	vi.useFakeTimers({ toFake: ["Date"], now: new Date(2026, 6, 20, 16) });
	mocks.request.mockReset();
	useStore.setState({ agents: [agent, reader] });
	useAgentAttention.setState(useAgentAttention.getInitialState(), true);
});
afterEach(() => {
	cleanup();
	vi.useRealTimers();
});

it("shows the time, PR and every file before asking, and sends yes for the full listed commit", async () => {
	const resolve = pendingAnswer();
	show();
	const card = document.querySelector('[data-slot="work-agent-asks"]')!;
	expect(card.textContent).toContain("Finch hasn't answered since 2:05 PM.Orbit's PR #42 changes:");
	expect([...card.querySelectorAll("li code")].map((node) => node.textContent)).toEqual(review.files);
	expect(card.textContent).toContain("db/with spaces.sqlCan it be merged at 7ac412e?");
	fireEvent.click(button("PR #42"));
	expect(mocks.open).toHaveBeenCalledExactlyOnceWith(review.url);
	await press("Yes");
	expect(button("Yes").disabled).toBe(true);
	expect(button("Not yet").disabled).toBe(true);
	expect(mocks.request).toHaveBeenCalledExactlyOnceWith("agent_runtime.pr_review.person_answer.v1",
		{ schemaVersion: 1, id: review.id, head: review.head, answer: "yes" }, { kind: "exact", authority: review.authority });
	await act(async () => resolve({ result: { schemaVersion: 1, state: "yes" } }));
	expect(screen.queryByText(/7ac412e/)).toBeNull();
});

it("names the date without a weekday and leaves every long path whole and selectable", () => {
	const files = Array.from({ length: 12 }, (_, index) => `db/${"history/".repeat(30)}${index}.sql`);
	show({ files, askedMs: new Date(2026, 6, 19, 14, 5).getTime() });
	expect(screen.getByText("Finch hasn't answered since Jul 19, 2:05 PM.")).toBeTruthy();
	const shown = [...document.querySelectorAll("li code[data-selectable]")];
	expect(shown.map((node) => node.textContent)).toEqual(files);
	expect(document.body.textContent).not.toContain("more");
	act(() => useAgentAttention.setState({ waitingReviews: [{ ...review, files, moreFiles: 3412 }] }));
	expect(document.body.textContent).toContain("and 3,412 more");
	expect(shown.every((node) => node.querySelector("wbr"))).toBe(true);
});

it("offers the conversation and reader setting without answer controls when it cannot answer", () => {
	show({ canAnswer: false, files: undefined });
	expect(document.body.textContent).toContain("Orbit's PR #42 changes files Finch should read.");
	expect(screen.getByText("Answering in Finch's place works only in the signed macOS app.").classList.contains("text-muted-foreground")).toBe(true);
	expect(document.body.textContent).toContain("Write to Finch, or choose another reader in Settings.");
	expect(screen.queryByText(/7ac412e|Not yet|Yes/)).toBeNull();
	const write = screen.getByRole("link", { name: "Write to Finch" });
	expect(write.tabIndex).toBe(0);
	fireEvent.click(write);
	expect(useWorkConversationStore.getState().selected).toBe("local\nreader-1");
	const settings = vi.fn();
	const stop = onOpenSettings(settings);
	const choose = screen.getByRole("link", { name: "choose another reader in Settings" });
	expect(choose.tabIndex).toBe(0);
	fireEvent.click(choose);
	stop();
	expect(settings).toHaveBeenCalledWith("agents", { readerProject: agent.projectId });
	expect(mocks.request).not.toHaveBeenCalled();
});

it("leaves only the project link when the local reader is gone, even with a server namesake", () => {
	show({ canAnswer: false });
	expect(screen.getByRole("link", { name: "Write to Finch" })).toBeTruthy();
	const remote = managedAgentFixture({ id: reader.id, runtimeBinding: managedBindingFixture({ backendProfileId: "server" }) });
	act(() => useStore.setState({ agents: [agent, remote] }));
	expect(screen.queryByText(/Write to Finch/)).toBeNull();
	expect(document.body.textContent).toContain("Choose another reader in Settings.");
	expect(screen.getByRole("link", { name: /Choose another reader in Settings/ }).tabIndex).toBe(0);
});

it("goes back, requires a reason within the byte limit, and keeps it verbatim on refusal until the next list", async () => {
	const message = "The review changed while Dure checked GitHub. Try again.";
	const reason = "  Keep {reader} $&\n이유  ";
	const resolve = pendingAnswer();
	show({ files: undefined });
	await press("Not yet");
	fireEvent.click(button("Back"));
	expect(screen.queryByRole("textbox")).toBeNull();
	await press("Not yet");
	const field = screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Reason" });
	expect(document.activeElement).toBe(field);
	expect(button("Send").disabled).toBe(true);
	for (const value of ["  \n", "한".repeat(2731)]) {
		fireEvent.change(field, { target: { value } });
		expect(button("Send").disabled).toBe(true);
	}
	fireEvent.change(field, { target: { value: reason } });
	await press("Send");
	expect(button("Send").disabled).toBe(true);
	expect(button("Back").disabled).toBe(true);
	expect(mocks.request).toHaveBeenCalledExactlyOnceWith("agent_runtime.pr_review.person_answer.v1",
		{ schemaVersion: 1, id: review.id, head: review.head, answer: "not-yet", reason },
		{ kind: "exact", authority: review.authority });
	await act(async () => resolve({ result: { schemaVersion: 1, state: "refused", message } }));
	expect(screen.getByRole("alert").textContent).toBe(message);
	expect(field.value).toBe(reason);
	expect(button("Send").disabled).toBe(false);
	act(() => useAgentAttention.setState({ waitingReviews: [] }));
	expect(screen.queryByRole("alert")).toBeNull();
	expect(screen.queryByRole("textbox")).toBeNull();
	expect(screen.queryByText(/7ac412e/)).toBeNull();
});

it("keeps the focused draft through a move and requires a fresh press on the new commit", async () => {
	const reason = "  Keep the payments.\n이유  ";
	const { authority, canAnswer, ...listed } = review;
	const next = { ...listed, id: "17", head: "6ae32d9".padEnd(40, "a"), files: ["db/archive.sql"] };
	const resolve = pendingAnswer();
	show();
	await press("Not yet");
	const field = screen.getByRole<HTMLTextAreaElement>("textbox");
	fireEvent.change(field, { target: { value: reason } });
	button("Send").focus();
	await press("Send");
	await act(async () => resolve({ result: { schemaVersion: 1, state: "moved", base: "main", question: next } }));
	const status = screen.getByRole("status");
	expect(status.textContent).toBe("PR #42 now waits for Finch's yes on 6ae32d9 against main.");
	expect(status.classList.contains("text-status-warn")).toBe(true);
	expect(screen.queryByRole("alert")).toBeNull();
	expect(screen.getByText("Can it be merged at 6ae32d9?")).toBeTruthy();
	expect(document.querySelector("li code")?.textContent).toBe("db/archive.sql");
	expect(document.activeElement).toBe(field);
	expect(field.value).toBe(reason);
	fireEvent.click(button("Send"));
	expect(mocks.request).toHaveBeenCalledTimes(1);
	const finish = pendingAnswer();
	await press("Send");
	expect(screen.queryByRole("status")).toBeNull();
	expect(mocks.request).toHaveBeenLastCalledWith("agent_runtime.pr_review.person_answer.v1",
		{ schemaVersion: 1, id: next.id, head: next.head, answer: "not-yet", reason }, { kind: "exact", authority });
	await act(async () => finish({ result: { schemaVersion: 1, state: "not-yet" } }));
	expect(screen.queryByRole("textbox")).toBeNull();
});

it("restores keyboard focus after a base change and clears the status on Back", async () => {
	const resolve = pendingAnswer();
	show();
	const yes = button("Yes");
	yes.focus();
	await press("Yes");
	// jsdom keeps focus on disabled buttons. Chromium returns it to the body.
	document.body.tabIndex = -1;
	document.body.focus();
	document.body.removeAttribute("tabindex");
	expect(document.activeElement).toBe(document.body);
	await act(async () => resolve({ result: {
		schemaVersion: 1, state: "moved", base: "release", question: { ...review, id: "18" },
	} }));
	expect(screen.getByRole("status").textContent).toContain("7ac412e against release.");
	expect(document.activeElement).toBe(yes);
	expect(yes.getAttribute("aria-disabled")).toBe("true");
	fireEvent.click(button("Not yet"));
	fireEvent.click(button("Back"));
	expect(screen.queryByRole("status")).toBeNull();
});
