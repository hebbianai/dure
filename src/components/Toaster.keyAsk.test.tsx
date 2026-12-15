// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Toaster } from "@/components/Toaster";
import { t } from "@/lib/i18n";
import type { SshKeyAsk } from "@/lib/ipc";
import { DEFAULT_UI_PREFS, useStore } from "@/store";
import type { SshHostConfig } from "@/types";

const mocks = vi.hoisted(() => ({
	asks: vi.fn(async (): Promise<SshKeyAsk[]> => []),
}));
vi.mock("@/lib/ipc/telemetry", () => ({
	telemetryState: vi.fn(async () => ({ effective: "pending", choice: null })),
	telemetrySetChoice: vi.fn(),
}));
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<typeof import("@/lib/ipc")>()),
	backendSupports: vi.fn(async (feature: string) => feature === "ssh.host-key-asks-v1"),
	sshHostKeyAsks: mocks.asks,
}));

const host: SshHostConfig = {
	id: "host-1",
	name: "Build box",
	host: "build.example",
	port: 22,
	user: "dev",
	auth: "auto",
};

const waiting = (hostId: string): SshKeyAsk => ({
	name: "build.example",
	hostId,
	keyType: "ssh-ed25519",
	fingerprint: `SHA256:${"b".repeat(43)}`,
	state: "waiting",
	since: "2026-12-14T10:00:00Z",
	earlier: [],
	replaces: [],
	changedBefore: [],
});

beforeEach(() => {
	useStore.setState({
		sshHosts: [host],
		uiPrefs: { ...DEFAULT_UI_PREFS, onboardingDismissed: true },
	});
});

afterEach(() => {
	cleanup();
	useStore.setState({ sshHosts: [], uiPrefs: { ...DEFAULT_UI_PREFS } });
});

describe("Toaster key ask card", () => {
	it("takes the corner before the usage-data question while a key waits", async () => {
		mocks.asks.mockResolvedValue([waiting(host.id)]);
		render(<Toaster brief={false} />);
		expect(
			await screen.findByRole("region", { name: t("ssh.keyAsk.title") }),
		).toBeTruthy();
		// The question's state has loaded by now; it waits its turn.
		await new Promise((resolve) => setTimeout(resolve, 20));
		expect(screen.queryByText(t("settings.privacy.notice.title"))).toBeNull();
	});

	it("stands only for a Host the app lists", async () => {
		mocks.asks.mockResolvedValue([waiting("host-removed")]);
		render(<Toaster brief={false} />);
		expect(await screen.findByText(t("settings.privacy.notice.title"))).toBeTruthy();
		expect(screen.queryByRole("region", { name: t("ssh.keyAsk.title") })).toBeNull();
	});
});
