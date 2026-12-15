// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setLang } from "@/lib/i18n";
import { repinDureBackend } from "@/lib/ipc/dureBackendActions";
import { useBackendActionStore } from "@/lib/platform/backendActions";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import { BackendsPage } from "./BackendsPage";
import { testProfileEvidence } from "@/test/dureBackendRouteFixtures";

vi.mock("@/lib/platform/externalOpen", () => ({
	openExternalUrl: vi.fn(async () => {}),
}));
vi.mock("@/lib/ipc/dureBackendActions", () => ({
	updateDureBackend: vi.fn(),
	repinDureBackend: vi.fn(),
}));

const remote = { host: "build.example.test", port: 2222, user: "dure" };

function show(backends: BackendStatus[]) {
	useBackendCompatibilityStore.setState({
		compatibility: {
			mode: "current",
			comparisonBasis: "runtime-fingerprint",
			frontendBuildId: "0.2.117+front",
			frontendSourceRevision: null,
			frontendWorktreeOverlay: "unknown",
			frontendRuntimeFingerprint: null,
			backend: {
				name: "dure-backend",
				packageVersion: "0.2.117",
				protocolVersion: 1,
				buildId: "0.2.117+back",
				runtimeFingerprint: null,
				features: [],
			},
			missingFeatures: [],
		},
		backends,
	});
	return render(<BackendsPage />);
}

const row = (profileId: string) =>
	document.querySelector<HTMLElement>(`[data-backend-row="${profileId}"]`);

beforeEach(() => setLang("en"));
afterEach(() => {
	cleanup();
	useBackendCompatibilityStore.setState({ compatibility: null, backends: [] });
	useBackendActionStore.setState({ runs: {} });
});

describe("BackendsPage", () => {
	it("says how each backend stands, with its release and where it runs", () => {
		show([
			{
				profileId: "build-vm",
				profile: testProfileEvidence("build-vm"),
				remote,
				kind: "outdated",
				reason: "features",
				version: "0.2.90",
			},
			{
				profileId: "old-box",
				profile: testProfileEvidence("old-box"),
				remote,
				kind: "outdated",
				reason: "fix",
				version: "0.2.94",
			},
			{
				profileId: "gpu-box",
				profile: testProfileEvidence("gpu-box"),
				remote,
				kind: "behind",
				version: "0.2.110",
			},
			{
				profileId: "staging",
				profile: testProfileEvidence("staging"),
				remote: null,
				kind: "unreachable",
			},
			{
				profileId: "ci",
				profile: testProfileEvidence("ci"),
				remote,
				kind: "current",
				version: "0.2.117",
			},
			{
				profileId: "new",
				profile: testProfileEvidence("new"),
				remote,
				kind: "checking",
			},
			{
				profileId: "lab",
				profile: testProfileEvidence("lab"),
				remote,
				kind: "replaced",
			},
		]);

		expect(
			Array.from(document.querySelectorAll("[data-backend-row]"), (element) => [
				element.getAttribute("data-backend-row"),
				element.querySelector('[role="status"]')?.textContent,
			]),
		).toEqual([
			["build-vm", "Outdated"],
			["old-box", "Outdated"],
			["lab", "Replaced"],
			["staging", "Can't be reached"],
			["gpu-box", "Update available"],
			["ci", "Up to date"],
			["new", "Checking…"],
		]);
		expect(row("build-vm")?.textContent).toContain("Dure 0.2.90");
		expect(row("build-vm")?.textContent).toContain(
			"dure@build.example.test:2222",
		);
		expect(row("build-vm")?.textContent).toContain(
			"It lacks features this app uses.",
		);
		expect(row("old-box")?.textContent).toContain(
			"Dure 0.2.95 has a fix it lacks.",
		);
		expect(row("gpu-box")?.textContent).toContain("Dure 0.2.117 is out.");
		expect(row("staging")?.textContent).toContain(
			"If it was updated from another computer, pin it again on this one.",
		);
		expect(
			Array.from(row("staging")?.querySelectorAll("button") ?? [], (button) =>
				button.textContent?.trim(),
			),
		).toEqual(["How to pin it again"]);
		expect(row("lab")?.textContent).toContain(
			"A new backend runs on its host now",
		);
		expect(row("ci")?.querySelector("button")).toBeNull();
	});

	it("opens the update steps from a backend that needs an update", () => {
		show([
			{
				profileId: "gpu-box",
				profile: testProfileEvidence("gpu-box"),
				remote,
				kind: "behind",
				version: "0.2.110",
			},
		]);

		fireEvent.click(screen.getByRole("button", { name: "How to update it" }));

		expect(openExternalUrl).toHaveBeenCalledWith(
			"https://docs.dureai.dev/en/cli-and-automation#update-a-backend",
		);
	});

	it("pins a replaced backend again from its row", async () => {
		let finish: () => void = () => {};
		vi.mocked(repinDureBackend).mockImplementation(
			() =>
				new Promise((resolve) => {
					finish = () => resolve({ kind: "done", version: null });
				}),
		);
		show([
			{
				profileId: "lab",
				profile: testProfileEvidence("lab"),
				remote,
				kind: "replaced",
			},
		]);

		fireEvent.click(screen.getByRole("button", { name: "Pin again" }));

		expect(repinDureBackend).toHaveBeenCalledWith("lab");
		expect(row("lab")?.getAttribute("data-action")).toBe("repin");
		expect(row("lab")?.textContent).toContain(
			"Connecting to the backend running on its host…",
		);
		expect(screen.getByRole("button", { name: "Pinning again…" })).toBeTruthy();
		await act(async () => finish());
		expect(row("lab")?.textContent).toContain(
			"Pinned again to the backend running on its host.",
		);
		// Until the watch reads it anew, the backend is being checked, not
		// still replaced.
		expect(row("lab")?.querySelector('[role="status"]')?.textContent).toBe(
			"Checking…",
		);
		expect(row("lab")?.querySelector("button")).toBeNull();
	});

	it("points a different backend to adding it again, and keeps Pin again to retry a failed connection", async () => {
		vi.mocked(repinDureBackend)
			.mockResolvedValueOnce({
				kind: "refused",
				code: "backend_profiles_repin_other_backend",
				message: "that host now runs another backend",
			})
			.mockResolvedValueOnce({
				kind: "refused",
				code: "backend_profiles_add_ssh_failed",
				message: "could not connect to that SSH host",
			});
		show([
			{
				profileId: "lab",
				profile: testProfileEvidence("lab"),
				remote,
				kind: "replaced",
			},
			{
				profileId: "vm",
				profile: testProfileEvidence("vm"),
				remote,
				kind: "replaced",
			},
		]);
		// Rows sort by name within a status, so lab's comes first.
		await act(async () => {
			fireEvent.click(
				screen.getAllByRole("button", { name: "Pin again" })[0] as HTMLElement,
			);
		});
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: "Pin again" }));
		});

		expect(row("lab")?.textContent).toContain(
			"The host now runs a different backend. If you trust it, add it again.",
		);
		const labButtons = Array.from(
			row("lab")?.querySelectorAll("button") ?? [],
			(button) => button.textContent?.trim(),
		);
		expect(labButtons).toEqual(["How to add it again"]);
		fireEvent.click(
			screen.getByRole("button", { name: "How to add it again" }),
		);
		expect(openExternalUrl).toHaveBeenLastCalledWith(
			"https://docs.dureai.dev/en/cli-and-automation#add-a-remote-backend",
		);
		expect(row("vm")?.textContent).toContain(
			"The connection to the host failed.",
		);
		expect(
			row("vm")?.querySelector('button[aria-busy="false"]')?.textContent,
		).toBe("Pin again");
	});

	it("offers Pin again anew when the backend is replaced once more", async () => {
		vi.mocked(repinDureBackend).mockResolvedValue({
			kind: "done",
			version: null,
		});
		const replaced: BackendStatus = {
			profileId: "lab",
			profile: testProfileEvidence("lab"),
			remote,
			kind: "replaced",
		};
		show([replaced]);
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: "Pin again" }));
		});
		expect(row("lab")?.textContent).toContain("Pinned again");

		act(() => {
			useBackendCompatibilityStore.setState({
				backends: [{ ...replaced, kind: "current", version: "0.2.117" }],
			});
		});
		act(() => {
			useBackendCompatibilityStore.setState({ backends: [replaced] });
		});

		expect(row("lab")?.textContent).not.toContain("Pinned again");
		expect(screen.getByRole("button", { name: "Pin again" })).toBeTruthy();
	});

	it("says so when no SSH backend is configured", () => {
		show([]);
		expect(screen.getByText("No SSH backends")).toBeTruthy();
	});
});
