// The scenes of Remove backend (#2245) for backend-host-setup.fixture.tsx, over
// plans as `dure backend remove <ID> --json` gives them: `remove` has the rows that offer it, one that can't be reached
// and one that is gone. On build-box, open Remove backend… in `remove-agents`,
// then click Stop in `remove-stopping` to hold the progress step. `remove-partial`
// and `remove-paused` open on the two outcomes. `remove-quiet`, `remove-reading`,
// `remove-unreachable`, `remove-team`, `remove-app` and `remove-update` answer
// the dialog that Remove backend… opens on build-box, and so do
// `remove-silent`, `remove-hung`, `remove-broken`, `remove-linked`,
// `remove-foreign`, and `remove-rest` after a removal that stopped halfway;
// `remove-stages` has removals under way, stopped halfway and done, and
// `remove-ended` the other ways one ends, `remove-left` a profile that its
// removal couldn't take out here; `remove-long` asks about a server with a long
// name, and `remove-staying` names releases that stay; `remove-worktrees` has many
// worktrees with uncommitted work, `remove-many` more than it shows at once and
// skills, `remove-many-agents` many agents to stop, and in `remove-unlooked` nobody could look
// for any; in `remove-waiting` build-box waits for an older backend to end.
import type {
	BackendRemovalPlan,
	BackendRemovalPlanRead,
} from "@/lib/ipc/dureBackendRemoval";
import {
	type BackendRemoval,
	type BackendRemovalRun,
	useBackendRemovalStore,
} from "@/lib/platform/backendRemoval";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import { useStore } from "@/store";
import { managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { SshHostConfig } from "@/types";

/** The release of this app and of each backend that is up to date. */
export const VERSION = "0.2.131";

/** A backend that waits for the one it replaced to end (#1995). */
export interface WaitingState {
	readonly kind: "waiting";
	readonly sinceMs: number;
	readonly previousRelease: string | null;
	readonly version: string;
}

/** Removing a Host asks in the SSH sidebar; those two scenes are its own. */
export const isRemovalScene = (scene: string) =>
	scene.startsWith("remove") && !["remove-host", "remove-shared"].includes(scene);

const SHOP = "/home/dure/work/shop/.worktrees";
/** A server's plan, as the CLI reports it, with what `changes` says of it. */
const plan = (changes: {
	refusal?: BackendRemovalPlan["refusal"];
	stops?: Partial<BackendRemovalPlan["stops"]>;
	worktrees?: BackendRemovalPlan["keeps"]["worktrees"];
	linked?: readonly string[];
	continues?: boolean;
	staying?: readonly string[];
	skills?: boolean;
	preparation?: Pick<BackendRemovalPlan, "canStopAgents" | "stoppedAgents" | "stopTotal" | "pausedSchedules">;
}): BackendRemovalPlanRead => ({
	kind: "plan",
	plan: {
		token: changes.refusal ? null : "mxtvhe6w-e1075ac5d0b2b6fe",
		refusal: changes.refusal ?? null,
		...changes.preparation,
		continues: changes.continues === true,
		profilesHere: ["build-box"],
		linked: changes.linked ?? [],
		app:
			changes.refusal?.code === "backend_remove_app_installed"
				? { dataFolder: "/home/dure/.local/share/io.hebbian.ade" }
				: null,
		stops: { agents: [], schedules: [], phones: [], teams: [], ...changes.stops },
		removes: {
			releases: [{ name: `${VERSION}+9f2c41d07ab3e815`, bytes: 279_969_792 }],
			leftovers: [],
			commands: ["dure", "dure-control-plane"],
			service: true,
			providerSettings: ["~/.claude.json", "~/.claude/settings.json", "~/.codex/config.toml"],
			chatRuntime: { bytes: 304_087_040 },
		},
		keeps: {
			worktrees:
				changes.worktrees === undefined
					? { uncommitted: [`${SHOP}/search-index`], unread: [] }
					: changes.worktrees,
			data: { path: "/home/dure/.dure" },
			releases: { inUse: changes.staying ?? [], untold: [], changed: [] },
			skills: changes.skills === true,
			lingering: false,
			settingsCopies: [],
		},
	},
});
const REMOVAL_AGENTS = [
	{ sessionId: "s-login", provider: "claude", cwd: "/home/dure/work/shop", name: "login", stateKnown: true },
	{ sessionId: "s-search", provider: "codex", cwd: "/home/dure/work/shop/.worktrees/search-index", name: null, stateKnown: true },
	{ sessionId: "s-elsewhere", provider: "codex", cwd: "/home/dure/work/api", name: "Review the API", stateKnown: false },
	{ sessionId: "s-notes", provider: "claude", cwd: "/home/dure/work/docs", name: "Release notes", stateKnown: true, overSsh: true },
];
const refused = (code: string, message: string) =>
	plan({ refusal: { code, message } });
const schedules = ["nightly-tests", "dependency-check"];
const phones = ["Mina's iPhone", "Studio iPad"];
const running = {
	code: "backend_remove_agents_running",
	message: "These agents are running there. Removing the backend needs them stopped. They stay readable. Agents that Dure runs there over SSH count too.",
};
const before = plan({
	refusal: running,
	preparation: { canStopAgents: true },
	stops: { agents: REMOVAL_AGENTS, schedules, phones },
});
const PLANS: Record<string, BackendRemovalPlanRead> = {
	"remove-agents": before,
	"remove-stopping": before,
	"remove-partial": plan({
		refusal: running,
		preparation: { canStopAgents: true, stoppedAgents: REMOVAL_AGENTS.slice(0, 2), stopTotal: 4, pausedSchedules: schedules },
		stops: { agents: REMOVAL_AGENTS.slice(2).map((agent) => ({ ...agent, cannotStop: true })), phones },
	}),
	"remove-paused": plan({ preparation: { pausedSchedules: schedules }, stops: { phones } }),
	"remove-phones": plan({
		stops: {
			schedules: ["nightly-tests", "dependency-check"],
			phones: ["Mina's iPhone", "Studio iPad"],
		},
	}),
	"remove-rest": plan({ continues: true, worktrees: null }),
	"remove-long": plan({}),
	"remove-long-rest": plan({ continues: true, worktrees: null }),
	"remove-staying": plan({ staying: ["0.2.118"] }),
	"remove-silent": refused("backend_remove_backend_silent", "its backend doesn't answer, so agents may be running there that can't be listed"),
	"remove-hung": refused("backend_remove_hung", "an earlier removal told its backend to stop, and it still runs without answering"),
	"remove-broken": refused("backend_remove_release_broken", "an earlier removal stopped halfway, and the Dure release that has to go on with it is missing there or broken"),
	"remove-linked": plan({
		refusal: { code: "backend_remove_folder_linked", message: "a folder on the way to Dure's files is a link there, and Dure deletes nothing behind one (~/.claude, ~/.codex)" },
		linked: ["~/.claude", "~/.codex"],
	}),
	"remove-foreign": refused("backend_remove_not_installed", "a backend answers there, but dure backend install didn't put it there"),
	"remove-quiet": plan({ worktrees: { uncommitted: [], unread: [] } }),
	"remove-worktrees": plan({
		worktrees: {
			uncommitted: [
				"/home/dure/work/shop",
				...["cart-totals", "search-index", "payment-provider-fallback-for-expired-cards", "login", "faster-images", "tax-rates", "invoices"].map(
					(name) => `${SHOP}/${name}`,
				),
			],
			unread: ["/srv/shared/design-system"],
		},
	}),
	"remove-many": plan({
		skills: true,
		worktrees: {
			uncommitted: [
				"/home/dure/work/shop",
				...["cart-totals", "search-index", "login", "payment-provider-fallback-for-expired-cards", "faster-images", "tax-rates", "invoices", "gift-cards", "refunds", "stock-levels"].map(
					(name) => `${SHOP}/${name}`,
				),
			],
			unread: ["/srv/shared/design-system"],
		},
	}),
	"remove-many-agents": plan({
		refusal: running,
		preparation: { canStopAgents: true },
		stops: {
			agents: Array.from({ length: 14 }, (_, index) => ({
				...REMOVAL_AGENTS[index % REMOVAL_AGENTS.length],
				sessionId: `s-${index}`,
				name: `Agent ${index + 1}`,
			})),
		},
	}),
	"remove-unlooked": plan({ worktrees: null }),
	"remove-unreachable": {
		kind: "unreachable",
		message:
			"that server can't be reached, so nothing there was removed or changed (ssh: connect to host build.example.test port 22: Operation timed out)",
	},
	"remove-team": plan({
		refusal: { code: "backend_remove_team_hosted", message: "that backend hosts a team, whose members would lose it (Studio North)" },
		stops: { teams: ["Studio North"] },
	}),
	"remove-app": plan({
		refusal: {
			code: "backend_remove_app_installed",
			message:
				"the Dure app is or was used in that account, and the app would start its backend again. Remove the app there first, and its folder if that is still there (~/.local/share/io.hebbian.ade)",
		},
	}),
	"remove-update": plan({
		refusal: { code: "backend_remove_update_first", message: "that server runs Dure 0.2.118, which can't say which of its releases are in use. Update it first" },
	}),
};
/** What the page does in `scene`: it reads the scene's plan and changes nothing. */
export const removalIn = (scene: string): BackendRemoval => ({
	readPlan: (_profileId, stop) => {
		if (stop) {
			stop.onStage("agents");
			if (scene === "remove-stopping") return new Promise(() => {});
		}
		const answer = PLANS[stop ? scene === "remove-partial" ? "remove-paused" : "remove-partial" : scene];
		return answer ? Promise.resolve(answer) : new Promise(() => {});
	},
	remove: () => {},
	resumeSchedules: () => Promise.resolve(),
	lookAgain: () => Promise.resolve(),
	forget: () => {},
});

/** The Hosts, backends and agents of a removal's scene, and its removals. */
export function seedRemoval(
	scene: string,
	{ build, gpu, ci, lab, oldVm }: Record<"build" | "gpu" | "ci" | "lab" | "oldVm", SshHostConfig>,
	backend: (
		profileId: string,
		hostOf: SshHostConfig,
		state:
			| { kind: "current" | "behind"; version: string }
			| { kind: "unreachable" | "gone" }
			| WaitingState,
	) => BackendStatus,
) {
	const version = scene === "remove-update" ? "0.2.118" : VERSION;
	useStore.setState({
		sshHosts: [
			scene.startsWith("remove-long")
				? { ...build, name: "studio-render-workstation-in-the-back-office.example.test" }
				: build,
			gpu,
			ci,
			lab,
		],
		agents: REMOVAL_AGENTS.slice(0, 2).map(({ sessionId }, index) =>
			managedAgentFixture({
				id: sessionId,
				name: sessionId,
				displayName: ["Fix the login flow", "Search index"][index],
				sessionId,
				runtimeBinding: managedBindingFixture({ sessionId }),
			}),
		),
	});
	const stages = ["remove-stages", "remove-ended", "remove-left"].includes(scene);
	useBackendCompatibilityStore.setState({
		backends: [
			backend(
				"build-box",
				build,
				scene === "remove-waiting"
					? { kind: "waiting", sinceMs: Date.now() - 185_000, previousRelease: "0.2.118", version }
					: { kind: scene === "remove-update" ? "behind" : "current", version },
			),
			backend("gpu-rig", gpu, stages ? { kind: "current", version: VERSION } : { kind: "unreachable" }),
			backend("ci-runner", ci, { kind: stages ? "current" : "behind", version: stages ? VERSION : "0.2.118" }),
			...(stages ? [] : [backend("old-vm", oldVm, { kind: "gone" as const })]),
		],
	});
	if (stages) {
		const NOTHING_STAYS = {
			inUse: [],
			untold: [],
			changed: [],
			misplaced: [],
			lingering: false,
			settingsCopies: [],
		};
		const confirmed = {
			hostId: undefined,
			keptPath: "/home/dure/.dure",
			phones: [],
			stays: NOTHING_STAYS,
		};
		const done = {
			phase: "done",
			hostId: lab.id,
			keptPath: "/home/dure/.dure",
			untoldPhones: ["Mina's iPhone"],
			maybeUntoldPhones: [],
			stays: {
				...NOTHING_STAYS,
				untold: ["0.2.112"],
				inUse: ["0.2.118"],
				changed: ["0.2.109"],
				misplaced: [
					"/home/dure/.local/share/hebbian-ide-cli/.remove.0.2.101+5c1d9e07b2a4f366.3f9c02ab",
				],
			},
			profilesLeft: [],
		} as const;
		const runs: Record<string, BackendRemovalRun> =
			scene === "remove-left"
				? {
						"build-box": { ...done, hostId: build.id, profilesLeft: ["build-box"] },
						"gpu-rig": {
							...done,
							hostId: gpu.id,
							untoldPhones: [],
							stays: NOTHING_STAYS,
							profilesLeft: ["gpu-rig"],
						},
					}
			: scene === "remove-ended"
				? {
						"build-box": {
							phase: "kept",
							lost: [
								{
									what: "settings",
									command: "dure integration install --global --approve-global-config",
									there: true,
								},
							],
						},
						"ci-runner": {
							phase: "stopped",
							stage: "files",
							goesOn: true,
							lost: [],
							detail: "ssh exited with status 255",
							confirmed,
						},
						"lab-server": {
							...done,
							untoldPhones: [],
							maybeUntoldPhones: scene === "remove-ended" ? ["Studio iPad"] : [],
							stays: {
								...NOTHING_STAYS,
								lingering: true,
								settingsCopies: ["~/.codex/config.toml.before-dure-2026-12-19"],
							},
						},
					}
				: {
						"build-box": { phase: "running", stage: "backend", lost: [] },
						"gpu-rig": {
							phase: "stopped",
							stage: "phones",
							goesOn: false,
							confirmed,
							lost: [
								{ what: "service", command: "dure backend update gpu-rig", there: false },
								{
									what: "settings",
									command: "dure integration install --global --approve-global-config",
									there: true,
								},
								{ what: "phones", command: null, there: false },
							],
							detail:
								"the removal stopped before it was through, and can be run again: it goes on from what is left (ssh: connect to host gpu.example.test port 22: Connection reset by peer)",
						},
						"ci-runner": {
							phase: "stopped",
							stage: "files",
							goesOn: false,
							confirmed,
							lost: [],
							detail: "these couldn't be deleted: /home/dure/.cache/dure-backend (EACCES)",
						},
						"lab-server": done,
					};
		useBackendRemovalStore.setState({
			runs,
			notBegun:
				scene === "remove-ended"
					? {
							"gpu-rig": { why: "older", detail: "" },
							"build-box": { why: "old", detail: "" },
						}
					: {},
			notForgotten:
				scene === "remove-left"
					? { "gpu-rig": "backend profiles couldn't be written: no space left on device" }
					: {},
		});
	}
}
