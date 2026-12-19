// @vitest-environment jsdom
import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
	BackendForgetDialog,
	BackendRemoveDialog,
} from "@/components/settings/BackendRemoveDialog";
import { t } from "@/lib/i18n";
import type {
	BackendRemovalPlan,
	BackendRemovalPlanRead,
} from "@/lib/platform/backendRemoval";

afterEach(cleanup);

const PATH = "/home/dure/.dure";
const APP_FOLDER = "/home/dure/.local/share/io.hebbian.ade";
const agents = [
	{
		sessionId: "s-login",
		provider: "claude",
		cwd: "/home/dure/work/shop",
		name: "login-there",
		stateKnown: true,
	},
	{
		sessionId: "s-other",
		provider: "codex",
		cwd: "/home/dure/work/api",
		name: "API review",
		stateKnown: true,
	},
	{
		sessionId: "s-unnamed",
		provider: "codex",
		cwd: "/home/dure/work/docs",
		name: null,
		stateKnown: false,
	},
];

const read = (
	stops: Partial<BackendRemovalPlan["stops"]> = {},
	code?: string,
	worktrees: BackendRemovalPlan["keeps"]["worktrees"] = {
		uncommitted: [],
		unread: [],
	},
): BackendRemovalPlanRead => ({
	kind: "plan",
	plan: {
		refusal: code ? { code, message: "the CLI's own sentence" } : null,
		app:
			code === "backend_remove_app_installed"
				? { dataFolder: APP_FOLDER }
				: null,
		stops: { agents: [], schedules: [], phones: [], teams: [], ...stops },
		removes: {
			releases: [{ name: "r", bytes: 1024 * 1024 * 5 }],
			chatRuntime: null,
		},
		keeps: { worktrees, data: { path: PATH } },
	},
});

function open(answers: BackendRemovalPlanRead[], onUpdate?: () => void) {
	const spies = {
		remove: vi.fn(),
		forget: vi.fn(),
		onForget: vi.fn(),
		onClose: vi.fn(),
	};
	const readPlan = vi.fn(
		async () =>
			answers[Math.min(readPlan.mock.calls.length, answers.length) - 1],
	);
	render(
		<BackendRemoveDialog
			name="build-box"
			profileId="build"
			version="0.2.118"
			removal={{ readPlan, remove: spies.remove, forget: spies.forget }}
			agentName={(id) => (id === "s-login" ? "Fix the login flow" : undefined)}
			onUpdate={onUpdate}
			onForget={spies.onForget}
			onClose={spies.onClose}
		/>,
	);
	return { ...spies, readPlan };
}
const button = (key: string) =>
	screen.getByRole("button", { name: t(key) }) as HTMLButtonElement;
const CONFIRM = "settings.backends.remove.confirm";

describe("the dialog that removes a backend", () => {
	it("says where sign-ins stay, in full, and removes after one confirmation", async () => {
		const { remove, onClose } = open([read()]);
		expect(button(CONFIRM).disabled).toBe(true);
		await waitFor(() => expect(button(CONFIRM).disabled).toBe(false));
		const stays = document.querySelector("[data-sign-ins-stay]");
		expect(stays?.textContent).toBe(
			t("settings.backends.remove.stays", { path: PATH }),
		);
		expect(stays?.closest("details")).toBeNull();
		expect(screen.queryByRole("checkbox")).toBeNull();
		fireEvent.click(button(CONFIRM));
		expect(remove).toHaveBeenCalledExactlyOnceWith("build", {
			stopAgents: false,
		});
		expect(onClose).toHaveBeenCalledOnce();
	});

	it("names the running agents, and waits for a tick of its own before it stops them", async () => {
		const { remove } = open([
			read({ agents }, "backend_remove_agents_running"),
		]);
		const tick = (await screen.findByRole("checkbox", {
			name: t("settings.backends.remove.stopAgents", { count: 3 }),
		})) as HTMLInputElement;
		expect(tick.checked).toBe(false);
		expect(button(CONFIRM).disabled).toBe(true);
		const rows = screen.getAllByRole("listitem").map((row) => row.textContent);
		// This app's name for an agent comes before the one it got there.
		expect(rows[0]).toContain("Fix the login flow");
		expect(rows[0]).not.toContain("login-there");
		expect(rows[0]).toContain("~/work/shop");
		// Another computer started these: one has a name there, one has none.
		expect(rows[1]).toContain("API review");
		expect(rows[2]).toContain("Codex");
		expect(rows[2]).toContain(t("settings.backends.remove.agents.maybe"));
		fireEvent.click(button(CONFIRM));
		expect(remove).not.toHaveBeenCalled();
		fireEvent.click(tick);
		fireEvent.click(button(CONFIRM));
		expect(remove).toHaveBeenCalledExactlyOnceWith("build", {
			stopAgents: true,
		});
	});

	const kept = () =>
		screen.getByText(t("settings.backends.remove.keep.label"))
			.nextElementSibling as HTMLElement;

	it("names the worktrees with uncommitted work first, and the ones it couldn't check", async () => {
		open([
			read({}, undefined, {
				uncommitted: ["/home/dure/work/shop/.worktrees/cart", "/srv/api"],
				unread: ["/home/dure/work/docs"],
			}),
		]);
		await waitFor(() => expect(button(CONFIRM).disabled).toBe(false));
		const [uncommitted, unread, rest] = kept().children;
		expect(uncommitted.textContent).toBe(
			`${t("settings.backends.remove.keep.uncommittedMany", { count: 2 })}~/work/shop/.worktrees/cart/srv/api`,
		);
		expect(unread.textContent).toBe(
			`${t("settings.backends.remove.keep.unchecked")}~/work/docs`,
		);
		expect(rest.textContent).toBe(
			t("settings.backends.remove.keep.text", { host: "build-box" }),
		);
	});

	it("says when it couldn't look for uncommitted work, and nothing when there is none", async () => {
		open([read({}, undefined, null)]);
		await screen.findByText(t("settings.backends.remove.keep.notLooked"));
		cleanup();
		open([read()]);
		await waitFor(() => expect(button(CONFIRM).disabled).toBe(false));
		expect(kept().textContent).toBe(
			t("settings.backends.remove.keep.text", { host: "build-box" }),
		);
	});

	it("removes nothing on a server it can't reach: Try again looks once more, and Forget is offered", async () => {
		const { remove, readPlan, onForget } = open([
			{ kind: "unreachable", message: "timed out" },
			read(),
		]);
		await waitFor(() =>
			expect(screen.getByRole("dialog").textContent).toContain(
				t("settings.backends.remove.unreachable.text", { host: "build-box" }),
			),
		);
		expect(screen.queryByRole("button", { name: t(CONFIRM) })).toBeNull();
		fireEvent.click(button("settings.backends.forget.action"));
		expect(onForget).toHaveBeenCalledOnce();
		fireEvent.click(button("settings.backends.remove.tryAgain"));
		await waitFor(() => expect(button(CONFIRM).disabled).toBe(false));
		expect(readPlan).toHaveBeenCalledTimes(2);
		expect(remove).not.toHaveBeenCalled();
	});

	it.each([
		["backend_remove_team_hosted", "team"],
		["backend_remove_app_installed", "app"],
	])("refuses on %s with no button that removes", async (code, why) => {
		open([read({ teams: ["Studio North"] }, code)]);
		await waitFor(() =>
			expect(screen.getByRole("dialog").textContent).toContain(
				// Where the app is in the way, the sentence names its folder.
				t(`settings.backends.remove.refused.${why}`, {
					team: "Studio North",
					folder: APP_FOLDER,
				}),
			),
		);
		expect(screen.queryByRole("button", { name: t(CONFIRM) })).toBeNull();
		expect(button("common.close").disabled).toBe(false);
	});

	it("offers the update first where the server needs one", async () => {
		const onUpdate = vi.fn();
		open([read({}, "backend_remove_update_first")], onUpdate);
		await screen.findByText(
			t("settings.backends.remove.refused.update", { version: "0.2.118" }),
		);
		fireEvent.click(button("common.update"));
		expect(onUpdate).toHaveBeenCalledOnce();
	});
});

describe("the dialog that forgets a backend on this computer", () => {
	const words = (props: { gone: boolean; isHost: boolean }) => {
		const onConfirm = vi.fn();
		render(
			<BackendForgetDialog
				name="gpu-rig"
				{...props}
				onConfirm={onConfirm}
				onClose={() => {}}
			/>,
		);
		return { onConfirm, text: screen.getByRole("dialog").textContent ?? "" };
	};
	const says = (key: string) =>
		t(`settings.backends.forget.${key}`, { host: "gpu-rig" });

	it("never says that a backend it can't reach runs", () => {
		const { text, onConfirm } = words({ gone: false, isHost: true });
		expect(text).toContain(says("nothingChanges"));
		expect(text).not.toContain(says("gone"));
		expect(text).toContain(says("hostStays"));
		fireEvent.click(button("settings.backends.forget.confirm"));
		expect(onConfirm).toHaveBeenCalledOnce();
	});

	it("says that none is left where the server answered so", () => {
		const { text } = words({ gone: true, isHost: false });
		expect(text).toContain(says("gone"));
		expect(text).not.toContain(says("nothingChanges"));
		// No Host is registered for it here, so none stays.
		expect(text).not.toContain(says("hostStays"));
	});
});
