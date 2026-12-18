// @vitest-environment jsdom
import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { BackendLaunchFeatures } from "@/components/settings/BackendLaunchFeatures";
import { setLang, t } from "@/lib/i18n";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import { useStore } from "@/store";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));

const remote = { host: "build.example.test", port: 2222, user: "dure" };
const title = () =>
	t("settings.general.launchFeature.experimental_code_mode.title");
const line = () =>
	document.querySelector<HTMLElement>("[data-backend-launch-feature]");

/** The backend `profileId` reaches: its Code Mode setting, or that it
 * predates launch features, or that it can't be read now. */
let answer: { features: string[] } | "predates" | "unreadable";
let puts: Array<Record<string, unknown>>;
/** A write fails with this code until it is cleared. */
let refuseWrite: string | undefined;

function serve(profileId: string) {
	// No two backends share a generation.
	const generation = `generation-${profileId}`;
	mocks.invoke.mockImplementation(
		async (
			command: string,
			args: { operation: string; body: Record<string, unknown> },
		) => {
			const route = testDureBackendRouteAuthority(
				"box",
				generation,
				profileId,
			);
			if (command === "dure_backend_route_assert") return route;
			if (answer === "unreadable")
				throw { code: "backend_transport_ssh_failed" };
			if (answer === "predates" && args.body.schemaVersion === 2) {
				throw {
					code: "backend_transport_capability_missing",
					details: { capability: "provider_launch_defaults.features.v1" },
				};
			}
			if (args.operation === "provider_launch_defaults.put") {
				if (refuseWrite) throw { code: refuseWrite };
				puts.push(args.body);
				const written = args.body.defaults as {
					claude: { features?: string[] };
				};
				answer = { features: written.claude.features ?? [] };
			}
			const features = answer === "predates" ? [] : answer.features;
			const revision = 1 + puts.length;
			const document = {
				schemaVersion: features.length > 0 ? 2 : 1,
				revision,
				defaults: {
					claude: {
						permissionMode: "require_approvals",
						...(features.length > 0 ? { features } : {}),
					},
				},
				fingerprint: `sha256:${String(revision).repeat(64)}`,
			};
			return {
				schemaVersion: 1,
				backendId: "box",
				backendGeneration: generation,
				routeAuthority: route,
				result:
					args.operation === "provider_launch_defaults.put"
						? {
								schemaVersion: 1,
								receipt: {
									schemaVersion: args.body.schemaVersion,
									idempotencyKey: args.body.idempotencyKey,
									expectedRevision: args.body.expectedRevision,
									disposition: "updated",
									document,
									updatedAtMs: 10,
								},
							}
						: { schemaVersion: 1, document },
			};
		},
	);
}

/** A backend of its own for each test: what a window read of one stays. */
let backends = 0;
function show(kind: "current" | "unreachable" = "current"): string {
	const profileId = `box-${++backends}`;
	serve(profileId);
	const backend: BackendStatus =
		kind === "current"
			? { profileId, remote, kind, version: "0.2.131" }
			: { profileId, remote, kind };
	render(<BackendLaunchFeatures backend={backend} name="Build box" />);
	return profileId;
}

beforeEach(() => {
	setLang("en");
	answer = { features: [] };
	puts = [];
	refuseWrite = undefined;
	// This computer's backend stores launch features, so the app offers them.
	useStore.setState({ providerLaunchDefaultsReaderVersion: 2 });
});
afterEach(() => {
	cleanup();
	mocks.invoke.mockReset();
	useStore.setState({ providerLaunchDefaultsReaderVersion: null });
});

describe("a backend's own launch features in Settings → Backends", () => {
	it("turns Code Mode on in that backend's launch defaults", async () => {
		const profileId = show();
		const control = await screen.findByRole("switch", { name: title() });
		expect(control.getAttribute("aria-checked")).toBe("false");
		expect(line()?.textContent).toContain(
			t("settings.backends.launchFeature.experimental_code_mode.desc"),
		);

		fireEvent.click(control);
		await waitFor(() =>
			expect(control.getAttribute("aria-checked")).toBe("true"),
		);
		expect(puts).toEqual([
			expect.objectContaining({
				schemaVersion: 2,
				defaults: {
					claude: {
						permissionMode: "require_approvals",
						features: ["experimental_code_mode"],
					},
				},
			}),
		]);
		const routes = mocks.invoke.mock.calls
			.filter(([command]) => command === "dure_backend_request")
			.map(
				([, args]) => args.route.profileId ?? args.route.authority?.profileId,
			);
		expect(new Set(routes)).toEqual(new Set([profileId]));
	});

	it("says a backend that predates launch features must be updated, with no switch", async () => {
		answer = "predates";
		show();
		await waitFor(() =>
			expect(line()?.textContent).toContain(
				t("settings.backends.launchFeature.unsupported"),
			),
		);
		expect(screen.queryByRole("switch")).toBeNull();
		expect(puts).toEqual([]);
	});

	it("reads it again when the person asks, after a read that failed", async () => {
		answer = "unreadable";
		show();
		await waitFor(() =>
			expect(line()?.textContent).toContain(
				t("settings.backends.launchFeature.unreadable"),
			),
		);
		answer = { features: ["experimental_code_mode"] };
		fireEvent.click(screen.getByRole("button", { name: t("common.retry") }));
		const control = await screen.findByRole("switch", { name: title() });
		expect(control.getAttribute("aria-checked")).toBe("true");
	});

	it("puts the switch back when the backend refuses, says why, and tries the same change again", async () => {
		show();
		const control = await screen.findByRole("switch", { name: title() });
		refuseWrite = "provider_launch_defaults_revision_conflict";

		fireEvent.click(control);
		const failure = await screen.findByRole("status");
		expect(failure.textContent).toContain(
			t("settings.backends.launchFeature.failed", { backend: "Build box" }),
		);
		expect(failure.textContent).toContain(
			t("settings.backends.launchFeature.refusal.conflict"),
		);
		expect(control.getAttribute("aria-checked")).toBe("false");

		refuseWrite = undefined;
		fireEvent.click(screen.getByRole("button", { name: t("common.retry") }));
		await waitFor(() =>
			expect(control.getAttribute("aria-checked")).toBe("true"),
		);
		expect(screen.queryByRole("status")).toBeNull();
		expect(puts).toHaveLength(1);
	});

	it("shows nothing while this app offers no Code Mode, as Settings → General", () => {
		useStore.setState({ providerLaunchDefaultsReaderVersion: 1 });
		show();
		expect(line()).toBeNull();
		expect(mocks.invoke).not.toHaveBeenCalled();
	});

	it("says nothing of a backend that can't be reached, which its row names", () => {
		show("unreachable");
		expect(line()).toBeNull();
		expect(mocks.invoke).not.toHaveBeenCalled();
	});
});
