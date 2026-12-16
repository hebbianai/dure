// The SSH sidebar's config aliases with the route each goes through, and the
// Host dialog of one (#1225), over the canned backend of `pnpm ui:capture`.
// `?scene=` picks what shows: `few` (the default) has a direct alias, a
// ProxyJump chain, a ProxyCommand and aliases OpenSSH resolves elsewhere than
// their own block says; `many` has two config files of them; `refused`
// answers as a computer that cannot follow a proxy; `narrow` is `few` at the
// sidebar's least width; `empty` has no config and no Hosts; `dialog` opens
// Add Host on the ProxyJump alias, and `dialog-refused` does where this
// computer can't follow it. `?lang=ko` reads it in Korean.
import { createRoot } from "react-dom/client";
import { AddSshHostDialog } from "@/components/ssh/SshHostDialogs";
import { SshPane } from "@/components/ssh/SshPane";
import { ensureLangLoaded, type Lang, setLang } from "@/lib/i18n";
import type { SshAliasProxy } from "@/lib/ipc";
import { sshConfigHostDraft, sshConfigHostId } from "@/lib/ssh/sshConfigRegistration";
import { useStore } from "@/store";
import type { SshConfigHost, SshConfigScan, SshHostConfig } from "@/types";
import "@/index.css";

const query = new URLSearchParams(location.search);
const scene = query.get("scene") ?? "few";
const lang = (query.get("lang") ?? "en") as Lang;
const USER = "dure";

/** One alias: what its own block says, and where `ssh -G` sends it. */
interface Alias {
	readonly alias: string;
	readonly block: string;
	readonly reaches?: { host?: string; port?: number; user?: string };
	readonly proxy?: SshAliasProxy;
}

const jump = (...hops: string[]): SshAliasProxy => ({ kind: "jump", hops });
const COMMAND: SshAliasProxy = { kind: "command" };

const FEW: readonly Alias[] = [
	{ alias: "web", block: "web.example.test" },
	{ alias: "db", block: "db.internal", proxy: jump("bastion", "db-gate") },
	{ alias: "lab", block: "lab.internal", proxy: COMMAND },
	// A `Match` block the file's own block doesn't show.
	{ alias: "staging", block: "staging.example.test", reaches: { host: "10.0.4.12", port: 2222 } },
	{ alias: "gpu", block: "gpu.internal", reaches: { user: "ops" }, proxy: jump("bastion") },
];

const MANY_MAIN: readonly Alias[] = [
	...FEW,
	{ alias: "bastion", block: "bastion.example.test" },
	{ alias: "db-gate", block: "db-gate.internal", proxy: jump("bastion") },
	{ alias: "prod-api", block: "api.prod.internal", proxy: jump("bastion", "prod-gate") },
	{ alias: "prod-cache", block: "cache.prod.internal", proxy: jump("bastion", "prod-gate") },
	{ alias: "prod-queue", block: "queue.prod.internal", proxy: jump("bastion", "prod-gate") },
	{ alias: "metrics", block: "metrics.example.test" },
	{ alias: "ci-runner", block: "ci.example.test", reaches: { port: 2200 } },
	{ alias: "mac-mini", block: "mac-mini.local" },
	{ alias: "nas", block: "nas.local", proxy: COMMAND },
];
const MANY_WORK: readonly Alias[] = [
	{ alias: "work-dev", block: "dev.corp.example", proxy: jump("jump.corp.example") },
	{ alias: "work-build", block: "build.corp.example", proxy: jump("jump.corp.example") },
	{ alias: "work-db-replica-eu-west-1", block: "replica.eu-west-1.corp.example", proxy: jump("jump.corp.example", "eu-gate.corp.example") },
	{ alias: "work-legacy", block: "legacy.corp.example", proxy: COMMAND },
	{ alias: "work-sandbox", block: "sandbox.corp.example", reaches: { host: "10.20.0.8", user: "sandbox" } },
	{ alias: "work-vpn", block: "vpn.corp.example" },
];

const FILES: Record<string, readonly { path: string; aliases: readonly Alias[] }[]> = {
	empty: [],
	many: [
		{ path: "~/.ssh/config", aliases: MANY_MAIN },
		{ path: "~/.ssh/config.d/work", aliases: MANY_WORK },
	],
};
const files = FILES[scene] ?? [{ path: "~/.ssh/config", aliases: FEW }];
const aliases = new Map(files.flatMap((file) => file.aliases.map((a) => [a.alias, a])));

const configHost = ({ alias, block }: Alias): SshConfigHost => ({ alias, hostName: block });
const SCAN: SshConfigScan = {
	files: files.map(({ path, aliases }) => ({
		path: path.replace("~", "/home/dure"),
		displayPath: path,
		hosts: aliases.map(configHost),
	})),
	defaultUser: USER,
};

/** Where `ssh -G` sends `alias`, as the app's backend reports it. */
function aliasRoute(alias: string) {
	const found = aliases.get(alias);
	if (!found) return Promise.reject(`ssh -G ${alias}: no such alias`);
	const proxy = found.proxy ?? null;
	const host = found.reaches?.host ?? found.block;
	const refused = (scene === "refused" || scene === "dialog-refused") && proxy !== null;
	return Promise.resolve({
		host,
		port: found.reaches?.port ?? 22,
		user: found.reaches?.user ?? USER,
		knownHostsName: host,
		accepted: true,
		lost: null,
		proxy,
		refusal: refused
			? `ssh config alias ${alias}: it connects through ${proxy.kind === "jump" ? `ProxyJump ${proxy.hops.join(",")}` : "ProxyCommand"}, which Dure cannot follow on this platform yet`
			: null,
	});
}

const bridge = (window as unknown as {
	__TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => Promise<unknown> };
}).__TAURI_INTERNALS__;
const canned = bridge.invoke.bind(bridge);
bridge.invoke = async (cmd, args) => {
	if (cmd === "app_caps") {
		const caps = (await canned(cmd, args)) as { features: string[] };
		return { ...caps, features: [...caps.features, "ssh.config-alias-route-v1"] };
	}
	if (cmd === "ssh_config_hosts") return SCAN;
	if (cmd === "ssh_config_alias_route") {
		return aliasRoute((args as { alias: string }).alias);
	}
	return canned(cmd, args);
};

/** `db`, registered where its alias led, and a Host added by hand. */
function registered(): SshHostConfig[] {
	if (scene === "empty") return [];
	const db = sshConfigHostDraft(configHost(aliases.get("db") as Alias), USER);
	return [
		{ ...db, id: sshConfigHostId("db"), knownHostsName: db.host },
		{ id: "ssh-build", name: "build-box", host: "build.example.test", port: 22, user: USER, auth: "auto" },
	];
}

async function render() {
	await ensureLangLoaded(lang);
	setLang(lang);
	// As useAppLanguage does in the app: Korean wraps between words (#1521).
	document.documentElement.lang = lang;
	useStore.setState({ sshHosts: registered() });
	const dialogFor = aliases.get("db") as Alias;
	createRoot(document.getElementById("root") as HTMLElement).render(
		scene.startsWith("dialog") ? (
			// The dialog portals to the body; this marks the page rendered.
			<div data-fixture-scene={scene}>
				<AddSshHostDialog
					prefill={sshConfigHostDraft(configHost(dialogFor), USER)}
					onClose={() => {}}
				/>
			</div>
		) : (
			<aside
				className="bg-sidebar text-sidebar-foreground"
				// The sidebar's least width, and the width it opens at.
				style={{ width: scene === "narrow" ? 207 : 300, height: "100vh", display: "flex" }}
				data-fixture-scene={scene}
			>
				<SshPane />
			</aside>
		),
	);
}

void render();
