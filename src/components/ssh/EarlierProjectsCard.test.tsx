// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { EarlierProjectsCorner } from "@/components/ssh/EarlierProjectsCard";
import { useEarlierProjects } from "@/components/ssh/useEarlierProjects";
import { useAskingServers } from "@/lib/agents/folderQuestions";
import { t } from "@/lib/i18n";
import type { FolderQuestion, ServerProjectTrust } from "@/lib/ipc/dureFolderQuestions";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { useStore } from "@/store";
import type { Project, SshHostConfig } from "@/types";

const ipc = vi.hoisted(() => ({
	read: vi.fn(),
	trust: vi.fn(),
	settle: vi.fn(),
	questions: vi.fn(),
	toast: vi.fn(),
}));
vi.mock("@/lib/ipc/dureFolderQuestions", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureFolderQuestions")>()),
	readServerProjectTrust: ipc.read,
	trustServerProjects: ipc.trust,
	settleFolderQuestion: ipc.settle,
	readFolderQuestions: ipc.questions,
}));
vi.mock("@/lib/ipc/dureBackendProfiles", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureBackendProfiles")>()),
	hostBackend: (hostId: string) =>
		hostId === "unknown" ? { kind: "none" } : { kind: "one", profileId: `${hostId}-backend` },
}));
vi.mock("@/lib/toast", async (original) => ({
	...(await original<typeof import("@/lib/toast")>()),
	showErrorToast: ipc.toast,
}));

const SERVER = "box-backend";
const project = (name: string, sshHostId?: string): Project => ({
	id: `${sshHostId ?? "here"}-${name}`,
	name,
	path: `/srv/${name}`,
	kind: sshHostId ? "ssh" : "local",
	isRepo: true,
	...(sshHostId ? { sshHostId } : {}),
});
const onRecord = (asked: string[], trusted: string[] = []): ServerProjectTrust => ({
	asked: new Map(asked.map((name) => [`/srv/${name}`, `/srv/${name}`])),
	trusted: trusted.map((name) => `/srv/${name}`),
});

function Corner({ hidden = false }: { hidden?: boolean }) {
	const { waiting, answered, read } = useEarlierProjects(true);
	return (
		<EarlierProjectsCorner
			waiting={waiting}
			hidden={hidden}
			onAnswered={answered}
			onFailed={read}
		/>
	);
}

const settled = () => act(async () => void (await vi.advanceTimersByTimeAsync(0)));
async function connect(...servers: string[]) {
	act(() => useAskingServers.setState({ servers: new Set(servers) }));
	await settled();
	// The card holds while it is new.
	await act(async () => void (await vi.advanceTimersByTimeAsync(600)));
}
async function press(name: string) {
	const button = screen.getByRole("button", { name });
	fireEvent.pointerDown(button);
	fireEvent.click(button, { detail: 1 });
	await settled();
	await act(async () => void (await vi.advanceTimersByTimeAsync(600)));
}
const card = () => document.querySelector<HTMLElement>('[data-slot="earlier-projects"]');
const listed = () =>
	card() && within(card() as HTMLElement).getAllByRole("listitem").map((row) => row.textContent);

beforeEach(() => {
	vi.useFakeTimers();
	vi.resetAllMocks();
	window.localStorage.clear();
	vi.spyOn(console, "error").mockImplementation(() => undefined);
	useAskingServers.setState({ servers: new Set() });
	useBackendCompatibilityStore.setState({ profiles: [] });
	useStore.setState({
		sshHosts: [{ id: "box", name: "box" } as SshHostConfig],
		projects: [
			project("here"),
			project("cedar", "box"),
			project("maple", "box"),
			project("oak", "box"),
			project("elsewhere", "other"),
			project("lost", "unknown"),
		],
	});
	ipc.read.mockResolvedValue(onRecord(["cedar", "maple"], ["oak"]));
	ipc.trust.mockResolvedValue(undefined);
	ipc.questions.mockResolvedValue([]);
});
afterEach(() => {
	cleanup();
	vi.useRealTimers();
	vi.restoreAllMocks();
});

it("asks once a server connects, about the projects there that a provider still asks about", async () => {
	render(<Corner />);
	await settled();
	expect(ipc.read).not.toHaveBeenCalled();
	await connect(SERVER);
	expect(ipc.read.mock.calls).toEqual([[SERVER, ["/srv/cedar", "/srv/maple", "/srv/oak"]]]);
	expect(listed()).toEqual(["cedar/srv/cedar", "maple/srv/maple"]);
	expect(screen.getByRole("heading").textContent).toBe(
		t("agents.earlierProjects.title.other", { count: 2, server: SERVER }),
	);
	// A server out of reach takes no answer.
	await connect();
	expect(card()).toBeNull();
	await connect(SERVER);
	expect(listed()).toHaveLength(2);
});

it("trusts only the projects the person leaves checked, and doesn't ask again", async () => {
	const view = render(<Corner />);
	await connect(SERVER);
	fireEvent.click(screen.getAllByRole("checkbox")[0]);
	await press(t("agents.earlierProjects.trustSome", { count: 1 }));
	expect(ipc.trust.mock.calls).toEqual([[SERVER, ["/srv/maple"], false]]);
	expect(card()).toBeNull();

	view.unmount();
	await connect();
	render(<Corner />);
	await connect(SERVER);
	expect(card()).toBeNull();
	// As the server connected, and right before the answer was signed.
	expect(ipc.read.mock.calls.slice(1)).toEqual([[SERVER, ["/srv/maple"]]]);
});

it("signs nothing where a row's folder is no longer the one it shows", async () => {
	render(<Corner />);
	await connect(SERVER);
	ipc.read.mockResolvedValue({
		asked: new Map([
			["/srv/cedar", "/srv/cedar"],
			["/srv/maple", "/srv/another"],
		]),
		trusted: ["/srv/oak"],
	});
	const trust = () => screen.getByRole("button", { name: t("agents.folderTrust.trust") });
	fireEvent.pointerDown(trust());
	fireEvent.click(trust(), { detail: 1 });
	await settled();
	expect(ipc.trust).not.toHaveBeenCalled();
	expect(listed()).toEqual(["cedar/srv/cedar", "maple/srv/another/srv/maple"]);
	expect(ipc.toast.mock.calls).toEqual([[t("agents.earlierProjects.changed", { server: SERVER })]]);
	// The new list holds as a new card does.
	fireEvent.pointerDown(trust());
	fireEvent.click(trust(), { detail: 1 });
	await settled();
	expect(ipc.trust).not.toHaveBeenCalled();
	await act(async () => void (await vi.advanceTimersByTimeAsync(600)));
	await press(t("agents.folderTrust.trust"));
	expect(ipc.trust.mock.calls).toEqual([[SERVER, ["/srv/cedar", "/srv/maple"], false]]);
});

it("signs nothing where the folders can't be read again", async () => {
	render(<Corner />);
	await connect(SERVER);
	ipc.read.mockRejectedValueOnce({ code: "backend_transport_timeout" });
	await press(t("agents.folderTrust.trust"));
	expect(ipc.trust).not.toHaveBeenCalled();
	expect(ipc.toast.mock.calls).toEqual([[t("agents.earlierProjects.failed", { server: SERVER })]]);
	expect(listed()).toHaveLength(2);
});

it("still trusts the others where one was trusted meanwhile", async () => {
	render(<Corner />);
	await connect(SERVER);
	ipc.read.mockResolvedValue(onRecord(["maple"], ["cedar"]));
	await press(t("agents.folderTrust.trust"));
	expect(ipc.trust).toHaveBeenCalledTimes(1);
	expect(card()).toBeNull();
});

it("leaves the decision about a single project to the buttons", async () => {
	ipc.read.mockResolvedValue(onRecord(["cedar"], ["maple", "oak"]));
	render(<Corner />);
	await connect(SERVER);
	expect(listed()).toEqual(["cedar/srv/cedar"]);
	expect(screen.queryByRole("checkbox")).toBeNull();
	await press(t("agents.folderTrust.trust"));
	expect(ipc.trust.mock.calls).toEqual([[SERVER, ["/srv/cedar"], false]]);
});

it("keeps what the person left out while the card is away", async () => {
	const { rerender } = render(<Corner />);
	await connect(SERVER);
	fireEvent.click(screen.getAllByRole("checkbox")[0]);
	const checked = () => screen.getAllByRole<HTMLInputElement>("checkbox").map((box) => box.checked);
	rerender(<Corner hidden />);
	expect(card()).toBeNull();
	rerender(<Corner />);
	expect(checked()).toEqual([false, true]);
	await connect();
	await connect(SERVER);
	expect(checked()).toEqual([false, true]);
});

it("takes no second answer while the first is on its way", async () => {
	let done = () => {};
	ipc.trust.mockReturnValue(new Promise<void>((resolve) => (done = resolve)));
	const { rerender } = render(<Corner />);
	await connect(SERVER);
	await press(t("agents.folderTrust.trust"));
	rerender(<Corner hidden />);
	rerender(<Corner />);
	await connect();
	await connect(SERVER);
	for (const button of screen.getAllByRole<HTMLButtonElement>("button")) expect(button.disabled).toBe(true);
	// The read of a new connection that the answer overtakes asks nothing.
	let late = (_: ServerProjectTrust) => {};
	ipc.read.mockReturnValue(new Promise<ServerProjectTrust>((resolve) => (late = resolve)));
	await connect();
	await connect(SERVER);
	done();
	await settled();
	late(onRecord(["cedar", "maple"], ["oak"]));
	await settled();
	expect(card()).toBeNull();
});

it("shows the repository that a worktree's answer trusts, in one row with it", async () => {
	ipc.read.mockResolvedValue({
		asked: new Map([
			["/srv/maple", "/srv/cedar"],
			["/srv/cedar", "/srv/cedar"],
			["/srv/oak", "/srv/forest"],
		]),
		trusted: [],
	});
	render(<Corner />);
	await connect(SERVER);
	expect(listed()).toEqual(["cedar/srv/cedar/srv/maple", "oak/srv/forest/srv/oak"]);
	fireEvent.click(screen.getAllByRole("checkbox")[0]);
	await press(t("agents.earlierProjects.trustSome", { count: 1 }));
	expect(ipc.trust.mock.calls).toEqual([[SERVER, ["/srv/oak"], false]]);
});

it("never asks about a project registered since", async () => {
	const view = render(<Corner />);
	await settled();
	view.unmount();
	useStore.setState(({ projects }) => ({ projects: [...projects, project("since", "box")] }));
	render(<Corner />);
	await connect(SERVER);
	expect(ipc.read.mock.calls[0][1]).not.toContain("/srv/since");
});

it.each(["{", "7", "null"])("asks about nothing where its list reads %s", async (entry) => {
	const view = render(<Corner />);
	await settled();
	view.unmount();
	const key = "dure-projects-from-before-server-trust-v1";
	expect(JSON.parse(window.localStorage.getItem(key) ?? "")).toContain("box-cedar");
	window.localStorage.setItem(key, entry);
	render(<Corner />);
	await connect(SERVER);
	expect(ipc.read).not.toHaveBeenCalled();
	expect(card()).toBeNull();
});

it("asks again after a link that dropped while the answer was on its way", async () => {
	let fail = (_: unknown) => {};
	ipc.trust.mockReturnValueOnce(new Promise<void>((_, reject) => (fail = reject)));
	render(<Corner />);
	await connect(SERVER);
	await press(t("agents.folderTrust.trust"));
	await connect();
	fail({ code: "backend_transport_eof", message: "gone" });
	await settled();
	expect(ipc.read).toHaveBeenCalledTimes(2);
	await connect(SERVER);
	expect(listed()).toHaveLength(2);
	expect(screen.getByRole<HTMLButtonElement>("button", { name: t("agents.folderTrust.trust") }).disabled).toBe(false);
});

it("trusts nothing on Don't trust, nor on a press that began while the card was new", async () => {
	render(<Corner />);
	act(() => useAskingServers.setState({ servers: new Set([SERVER]) }));
	await settled();
	const trust = screen.getByRole("button", { name: t("agents.folderTrust.trust") });
	fireEvent.pointerDown(trust);
	fireEvent.click(trust, { detail: 1 });
	await act(async () => void (await vi.advanceTimersByTimeAsync(600)));
	expect(card()).not.toBeNull();
	await press(t("agents.folderTrust.dontTrust"));
	expect(card()).toBeNull();
	expect(ipc.trust).not.toHaveBeenCalled();
});

it("can't trust an empty choice", async () => {
	render(<Corner />);
	await connect(SERVER);
	for (const box of screen.getAllByRole("checkbox")) fireEvent.click(box);
	const button = (name: string) => screen.getByRole<HTMLButtonElement>("button", { name });
	expect(button(t("agents.folderTrust.trust")).disabled).toBe(true);
	expect(button(t("agents.folderTrust.dontTrust")).disabled).toBe(false);
});

it("offers to replace another computer's app as a question of its own", async () => {
	ipc.trust.mockRejectedValueOnce({ code: "folder_trust_other_app", message: "refused" });
	render(<Corner />);
	await connect(SERVER);
	await press(t("agents.folderTrust.trust"));
	expect(card()?.textContent).toContain(
		t("settings.mobile.answers.otherAppReplace", { server: SERVER }),
	);
	expect(ipc.toast).not.toHaveBeenCalled();
	await press(t("agents.folderTrust.replace"));
	expect(ipc.trust.mock.calls[1]).toEqual([SERVER, ["/srv/cedar", "/srv/maple"], true]);
	expect(card()).toBeNull();
});

it.each([
	["folder_trust_answer_expired", "agents.earlierProjects.lateAnswer"],
	["folder_trust_not_written", "agents.earlierProjects.failed"],
])("reads the server again after %s, and says what to do", async (code, line) => {
	ipc.trust.mockRejectedValueOnce({ code, message: "/srv/maple: refused" });
	render(<Corner />);
	await connect(SERVER);
	ipc.read
		.mockResolvedValueOnce(onRecord(["cedar", "maple"]))
		.mockResolvedValue(onRecord(["maple"], ["cedar", "oak"]));
	await press(t("agents.folderTrust.trust"));
	expect(ipc.toast.mock.calls).toEqual([[t(line, { server: SERVER })]]);
	expect(listed()).toEqual(["maple/srv/maple"]);
});

it("lets the starts go on that wait on that server", async () => {
	const waits = (operationId: string, accountGone = false): FolderQuestion => ({
		operationId,
		folder: "/srv/cedar",
		provider: "claude",
		account: null,
		agentName: "review",
		askedBy: null,
		askedAtMs: 1,
		accountGone,
		schedule: null,
		server: SERVER,
	});
	ipc.settle.mockResolvedValue({
		state: "retry_required",
		recovery: { error_code: "agent_spawn_waiting_for_folder_trust" },
	});
	// Read once the trust is there: while one waits, its own card has the corner.
	ipc.questions.mockResolvedValue([waits("one"), waits("gone", true)]);
	render(<Corner />);
	await connect(SERVER);
	await press(t("agents.folderTrust.trust"));
	expect(ipc.questions.mock.calls).toEqual([[SERVER]]);
	expect(ipc.settle.mock.calls.map(([question, outcome]) => [question.operationId, outcome])).toEqual([
		["one", "go_on"],
	]);
	// It still waits, on its own card, so nothing is said of it.
	expect(ipc.toast).not.toHaveBeenCalled();
});

it("asks later about those the server can't tell of, and never about trusted ones", async () => {
	ipc.read.mockResolvedValue(onRecord([], ["cedar", "maple"]));
	render(<Corner />);
	await connect(SERVER);
	await connect();
	await connect(SERVER);
	expect(ipc.read.mock.calls[1]).toEqual([SERVER, ["/srv/oak"]]);
	ipc.read.mockResolvedValue(onRecord([], ["oak"]));
	await connect();
	await connect(SERVER);
	await connect();
	await connect(SERVER);
	expect(ipc.read).toHaveBeenCalledTimes(3);
	expect(card()).toBeNull();
});

it("reads again where a read failed, but not a server that can't say", async () => {
	ipc.read.mockRejectedValueOnce({ code: "backend_transport_timeout" });
	render(<Corner />);
	await connect(SERVER);
	await act(async () => void (await vi.advanceTimersByTimeAsync(60_000)));
	expect(listed()).toHaveLength(2);
	expect(ipc.read).toHaveBeenCalledTimes(2);
	ipc.read.mockReset().mockRejectedValue({ code: "backend_transport_capability_missing" });
	await connect();
	await connect(SERVER);
	await act(async () => void (await vi.advanceTimersByTimeAsync(60_000)));
	expect(card()).toBeNull();
	expect(ipc.read).toHaveBeenCalledTimes(1);
});
