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
	toast: vi.fn(),
}));
vi.mock("@/lib/ipc/dureFolderQuestions", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureFolderQuestions")>()),
	readServerProjectTrust: ipc.read,
	trustServerProjects: ipc.trust,
	settleFolderQuestion: ipc.settle,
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
	asked: asked.map((name) => `/srv/${name}`),
	trusted: trusted.map((name) => `/srv/${name}`),
});

function Corner({ questions = [], hidden = false }: { questions?: FolderQuestion[]; hidden?: boolean }) {
	const { waiting, answered, read } = useEarlierProjects(true);
	return (
		<EarlierProjectsCorner
			waiting={waiting}
			hidden={hidden}
			questions={questions}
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
	card() &&
	within(card() as HTMLElement)
		.getAllByRole("checkbox")
		.map((box) => (box as HTMLInputElement).labels?.[0]?.textContent);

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
	expect(ipc.read).toHaveBeenCalledTimes(1);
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
	const none = t("agents.earlierProjects.trustSome", { count: 0 });
	expect(screen.getByRole<HTMLButtonElement>("button", { name: none }).disabled).toBe(true);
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
	ipc.read.mockResolvedValue(onRecord(["maple"], ["cedar", "oak"]));
	await press(t("agents.folderTrust.trust"));
	expect(ipc.toast.mock.calls).toEqual([[t(line, { server: SERVER })]]);
	expect(listed()).toEqual(["maple/srv/maple"]);
});

it("lets the starts go on that wait on that server", async () => {
	const waits = (operationId: string, server?: string, accountGone = false): FolderQuestion => ({
		operationId,
		folder: "/srv/cedar",
		provider: "claude",
		account: null,
		agentName: "review",
		askedBy: null,
		askedAtMs: 1,
		accountGone,
		schedule: null,
		...(server ? { server } : {}),
	});
	ipc.settle.mockResolvedValue({
		state: "retry_required",
		recovery: { error_code: "agent_spawn_waiting_for_folder_trust" },
	});
	render(
		<Corner questions={[waits("one", SERVER), waits("gone", SERVER, true), waits("here"), waits("two", "other")]} />,
	);
	await connect(SERVER);
	await press(t("agents.folderTrust.trust"));
	expect(ipc.settle.mock.calls.map(([question, outcome]) => [question.operationId, outcome])).toEqual([
		["one", "go_on"],
	]);
	// It still waits, on its own card, so nothing is said of it.
	expect(ipc.toast).not.toHaveBeenCalled();
});

it("asks nothing more once every project there is trusted, and later where the server can't tell", async () => {
	ipc.read.mockResolvedValue(onRecord([], ["cedar", "maple"]));
	render(<Corner />);
	await connect(SERVER);
	await connect();
	await connect(SERVER);
	expect(ipc.read).toHaveBeenCalledTimes(2);
	ipc.read.mockResolvedValue(onRecord([], ["cedar", "maple", "oak"]));
	await connect();
	await connect(SERVER);
	await connect();
	await connect(SERVER);
	expect(ipc.read).toHaveBeenCalledTimes(3);
	expect(card()).toBeNull();
});

it("asks nothing where a server can't be read", async () => {
	ipc.read.mockRejectedValue({ code: "backend_transport_capability_missing" });
	render(<Corner />);
	await connect(SERVER);
	expect(card()).toBeNull();
});
