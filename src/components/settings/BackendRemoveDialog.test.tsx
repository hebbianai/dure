// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
	within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
	BackendForgetDialog,
	BackendRemoveDialog,
} from "@/components/settings/BackendRemoveDialog";
import { currentLang, listOf, setLang, t } from "@/lib/i18n";
import type { BackendRemoval } from "@/lib/platform/backendRemoval";
import type {
	BackendRemovalPlan,
	BackendRemovalPlanRead,
} from "@/lib/ipc/dureBackendRemoval";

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
	more: Partial<BackendRemovalPlan> = {},
): BackendRemovalPlanRead => ({
	kind: "plan",
	plan: {
		token: code ? null : "t-1",
		profilesHere: ["build"],
		continues: false,
		linked: [],
		refusal: code ? { code, message: "the CLI's own sentence" } : null,
		app:
			code === "backend_remove_app_installed"
				? { dataFolder: APP_FOLDER }
				: null,
		stops: { agents: [], schedules: [], phones: [], teams: [], ...stops },
		removes: {
			releases: [{ name: "r", bytes: 1024 * 1024 * 5 }],
			leftovers: [],
			commands: ["dure"],
			service: true,
			providerSettings: ["~/.claude.json", "~/.codex/config.toml"],
			chatRuntime: null,
		},
		keeps: {
			worktrees,
			data: { path: PATH },
			releases: { inUse: [], untold: [], changed: [] },
			skills: false,
			lingering: false,
			settingsCopies: [],
		},
		...more,
	},
});

function open(
	answers: BackendRemovalPlanRead[],
	onUpdate: () => void = () => {},
) {
	const spies = {
		remove: vi.fn(),
		resumeSchedules: vi.fn(async () => {}),
		lookAgain: vi.fn(),
		forget: vi.fn(),
		onForget: vi.fn(),
		onClose: vi.fn(),
	};
	const readPlan = vi.fn<BackendRemoval["readPlan"]>(
		async (): Promise<BackendRemovalPlanRead> =>
			answers[Math.min(readPlan.mock.calls.length, answers.length) - 1],
	);
	render(
		<BackendRemoveDialog
			name="build-box"
			profileId="build"
			hostId="ssh-1"
			version="0.2.118"
			removal={{ readPlan, ...spies }}
			agentName={(id) => (id === "s-login" ? "Fix the login flow" : undefined)}
			onUpdate={onUpdate}
			onForget={spies.onForget}
			onClose={spies.onClose}
		/>,
	);
	return { ...spies, readPlan };
}
const button = (key: string) =>
	screen.getByRole("button", {
		name: t(key, { host: "build-box" }),
	}) as HTMLButtonElement;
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
		expect(remove).toHaveBeenCalledExactlyOnceWith(
			{ profileId: "build", hostId: "ssh-1" },
			expect.objectContaining({ token: "t-1" }),
			[],
		);
		expect(onClose).toHaveBeenCalledOnce();
	});

	it("names the running agents to stop first, removes nothing, and looks again", async () => {
		const { remove, readPlan } = open([
			read({ agents }, "backend_remove_agents_running"),
			read(),
		]);
		await screen.findByText(t("settings.backends.remove.refused.agents"));
		expect(screen.getByRole("dialog").textContent).toContain(
			"dure stop AGENT --keep --backend build",
		);
		expect(screen.queryByText(/Stop these/)).toBeNull();
		expect(
			screen.queryByRole("button", {
				name: t("settings.backends.remove.agents.stopMany", {
					count: agents.length,
				}),
			}),
		).toBeNull();
		const rows = screen.getAllByRole("listitem").map((row) => row.textContent);
		// This app's name for an agent comes before the one it got there.
		expect(rows[0]).toContain("Fix the login flow");
		expect(rows[0]).not.toContain("login-there");
		expect(rows[0]).toContain("~/work/shop");
		// Another computer started these: one has a name there, one has none.
		expect(rows[1]).toContain("API review");
		expect(rows[2]).toContain("Codex");
		expect(rows[2]).toContain(t("settings.backends.remove.agents.maybe"));
		expect(
			screen.queryByRole("button", { name: t(CONFIRM, { host: "build-box" }) }),
		).toBeNull();
		fireEvent.click(button("settings.backends.remove.tryAgain"));
		await waitFor(() => expect(button(CONFIRM).disabled).toBe(false));
		expect(readPlan).toHaveBeenCalledTimes(2);
		expect(remove).not.toHaveBeenCalled();
	});

	describe("preparing the removal", () => {
		beforeEach(() => {
			const language = currentLang();
			setLang("en");
			return () => setLang(language);
		});
		const running = (
			listed: BackendRemovalPlan["stops"]["agents"],
			more: Partial<BackendRemovalPlan> = {},
		) =>
			read({ agents: listed }, "backend_remove_agents_running", undefined, {
				canStopAgents: true,
				...more,
			});
		const pendingPlan = () => {
			let resolve!: (answer: BackendRemovalPlanRead) => void;
			const promise = new Promise<BackendRemovalPlanRead>((done) => {
				resolve = done;
			});
			return { promise, resolve };
		};
		const stopOne = "Stop this agent and continue";
		const stopSeveral = "Stop these 3 agents and continue";

		it("shows real progress for the exact sessions, then waits for confirmation of the new plan", async () => {
			const { readPlan, remove, resumeSchedules } = open([running(agents)]);
			const pending = pendingPlan();
			readPlan.mockReturnValueOnce(pending.promise);
			const stop = (await screen.findByRole("button", {
				name: stopSeveral,
			})) as HTMLButtonElement;
			expect(
				screen.getByText(
					"These agents are running there. Removing the backend needs them stopped. They stay readable.",
				),
			).toBeTruthy();
			expect(screen.queryByText(/over SSH/)).toBeNull();
			fireEvent.click(stop);
			expect(stop.disabled).toBe(true);
			expect(screen.getByText("Pausing its schedules…")).toBeTruthy();
			const request = readPlan.mock.calls[1][1];
			expect(request?.sessionIds).toEqual(agents.map((a) => a.sessionId));
			act(() => request?.onStage("agents"));
			expect(screen.getByText("Stopping agents…")).toBeTruthy();
			await act(async () =>
				pending.resolve(
					read({}, undefined, undefined, {
						pausedSchedules: ["a", "b"],
						token: "fresh",
					}),
				),
			);
			expect(
				screen.getAllByText(
					"Its 2 schedules are paused. Cancel turns them on again.",
				),
			).toHaveLength(1);
			expect(remove).not.toHaveBeenCalled();
			fireEvent.click(button(CONFIRM));
			expect(remove).toHaveBeenCalledExactlyOnceWith(
				{ profileId: "build", hostId: "ssh-1" },
				expect.objectContaining({ token: "fresh" }),
				["a", "b"],
			);
			// The removal goes on, so nothing turns them on again.
			cleanup();
			await act(async () => {});
			expect(resumeSchedules).not.toHaveBeenCalled();
		});

		it("turns the schedules it paused on again when the plan is cancelled", async () => {
			const { resumeSchedules } = open([
				running([agents[0]]),
				running([agents[0]], { pausedSchedules: ["daily"], stopError: "why" }),
				read({}, undefined, undefined, { pausedSchedules: ["nightly"] }),
			]);
			fireEvent.click(await screen.findByRole("button", { name: stopOne }));
			await screen.findByText("why");
			fireEvent.click(screen.getByRole("button", { name: stopOne }));
			await screen.findByText(
				"Its 2 schedules are paused. Cancel turns them on again.",
			);
			expect(resumeSchedules).not.toHaveBeenCalled();
			cleanup();
			await waitFor(() =>
				expect(resumeSchedules).toHaveBeenCalledExactlyOnceWith("build", [
					"daily",
					"nightly",
				]),
			);
		});

		it("turns on again what may have been paused when the server stops answering", async () => {
			const { resumeSchedules } = open([
				read(
					{ agents: [agents[0]], schedules: ["daily"] },
					"backend_remove_agents_running",
					undefined,
					{ canStopAgents: true },
				),
				{ kind: "unreachable", message: "timed out" },
			]);
			fireEvent.click(await screen.findByRole("button", { name: stopOne }));
			await screen.findByText("timed out");
			cleanup();
			await waitFor(() =>
				expect(resumeSchedules).toHaveBeenCalledExactlyOnceWith("build", [
					"daily",
				]),
			);
		});

		it("touches no schedule when it closes without having paused one", async () => {
			const { resumeSchedules } = open([running([agents[0]])]);
			await screen.findByRole("button", { name: stopOne });
			cleanup();
			await act(async () => {});
			expect(resumeSchedules).not.toHaveBeenCalled();
		});

		it("says before the press that the schedules are paused too", async () => {
			open([
				read(
					{ agents: [agents[0]], schedules: ["daily", "nightly"] },
					"backend_remove_agents_running",
					undefined,
					{ canStopAgents: true },
				),
			]);
			await screen.findByRole("button", { name: stopOne });
			expect(
				screen.getByText(/They stay readable\. Its 2 schedules are paused first\.$/),
			).toBeTruthy();
		});

		it("shows partial results, retries just the rest and remembers the pause on the final plan", async () => {
			const left = { ...agents[1], overSsh: true, cannotStop: true };
			const { readPlan } = open([
				running(agents),
				running([left], {
					stoppedAgents: agents.slice(0, 2),
					stopTotal: 3,
					pausedSchedules: ["daily"],
				}),
				read(),
			]);
			fireEvent.click(await screen.findByRole("button", { name: stopSeveral }));
			await screen.findByText("2 of 3 agents are stopped.");
			expect(screen.getByText(/^Dure can't stop these/).textContent).toBe(
				"Dure can't stop these from here. Stop them on build-box, then try again.",
			);
			expect(
				screen.getByText(/Agents that Dure runs there over SSH count too\.$/),
			).toBeTruthy();
			expect(screen.getAllByRole("listitem")).toHaveLength(1);
			expect(screen.queryByRole("button", { name: stopOne })).toBeNull();
			fireEvent.click(screen.getByRole("button", { name: "Try again" }));
			await screen.findByText(
				"Its 1 schedule is paused. Cancel turns it on again.",
			);
			expect(readPlan.mock.calls[2][1]?.sessionIds).toEqual(["s-other"]);
		});

		it("lists a newcomer for another decision and shows the backend's pause refusal", async () => {
			const { readPlan } = open([
				running([agents[0]]),
				running([agents[1]]),
				running([agents[1]], { stopError: "The schedule changed." }),
			]);
			fireEvent.click(await screen.findByRole("button", { name: stopOne }));
			await screen.findByText("API review");
			expect(readPlan.mock.calls[1][1]?.sessionIds).toEqual(["s-login"]);
			expect(screen.queryByText(/can't stop/)).toBeNull();
			fireEvent.click(screen.getByRole("button", { name: stopOne }));
			await screen.findByText("The schedule changed.");
			expect(readPlan.mock.calls[2][1]?.sessionIds).toEqual(["s-other"]);
		});

		it("names only the agent it could not stop when a new one also arrived", async () => {
			open([running([{ ...agents[2], cannotStop: true }, agents[1]])]);
			const note = await screen.findByText(/Dure can't stop these from here/);
			expect(note.textContent).toBe(
				"Dure can't stop these from here: s-unnamed. Stop them on build-box, then try again.",
			);
			const rows = screen.getAllByRole("listitem");
			expect(rows).toHaveLength(2);
			expect(rows[0].textContent).toContain("s-unnamed");
		});

		it("tells what happens to an active schedule when removing without a stop attempt", async () => {
			open([read({ schedules: ["daily"] })]);
			await screen.findByText("1 schedule stops.");
		});

		it("can close during a stop without confirming its late plan", async () => {
			const { readPlan, onClose, remove, resumeSchedules } = open([
				running([agents[0]]),
			]);
			const pending = pendingPlan();
			readPlan.mockReturnValueOnce(pending.promise);
			fireEvent.click(await screen.findByRole("button", { name: stopOne }));
			fireEvent.click(button("common.cancel"));
			expect(onClose).toHaveBeenCalledOnce();
			cleanup();
			await act(async () => {
				readPlan.mock.calls[1][1]?.onStage("agents");
				pending.resolve(
					read({}, undefined, undefined, { pausedSchedules: ["late"] }),
				);
			});
			expect(resumeSchedules).toHaveBeenCalledExactlyOnceWith("build", [
				"late",
			]);
			expect(remove).not.toHaveBeenCalled();
			expect(readPlan).toHaveBeenCalledTimes(2);
		});
	});

	it("names the releases that stay as clearly as what goes, and why", async () => {
		const plain = read();
		if (plain.kind !== "plan") throw new Error("no plan");
		open([
			{
				kind: "plan",
				plan: {
					...plain.plan,
					keeps: {
						...plain.plan.keeps,
						releases: {
							inUse: ["0.2.144"],
							untold: ["0.2.130"],
							changed: ["0.2.118"],
						},
					},
				},
			},
		]);
		await waitFor(() => expect(button(CONFIRM).disabled).toBe(false));
		expect(kept().textContent).toContain(
			t("settings.backends.remove.done.releases", { releases: "0.2.144" }),
		);
		// Not "in use", as nobody could say so.
		expect(kept().textContent).toContain(
			t("settings.backends.remove.done.untold", { releases: "0.2.130" }),
		);
		expect(kept().textContent).toContain(
			t("settings.backends.remove.done.changed", { releases: "0.2.118" }),
		);
	});

	const goes = () =>
		screen.getByText(t("settings.backends.remove.removes.label"))
			.nextElementSibling?.textContent;

	it("says everything that goes: there, in the agents' settings, and each profile here", async () => {
		const say = (key: string, values?: Record<string, string>) =>
			t(`settings.backends.remove.removes.${key}`, values);
		open([
			read({}, undefined, undefined, { profilesHere: ["build", "build-2"] }),
		]);
		await waitFor(() => expect(button(CONFIRM).disabled).toBe(false));
		expect(goes()).toBe(
			say("text", {
				parts: listOf([
					say("releases"),
					say("commands"),
					say("service"),
					say("settings", { agents: listOf(["Claude", "Codex"]) }),
					say("rest"),
				]),
			}) + say("profiles", { profiles: listOf(["build", "build-2"]) }),
		);
		cleanup();
		const bare = read();
		if (bare.kind !== "plan") throw new Error("no plan");
		open([
			{
				kind: "plan",
				plan: {
					...bare.plan,
					removes: {
						...bare.plan.removes,
						service: false,
						providerSettings: [],
					},
				},
			},
		]);
		await waitFor(() => expect(button(CONFIRM).disabled).toBe(false));
		expect(goes()).not.toContain(say("service"));
		expect(goes()).not.toContain("Claude");
		expect(goes()).toContain(say("profile", { profiles: "build" }));
	});

	it("never shows a list that nobody could read as an empty one", async () => {
		open([read({ phones: null })]);
		await screen.findByText(t("settings.backends.remove.refused.unknown"));
		expect(
			screen.queryByRole("button", { name: t(CONFIRM, { host: "build-box" }) }),
		).toBeNull();
	});

	it("says so when this computer has no profile for it any more", async () => {
		open([{ kind: "forgotten", message: "no such profile" }]);
		await screen.findByText(t("settings.backends.remove.refused.forgotten"));
		expect(button("common.close").disabled).toBe(false);
		expect(
			screen.queryByRole("button", {
				name: t("settings.backends.remove.tryAgain"),
			}),
		).toBeNull();
	});

	it("finishes a removal that stopped halfway, and says that nothing more is lost", async () => {
		const { remove } = open([read({}, undefined, null, { continues: true })]);
		await screen.findByText(t("settings.backends.remove.continues"));
		expect(
			screen.queryByText(t("settings.backends.remove.lose.label")),
		).toBeNull();
		fireEvent.click(button("settings.backends.remove.confirmRest"));
		expect(remove).toHaveBeenCalledOnce();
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
			`${t("settings.backends.remove.keep.text")} ${t("settings.backends.remove.keep.host", { host: "build-box" })}`,
		);
	});

	it("shows up to eight worktrees, and the first six of more with a button for the rest", async () => {
		const many = (count: number) =>
			Array.from({ length: count }, (_, index) => `/srv/w${index + 1}`);
		const shown = (which: string) =>
			[...kept().querySelectorAll(`[data-worktrees-kept=${which}] li`)].map(
				(folder) => folder.textContent,
			);
		open([read({}, undefined, { uncommitted: many(9), unread: many(8) })]);
		await waitFor(() => expect(button(CONFIRM).disabled).toBe(false));
		expect(shown("uncommitted")).toEqual(many(6));
		expect(shown("unread")).toEqual(many(8));
		fireEvent.click(
			screen.getByRole("button", {
				name: t("settings.backends.remove.keep.more", { count: 3 }),
			}),
		);
		expect(shown("uncommitted")).toEqual(many(9));
		expect(within(kept()).queryByRole("button")).toBeNull();
	});

	it("names the skills there, which only a command takes out that goes too", async () => {
		const skills = t("settings.backends.remove.keep.skills");
		const plain = read();
		if (plain.kind !== "plan") throw new Error("no plan");
		const { plan } = plain;
		open([
			{
				kind: "plan",
				plan: { ...plan, keeps: { ...plan.keeps, skills: true } },
			},
		]);
		await waitFor(() => expect(button(CONFIRM).disabled).toBe(false));
		expect(kept().textContent).toContain(skills);
		cleanup();
		open([plain]);
		await waitFor(() => expect(button(CONFIRM).disabled).toBe(false));
		expect(kept().textContent).not.toContain(skills);
	});

	it("says that nothing stays in Dure where the server is no Host here", async () => {
		open([read()]);
		await waitFor(() => expect(button(CONFIRM).disabled).toBe(false));
		expect(kept().textContent).toContain("build-box");
		cleanup();
		render(
			<BackendRemoveDialog
				name="build-box"
				profileId="build"
				hostId={undefined}
				version={null}
				removal={{
					readPlan: async () => read(),
					remove: vi.fn(),
					resumeSchedules: vi.fn(),
					lookAgain: vi.fn(),
					forget: vi.fn(),
				}}
				agentName={() => undefined}
				onUpdate={() => {}}
				onForget={() => {}}
				onClose={() => {}}
			/>,
		);
		await waitFor(() => expect(button(CONFIRM).disabled).toBe(false));
		expect(kept().textContent).toBe(t("settings.backends.remove.keep.text"));
	});

	it("says when it couldn't look for uncommitted work, and nothing when there is none", async () => {
		open([read({}, undefined, null)]);
		await screen.findByText(t("settings.backends.remove.keep.notLooked"));
		cleanup();
		open([read()]);
		await waitFor(() => expect(button(CONFIRM).disabled).toBe(false));
		expect(kept().textContent).toBe(
			`${t("settings.backends.remove.keep.text")} ${t("settings.backends.remove.keep.host", { host: "build-box" })}`,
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
		expect(
			screen.queryByRole("button", { name: t(CONFIRM, { host: "build-box" }) }),
		).toBeNull();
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
		expect(
			screen.queryByRole("button", { name: t(CONFIRM, { host: "build-box" }) }),
		).toBeNull();
		expect(button("common.close").disabled).toBe(false);
	});

	it.each([
		["backend_remove_update_first", "update"],
		["backend_remove_backend_silent", "silent"],
		["backend_remove_release_broken", "broken"],
	])("offers the update that gets past %s", async (code, why) => {
		const onUpdate = vi.fn();
		open([read({}, code)], onUpdate);
		await screen.findByText(
			t(`settings.backends.remove.refused.${why}`, { version: "0.2.118" }),
		);
		fireEvent.click(button("common.update"));
		expect(onUpdate).toHaveBeenCalledOnce();
	});

	it("names the command that shows a backend that hangs, and the link in the way", async () => {
		open([read({}, "backend_remove_hung")]);
		await screen.findByText(t("settings.backends.remove.refused.hung"));
		expect(screen.getByRole("dialog").textContent).toContain(
			"dure backend previous",
		);
		cleanup();
		open([
			read({}, "backend_remove_folder_linked", undefined, {
				linked: ["~/.claude", "~/.codex"],
			}),
		]);
		await waitFor(() =>
			expect(screen.getByRole("dialog").textContent).toContain(
				t("settings.backends.remove.refused.linked", {
					folder: listOf(["~/.claude", "~/.codex"]),
				}),
			),
		);
		// Each folder stands for itself, and the "and" between them doesn't.
		expect(
			Array.from(
				screen.getByRole("dialog").querySelectorAll("span.font-mono"),
				(chip) => chip.textContent,
			),
		).toEqual(["~/.claude", "~/.codex"]);
	});

	it("offers to forget one that is gone from its server", async () => {
		const { forget } = open([read({}, "backend_remove_nothing_there")]);
		await waitFor(() =>
			expect(screen.getByRole("dialog").textContent).toContain(
				t("settings.backends.forget.gone", { host: "build-box" }),
			),
		);
		fireEvent.click(button("settings.backends.forget.confirm"));
		expect(forget).toHaveBeenCalledExactlyOnceWith("build");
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
