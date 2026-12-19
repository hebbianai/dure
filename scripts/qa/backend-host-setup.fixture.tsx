// Settings → Backends with SSH Hosts, its Set up confirmation, and Add Host's
// offer (#1949, #2245), over the canned backend of `pnpm ui:capture`.
// `?scene=` picks what shows: `page` (the default) lists every kind of row,
// a backend this computer pinned again by itself after another computer
// updated it and two it didn't, for another install and an older release
// (#1995),
// `empty` only Hosts without a backend, `confirm-checking`, `confirm-ready`,
// `confirm-refused`, `confirm-key` and `confirm-lingering` (a Host whose
// agents stop at logout, #1948) open the confirmation in each state,
// `lingering` has that Host's row after it, a Set up and an Update the host
// refused to let keep running, `add-host` opens Add Host, `remove-host` shows
// the SSH sidebar, where removing build-box asks first, and `shared` has a
// second Host at build-box's address, which has no backend of its own.
// `shared-both` has the backend set up for that Host too, with its messages on
// through build-box (#2498); `shared-refused` has them turned on there after the
// page read them, so turning them on for the other Host is refused, and
// `remove-shared` shows the SSH sidebar, where removing build-box stops them,
// which `shared-stopped` says on the other Host's row afterwards.
// `shared-relay` has gpu-rig's messages on as well, and a relay to it from
// build-box's backend, which both its Hosts' rows show.
// `gone` has build-box's server answer without Dure on it, a
// profile of no Host whose backend is gone too, and gpu-rig's server give no
// answer. `pins-one` has build-box's profile pin
// no host key (#2232), `pins-many` three such profiles (one Pin again…
// waiting on the key card, one the CLI refused, one linked to no Host), and
// `pins-card` the corner's key card Pin again… waits on. `jump-hosts` has one
// backend for each way a jump host stops the route to it (#2458), and one
// nothing is known about. `?lang=ko` reads it in Korean, and `?width=` sets the
// page's width.
//
// Remove backend (#2245), over plans as `dure backend remove <ID> --json`
// gives them: `remove` has the rows that offer it, one that can't be reached
// and one that is gone; `remove-agents`, `remove-quiet`, `remove-reading`,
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
// for any; `agents-gone` is the Work list
// with agents on a backend that is gone and on one that can't be reached.
import { createRoot } from "react-dom/client";
import { BackendsPage } from "@/components/settings/BackendsPage";
import { AddSshHostDialog } from "@/components/ssh/SshHostDialogs";
import { SshKeyAskCorner } from "@/components/ssh/SshKeyAskCorner";
import { SshPane } from "@/components/ssh/SshPane";
import { WorkPane } from "@/components/work/WorkPane";
import type { FailedJumpHost } from "@/lib/ipc/dureBackendJumpHost";
import { ensureLangLoaded, type Lang, setLang } from "@/lib/i18n";
import {
	askBackendSetup,
	hostRunKey,
	useBackendActionStore,
} from "@/lib/platform/backendActions";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { noteMessagesStopped } from "@/lib/settings/stoppedMessages";
import type { BackendFailedCheck } from "@/lib/platform/backendReleaseWatch";
import type {
	BackendRemovalPlan,
	BackendRemovalPlanRead,
} from "@/lib/ipc/dureBackendRemoval";
import {
	type BackendRemoval,
	type BackendRemovalRun,
	useBackendRemovalStore,
} from "@/lib/platform/backendRemoval";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import { useStore } from "@/store";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { Agent, SshHostConfig } from "@/types";
import "@/index.css";

const query = new URLSearchParams(location.search);
const scene = query.get("scene") ?? "page";
const pins = scene.startsWith("pins-");
const removes = scene.startsWith("remove") && scene !== "remove-host";
/** Two Hosts of one backend. */
const both = [
	"shared-both",
	"shared-refused",
	"remove-shared",
	"shared-stopped",
	"shared-relay",
].includes(scene);
const lang = (query.get("lang") ?? "en") as Lang;
const VERSION = "0.2.131";
const WIDTH = Number(query.get("width") ?? 720);

const host = (
	id: string,
	name: string,
	address: string,
	overrides: Partial<SshHostConfig> = {},
): SshHostConfig => ({
	id,
	name,
	host: address,
	port: 22,
	user: "dure",
	auth: "auto",
	...overrides,
});
const HOSTS = [
	host("ssh-build", "build-box", "build.example.test"),
	host("ssh-gpu", "gpu-rig", "gpu.example.test"),
	host("ssh-lab", "lab-server", "lab.example.test"),
	host("ssh-staging", "staging", "staging.example.test"),
	host("ssh-laptop", "old-laptop", "laptop.example.test", { auth: "password" }),
	host("ssh-ci", "ci-runner", "ci.example.test"),
	// Its backend was set up while it answered at another address.
	host("ssh-mini", "mac-mini", "10.0.0.9"),
];
// Registered again by hand at build-box's address.
const TWIN = host("ssh-build-2", "build-box-2", "build.example.test");
// Backends another generation replaced, which weren't pinned again by
// themselves: another install runs on the first, an older release on the
// second.
const REPLACED_ELSEWHERE = [
	host("ssh-nas", "nas", "nas.example.test"),
	host("ssh-edge", "edge-box", "edge.example.test"),
];
/** When another computer's update of build-box was followed: today, 2:05 PM. */
const FOLLOWED_AT = new Date().setHours(14, 5, 0, 0);

/** A backend status for the profile pinned for `hostOf`. */
function backend(
	profileId: string,
	hostOf: SshHostConfig,
	state:
		| {
				kind: "current" | "behind";
				version: string;
				updatedElsewhere?: { release: string; atMs: number };
		  }
		| { kind: "replaced"; failedCheck?: BackendFailedCheck }
		| { kind: "unreachable" | "gone" }
		| { kind: "unreachable"; jumpHost: FailedJumpHost }
		| { kind: "notPinned"; hostId: string | null },
): BackendStatus {
	return {
		profileId,
		remote: { host: hostOf.host, port: hostOf.port, user: hostOf.user },
		...state,
	};
}

/** The consents this computer's backend keeps. */
const CONSENTS =
	scene === "shared-both" || scene === "remove-shared" || scene === "shared-relay"
		? [
			{
				consent: {
					profileId: "build-box",
					scope: "any",
					grantedVia: "presence",
					grantedAtMs: FOLLOWED_AT,
				},
				holds: true,
				alsoFor: ["build-box-2"],
				link: {
					phase: "reading",
					lastReadAtMs: FOLLOWED_AT,
					delivered: 3,
					notDelivered: 0,
					held: 0,
					failuresInARow: 0,
					lastFailure: null,
				},
			},
			...(scene === "shared-relay"
				? [
					{
						consent: {
							profileId: "gpu-rig",
							scope: "any",
							grantedVia: "presence",
							grantedAtMs: FOLLOWED_AT,
						},
						holds: true,
						alsoFor: [],
					},
				]
				: []),
		]
		: [];
const RELAYS =
	scene === "shared-relay"
		? [
			{
				relay: {
					from: { profileId: "build-box" },
					to: { profileId: "gpu-rig" },
					grantedVia: "presence",
					grantedAtMs: FOLLOWED_AT,
				},
				holds: true,
			},
		]
		: [];

/** The catalog entry of the profile pinned for `hostOf`, at `address`;
 * `linked` false for one added before profiles named their Host. */
function catalogEntry(
	profileId: string,
	hostOf: SshHostConfig,
	address = hostOf.host,
	linked = true,
) {
	return {
		id: profileId,
		default: false,
		kind: "ssh",
		target: {
			source: "ssh",
			hostId: profileId,
			...(linked ? { appHostId: hostOf.id } : {}),
			remote: { host: address, port: hostOf.port, user: hostOf.user },
		},
		missingCapabilities: [],
		protocolSupported: true,
	};
}
// A server no registered Host names: its profile was added by hand.
const OLD_VM = host("old-vm", "old-vm", "old-vm.example.test");

/** One Host for each way a jump host stops the route to it, and one with a
 * backend that only gave no answer. */
const JUMP_HOSTS: readonly { hostOf: SshHostConfig; jumpHost?: FailedJumpHost }[] = (
	[
		["build-box", { name: "bastion-2", failure: "refused" }],
		["gpu-rig", { name: "ops@gateway.example.test:2200", failure: "timedOut" }],
		["lab-server", { name: "lab-gate", failure: "notFound" }],
		["staging", { name: "bastion-2", failure: "untrusted" }],
		["ci-runner", { name: "bastion-2", failure: "hostKey" }],
		["edge-box", { name: "edge-gate", failure: "signIn" }],
		["nas", { name: "bastion-2", failure: "other" }],
		["mac-mini", { failure: "unclear" }],
		["old-laptop", undefined],
	] as const
).map(([name, jumpHost]) => ({
	hostOf: host(`ssh-jump-${name}`, name, `${name}.example.test`),
	...(jumpHost && { jumpHost }),
}));

/** The key build-box's server shows once Dure stopped trusting it. */
const BUILD_KEY_ASK = {
	name: "build.example.test",
	hostId: "ssh-build",
	keyType: "ssh-ed25519",
	fingerprint: "SHA256:k3tQb0uW8yX9mJvH2cZr6pLs4nE7aG1dF5oTq0iRwBY",
	state: "waiting" as const,
	since: "2026-12-16T09:30:00Z",
	earlier: [],
	replaces: [],
	changedBefore: [],
};

/** The CLI's sentence for a host that wouldn't let the user linger. */
const LINGERING_REFUSED =
	"that host ends this user's processes at logout, and only an administrator can let them keep running there: run sudo loginctl enable-linger $USER on that host once, then try again. Nothing was installed (Could not enable linger: Access denied)";

/** The confirmation's check, as each scene has it answer. */
const CHECKS: Record<string, unknown> = {
	// About 584 MiB: twice v0.2.131's backend payload and 64 MiB, #2268's rule.
	"confirm-ready": { neededBytes: 612_368_384, freeBytes: 137_763_823_616, refusal: null },
	"confirm-lingering": {
		neededBytes: 612_368_384,
		freeBytes: 137_763_823_616,
		stopsAtLogout: true,
		refusal: null,
	},
	"confirm-refused": {
		neededBytes: 612_368_384,
		freeBytes: 412_090_368,
		refusal: {
			code: "backend_install_disk_insufficient",
			message: "that host does not have room for this release: the host's home has 393 MB free; installing needs 584 MB",
		},
	},
};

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
}): BackendRemovalPlanRead => ({
	kind: "plan",
	plan: {
		token: changes.refusal ? null : "mxtvhe6w-e1075ac5d0b2b6fe",
		refusal: changes.refusal ?? null,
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
];
const refused = (code: string, message: string) =>
	plan({ refusal: { code, message } });
const PLANS: Record<string, BackendRemovalPlanRead> = {
	"remove-agents": plan({
		refusal: { code: "backend_remove_agents_running", message: "agents are running there, or may be. Stop them first" },
		stops: {
			agents: REMOVAL_AGENTS,
			schedules: ["nightly-tests", "dependency-check"],
			phones: ["Mina's iPhone", "Studio iPad"],
		},
	}),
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
		refusal: { code: "backend_remove_agents_running", message: "agents are running there, or may be. Stop them first" },
		stops: {
			agents: Array.from({ length: 14 }, (_, index) => ({
				...REMOVAL_AGENTS[index % 3],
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
const REMOVAL: BackendRemoval = {
	readPlan: () => {
		const answer = PLANS[scene];
		return answer ? Promise.resolve(answer) : new Promise(() => {});
	},
	remove: () => {},
	forget: () => {},
};

const bridge = (window as unknown as {
	__TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => Promise<unknown> };
}).__TAURI_INTERNALS__;
const canned = bridge.invoke.bind(bridge);
bridge.invoke = (cmd, args) => {
	if (cmd === "dure_backend_setup_check") {
		if (scene === "confirm-key")
			return Promise.reject({
				code: "backend_profiles_add_host_key_unknown",
				message: "no key is trusted for that SSH host",
			});
		const answer = CHECKS[scene];
		return answer ? Promise.resolve(answer) : new Promise(() => {});
	}
	if (cmd === "dure_backend_setup") return new Promise(() => {});
	if (cmd === "dure_backend_profiles") {
		const [build, gpu, , , , ci, moved] = HOSTS;
		return Promise.resolve({
			schemaVersion: 1,
			profiles:
				scene === "empty"
					? []
					: scene === "jump-hosts"
						? JUMP_HOSTS.map(({ hostOf }) => catalogEntry(hostOf.name, hostOf))
					: scene === "shared"
						? [catalogEntry("build-box", build)]
						: scene === "gone" || removes
							? [
								catalogEntry("build-box", build),
								catalogEntry("gpu-rig", gpu),
								catalogEntry("ci-runner", ci),
								catalogEntry("old-vm", OLD_VM, OLD_VM.host, false),
							]
						: both
							? [
								catalogEntry("build-box", build),
								catalogEntry("build-box-2", TWIN),
								...(scene === "shared-relay" ? [catalogEntry("gpu-rig", gpu)] : []),
							]
							: [
							catalogEntry("build-box", build),
							catalogEntry("ci-runner", ci),
							catalogEntry("mini", moved, "10.0.0.7"),
							...(scene === "page"
								? REPLACED_ELSEWHERE.map((hostOf) => catalogEntry(hostOf.name, hostOf))
								: scene === "pins-many"
									? [catalogEntry("old-vm", OLD_VM, OLD_VM.host, false)]
								: []),
						],
		});
	}
	if (
		scene === "shared-refused" &&
		cmd === "dure_backend_request" &&
		(args as { operation?: string } | undefined)?.operation === "client_link.consent.ask"
	) {
		return Promise.reject({
			code: "client_link_consent_same_backend",
			message: "messages from this backend are on through another of its profiles",
			details: { throughProfileId: "build-box", disposition: "terminal" },
		});
	}
	// This computer's backend keeps no consent yet, but where two Hosts share
	// one: every row says messages from its agents are off.
	if (
		cmd === "dure_backend_request" &&
		(args as { operation?: string } | undefined)?.operation === "client_link.consents"
	) {
		const routeAuthority = testDureBackendRouteAuthority("dure-local", "local-qa", "local");
		return Promise.resolve({
			schemaVersion: 1,
			backendId: "dure-local",
			backendGeneration: "local-qa",
			routeAuthority,
			result: {
				schemaVersion: 1,
				asks: "presence",
				keyUsable: true,
				consents: CONSENTS,
				...(scene === "shared-relay" && { passesRelays: true, relays: RELAYS }),
			},
		});
	}
	return canned(cmd, args);
};

/** A lead on this computer with one agent each on a backend that answers, one
 * that is gone and one that can't be reached. */
function seedAgentsElsewhere(build: SshHostConfig, gpu: SshHostConfig) {
	const agent = (id: string, displayName: string, more: Partial<Agent> = {}) =>
		managedAgentFixture({
			id,
			name: id,
			displayName,
			projectId: "p-shop",
			sessionId: `s-${id}`,
			runtimeBinding: managedBindingFixture({ sessionId: `s-${id}` }),
			...more,
		});
	const on = (id: string, displayName: string, backendProfileId: string) =>
		agent(id, displayName, {
			runtimeBinding: undefined,
			interactionProfile: { schemaVersion: 1, kind: "structured_protocol", backendProfileId },
			runParent: { agentId: "lead" },
		} as Partial<Agent>);
	useStore.setState({
		projects: [{ id: "p-shop", name: "shop", path: "/Users/dure/shop", isGit: true }],
		agents: [
			agent("lead", "Shop release"),
			on("login", "Fix the login flow", "build-box"),
			on("search", "Search index", "gpu-rig"),
			on("docs", "Docs pass", "ci-runner"),
		],
	});
	useBackendCompatibilityStore.setState({
		backends: [
			backend("build-box", build, { kind: "gone" }),
			backend("gpu-rig", gpu, { kind: "unreachable" }),
			backend("ci-runner", HOSTS[5], { kind: "current", version: VERSION }),
		],
	});
}

function seed() {
	const [build, gpu, lab, staging, laptop, ci] = HOSTS;
	const hosts =
		scene === "add-host" || scene === "remove-host" ? HOSTS.slice(0, 2) : HOSTS;
	useStore.setState({
		sshHosts:
			scene === "empty"
				? [gpu, lab, laptop]
				: scene === "jump-hosts"
					? JUMP_HOSTS.map(({ hostOf }) => hostOf)
				: scene === "shared" || both
					? [build, TWIN, gpu]
					: scene === "gone"
						? [build, gpu, lab, ci]
					: scene === "page"
						? [...hosts, ...REPLACED_ELSEWHERE]
						: hosts,
	});
	const [nas, edge] = REPLACED_ELSEWHERE;
	useBackendCompatibilityStore.setState({
		compatibility: {
			mode: "current",
			comparisonBasis: "runtime-fingerprint",
			frontendBuildId: `${VERSION}+qa`,
			frontendSourceRevision: null,
			frontendWorktreeOverlay: "unknown",
			frontendRuntimeFingerprint: null,
			backend: {
				name: "dure-backend",
				packageVersion: VERSION,
				protocolVersion: 1,
				buildId: `${VERSION}+qa`,
				runtimeFingerprint: null,
				features: [],
			},
			missingFeatures: [],
		},
		backends:
			scene === "empty"
				? []
				: scene === "jump-hosts"
					? JUMP_HOSTS.map(({ hostOf, jumpHost }) =>
						backend(hostOf.name, hostOf, {
							kind: "unreachable",
							...(jumpHost && { jumpHost }),
						}),
					)
				: scene === "shared"
					? [backend("build-box", build, { kind: "current", version: VERSION })]
					: scene === "gone"
						? [
							backend("build-box", build, { kind: "gone" }),
							backend("gpu-rig", gpu, { kind: "unreachable" }),
							backend("ci-runner", ci, { kind: "current", version: VERSION }),
							backend("old-vm", OLD_VM, { kind: "gone" }),
						]
					: both
						? [
							backend("build-box", build, { kind: "current", version: VERSION }),
							backend("build-box-2", TWIN, { kind: "current", version: VERSION }),
							...(scene === "shared-relay"
								? [backend("gpu-rig", gpu, { kind: "current", version: VERSION })]
								: []),
						]
					: scene === "pins-many"
						? [
							backend("build-box", build, { kind: "notPinned", hostId: build.id }),
							backend("ci-runner", ci, { kind: "notPinned", hostId: ci.id }),
							backend("old-vm", OLD_VM, { kind: "notPinned", hostId: null }),
						]
						: [
							backend(
								"build-box",
								build,
								pins
									? { kind: "notPinned", hostId: build.id }
									: {
										kind: "current",
										version: VERSION,
										...(scene === "page" && {
											updatedElsewhere: { release: VERSION, atMs: FOLLOWED_AT },
										}),
									},
							),
							backend("ci-runner", ci, { kind: "behind", version: "0.2.118" }),
							...(scene === "page"
								? [
									backend("nas", nas, {
										kind: "replaced",
										failedCheck: { check: "otherInstall" },
									}),
									backend("edge-box", edge, {
										kind: "replaced",
										failedCheck: {
											check: "olderRelease",
											releases: { running: "0.2.120", pinned: VERSION },
										},
									}),
								]
								: []),
						],
	});
	if (scene === "page")
		useBackendActionStore.setState({
			runs: {
				[hostRunKey("ssh-gpu")]: {
					action: "setup",
					basis: "absent",
					phase: "running",
					progress: { stage: "download", name: `Dure_${VERSION}_amd64.deb` },
				},
				[hostRunKey("ssh-staging")]: {
					action: "setup",
					basis: "absent",
					phase: "failed",
					failure: "system",
					detail: "this release's Linux backend needs glibc: that host uses musl libc",
				},
			},
		});
	if (scene === "pins-many")
		useBackendActionStore.setState({
			runs: {
				"build-box": {
					action: "pinAgain",
					basis: "notPinned:",
					phase: "running",
					progress: { stage: "key", name: build.name },
				},
				"ci-runner": {
					action: "pinAgain",
					basis: "notPinned:",
					phase: "failed",
					failure: "hostKey",
					detail: "no key is trusted for that SSH host",
				},
			},
		});
	if (scene === "lingering")
		useBackendActionStore.setState({
			runs: {
				[hostRunKey("ssh-gpu")]: {
					action: "setup",
					basis: "absent",
					phase: "failed",
					failure: "lingering",
					detail: LINGERING_REFUSED,
				},
				"ci-runner": {
					action: "update",
					basis: "behind:0.2.118",
					phase: "failed",
					failure: "lingering",
					detail: LINGERING_REFUSED,
				},
			},
			stopsAtLogout: { [lab.id]: true },
		});
	if (removes) {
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
				backend("build-box", build, {
					kind: scene === "remove-update" ? "behind" : "current",
					version,
				}),
				backend("gpu-rig", gpu, stages ? { kind: "current", version: VERSION } : { kind: "unreachable" }),
				backend("ci-runner", ci, { kind: stages ? "current" : "behind", version: stages ? VERSION : "0.2.118" }),
				...(stages ? [] : [backend("old-vm", OLD_VM, { kind: "gone" as const })]),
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
	if (scene === "agents-gone") seedAgentsElsewhere(build, gpu);
	if (scene.startsWith("confirm-")) askBackendSetup(lab.id);
	if (scene === "shared-stopped") {
		noteMessagesStopped(["build-box-2"], build.name);
		useStore.setState({ sshHosts: [TWIN, gpu] });
		useBackendCompatibilityStore.setState(({ backends }) => ({
			backends: backends.filter(({ profileId }) => profileId !== "build-box"),
		}));
	}
	void staging;
}

async function render() {
	await ensureLangLoaded(lang);
	setLang(lang);
	// As useAppLanguage does in the app: Korean wraps between words (#1521).
	document.documentElement.lang = lang;
	seed();
	createRoot(document.getElementById("root") as HTMLElement).render(
		scene === "add-host" ? (
			<AddSshHostDialog onClose={() => {}} />
		) : scene === "remove-host" || scene === "remove-shared" ? (
			<aside
				className="bg-sidebar text-sidebar-foreground"
				style={{ width: 300, height: 640, display: "flex" }}
			>
				<SshPane />
			</aside>
		) : scene === "agents-gone" ? (
			<aside
				className="bg-sidebar text-sidebar-foreground"
				style={{ width: 300, height: 420, display: "flex" }}
			>
				<WorkPane />
			</aside>
		) : scene === "pins-card" ? (
			// Settings gave way: the card stands in the window's corner.
			<main style={{ width: "100vw", height: "100vh" }} data-fixture-scene={scene}>
				<SshKeyAskCorner waiting={[BUILD_KEY_ASK]} hidden={false} />
			</main>
		) : (
			<main
				className="text-foreground"
				style={{ width: WIDTH, margin: "24px auto", padding: "0 24px" }}
				data-fixture-scene={scene}
			>
				<BackendsPage onClose={() => {}} removal={REMOVAL} />
			</main>
		),
	);
}

void render();
