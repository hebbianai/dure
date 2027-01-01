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
// `login-denied-en` and `-ko` have messages on for build-box, whose server
// accepted none of this computer's keys (#4951).
// `refused-{key,file,server}-{en,ko}` have Set up's check meet a server that
// is on: it took no key, a key file others can open, and another server key.
// `refused-saved-{en,ko}` shows two backends' rows after that (#1954).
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
// The scenes that start with `remove-` and belong to Remove backend (#2245) are
// in backend-removal-scenes.ts; remove-dialog-{agents,stopping,partial,paused}-{en,ko}
// opens the dialog itself (#5163). `agents-gone` is the Work list with agents on a
// backend that is gone and on one that can't be reached.
import { createRoot } from "react-dom/client";
import { SettingsDialog } from "@/components/settings/SettingsDialog";
import { BackendRemoveDialog } from "@/components/settings/BackendRemoveDialog";
import { BackendsPage } from "@/components/settings/BackendsPage";
import { SshHostsSection } from "@/components/settings/SshHostsSection";
import { AddSshHostDialog } from "@/components/ssh/SshHostDialogs";
import { SshKeyAskCorner } from "@/components/ssh/SshKeyAskCorner";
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
import type { BackendStatus } from "@/lib/platform/backendStatus";
import { useStore } from "@/store";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { Agent, SshHostConfig } from "@/types";
import {
	isRemovalScene,
	removalIn,
	seedRemoval,
	VERSION,
	type WaitingState,
} from "./backend-removal-scenes";
import "@/index.css";

const query = new URLSearchParams(location.search);
const requested = query.get("scene") ?? "page";
// commands-{en,ko}-{on,off,shared,shared-off,paired,absent} shows the whole dialog.
const commands = /^commands-(en|ko)-(on|off|shared|shared-off|paired|absent)$/.exec(requested);
const paused = /^setup-paused-(one|many)-(en|ko)$/.exec(requested);
const loginDenied = /^login-denied-(en|ko)$/.exec(requested);
const refusedSetup = /^refused-(key|file|server|saved)-(en|ko)$/.exec(requested);
const removeDialog = /^remove-dialog-(agents|stopping|partial|paused)-(en|ko)$/.exec(requested);
const scene = commands
	? commands[2].startsWith("shared") ? "shared-both" : "shared"
	: loginDenied ? "shared"
		: removeDialog ? `remove-${removeDialog[1]}` : requested;
const pins = scene.startsWith("pins-");
const removes = isRemovalScene(scene);
/** Two Hosts of one backend. */
const both = [
	"shared-both",
	"shared-refused",
	"remove-shared",
	"shared-stopped",
	"shared-relay",
].includes(scene);
const lang = (paused?.[2] ?? commands?.[1] ?? loginDenied?.[1] ?? refusedSetup?.[2] ?? removeDialog?.[2] ?? query.get("lang") ?? "en") as Lang;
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
		| { kind: "notPinned"; hostId: string | null }
		| WaitingState,
): BackendStatus {
	return {
		profileId,
		remote: { host: hostOf.host, port: hostOf.port, user: hostOf.user },
		...state,
	};
}

/** The consents this computer's backend keeps. */
const CONSENTS =
	loginDenied
		? [
			{
				consent: {
					profileId: "build-box",
					scope: "any",
					grantedVia: "presence",
					grantedAtMs: FOLLOWED_AT,
				},
				holds: true,
				alsoFor: [],
				link: {
					phase: "parked",
					lastReadAtMs: null,
					delivered: 0,
					notDelivered: 0,
					held: 0,
					failuresInARow: 1,
					lastFailure: "unreachable",
					loginDenied: true,
				},
			},
		]
		: scene === "shared-both" || scene === "remove-shared" || scene === "shared-relay"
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

const KEY_FILE = "C:\\Users\\mina\\.ssh\\id_lab";
/** What the CLI says of a server that is on and refused. */
const SERVER_REFUSALS: Record<string, object> = {
	key: { login: { reason: "keyRejected" } },
	file: {
		login: {
			reason: "keyFileOpen",
			keyFile: KEY_FILE,
			command: `icacls '${KEY_FILE}' /inheritance:r /grant:r '*S-1-5-21-1004336348-1177238915-682003330-1001:F' '*S-1-5-18:F' /remove:g '*S-1-5-32-545'`,
		},
	},
	server: { serverKey: "refused" },
};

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

const bridge = (window as unknown as {
	__TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => Promise<unknown> };
}).__TAURI_INTERNALS__;
const canned = bridge.invoke.bind(bridge);
bridge.invoke = (cmd, args) => {
	if (cmd === "hub_server_id_notices") return Promise.resolve([]);
	if (cmd === "hub_devices") {
		if (!commands || commands[2] === "absent") return Promise.resolve([]);
		const held_hosts = commands[2] === "paired" ? [{ box_id: HOSTS[0].id, device_id: "there" }] : [];
		return Promise.resolve([{ device_id: "here", label: "Pixel", held_hosts }]);
	}
	if (cmd === "dure_backend_setup_check") {
		if (refusedSetup)
			return Promise.reject({ code: "backend_install_ssh_failed", message: "", ...SERVER_REFUSALS[refusedSetup[1]] });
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
					: scene === "shared" || paused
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
	const operation = (args as { operation?: string } | undefined)?.operation;
	if (cmd === "dure_backend_request" && operation === "schedule.list") {
		const routeProfileId =
			(args as { route?: { profileId?: string } } | undefined)?.route
				?.profileId ?? "build-box";
		const routeAuthority = testDureBackendRouteAuthority(
			`backend-${routeProfileId}`,
			`${routeProfileId}-qa`,
			routeProfileId,
		);
		const scheduleList =
			paused && routeProfileId === "build-box"
				? (paused[1] === "one" ? [1] : [1, 2, 3]).map((index) => ({
						schemaVersion: 1,
						scheduleId: `daily-review-${index}`,
						revision: 7,
						name: `Daily review ${index}`,
						enabled: false,
						pausedByRemoval: true,
						expression: "0 9 * * 1-5",
						timezone: "UTC",
						createdAtMs: FOLLOWED_AT - 86_400_000,
						updatedAtMs: FOLLOWED_AT,
						runTemplate: {
							projectId: "dure",
							providerId: "claude",
							prompt: "Review",
						},
					}))
				: [];
		return Promise.resolve({
			schemaVersion: 1,
			backendId: `backend-${routeProfileId}`,
			backendGeneration: `${routeProfileId}-qa`,
			routeAuthority,
			result: {
				schemaVersion: 1,
				schedules: scheduleList,
				complete: true,
			},
		});
	}
	if (
		cmd === "dure_backend_request" &&
		(operation === "client_link.consents" || operation === "workspace_environment.invoke")
	) {
		const routeAuthority = testDureBackendRouteAuthority("dure-local", "local-qa", "local");
		return Promise.resolve({
			schemaVersion: 1,
			backendId: "dure-local",
			backendGeneration: "local-qa",
			routeAuthority,
			result: operation === "workspace_environment.invoke"
				? { schemaVersion: 1, proAvailable: false, environments: [] }
				: {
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
				: commands
					? (both ? [build, TWIN] : [build])
				: scene === "shared" || both
					? [build, TWIN, gpu]
					: scene === "gone"
						? [build, gpu, lab, ci]
					: scene === "page"
						? [...hosts, ...REPLACED_ELSEWHERE]
						: hosts,
	});
	if (commands) {
		useStore.getState().setNotifyPrefs({
			commandMessagesOff: ["off", "shared-off", "paired"].includes(commands[2]) ? ["build-box"] : [],
		});
	}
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
				: scene === "shared" || paused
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
	if (paused) useStore.setState({ sshHosts: [build] });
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
	if (removes) seedRemoval(scene, { build, gpu, ci, lab, oldVm: OLD_VM }, backend);
	if (scene === "agents-gone") seedAgentsElsewhere(build, gpu);
	if (refusedSetup?.[1] === "saved")
		useBackendActionStore.setState({
			runs: {
				"ci-runner": {
					action: "update",
					basis: "behind:0.2.118",
					phase: "failed",
					failure: "login",
					detail: "",
					login: { reason: "keyRejected" },
				},
				[hostRunKey(lab.id)]: { action: "setup", basis: "absent", phase: "failed", failure: "serverKey", detail: "" },
			},
		});
	else if (refusedSetup || scene.startsWith("confirm-")) askBackendSetup(lab.id);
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
		commands ? (
			<main data-fixture-scene={requested}>
				<SettingsDialog initialPage="servers" onClose={() => {}} />
			</main>
		) : removeDialog ? (
			<main data-fixture-scene={requested}>
				<BackendRemoveDialog
					name="build-box"
					profileId="build-box"
					hostId="ssh-build"
					version={VERSION}
					removal={removalIn(scene)}
					agentName={() => undefined}
					onUpdate={() => {}}
					onForget={() => {}}
					onClose={() => {}}
				/>
			</main>
		) : scene === "add-host" ? (
			<AddSshHostDialog onClose={() => {}} />
		) : scene === "remove-host" || scene === "remove-shared" ? (
			<main
				className="text-foreground"
				style={{ width: WIDTH, margin: "24px auto", padding: "0 24px" }}
				data-fixture-scene={scene}
			>
				<SshHostsSection onClose={() => {}} />
			</main>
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
				<BackendsPage onClose={() => {}} removal={removalIn(scene)} />
			</main>
		),
	);
	if (scene !== "remove-stopping" || !removeDialog) return;
	// Its progress shows only once Stop is pressed: "Stop these 4 agents…".
	const press = () => {
		const stop = [...document.querySelectorAll<HTMLButtonElement>('[role="dialog"] button')]
			.find((button) => button.textContent?.includes("4"));
		if (stop) stop.click();
		else requestAnimationFrame(press);
	};
	press();
}

void render();
