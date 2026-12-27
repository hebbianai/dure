// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setLang } from "@/lib/i18n";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";

const registriesMock = vi.hoisted(() => ({
	value: new Map<string, unknown>(),
}));
vi.mock("@/lib/agents/backendLoginRegistry", () => ({
	useBackendLoginRegistries: () => ({ registries: registriesMock.value }),
}));

import { BackendRecoverySummary } from "./BackendRecoverySummary";

const initial = useStore.getState();

beforeEach(() => {
	setLang("en");
	registriesMock.value = new Map();
	useStore.setState(initial, true);
});

afterEach(() => {
	cleanup();
	useStore.setState(initial, true);
});

const readyBackend: BackendStatus = {
	kind: "current",
	profileId: "work-server",
	version: "0.3.13",
	remote: { host: "work.example.test", port: 22, user: "dev" },
};

describe("BackendRecoverySummary", () => {
	it("shows per-provider recovery status and jumps to the unprotected provider on Configure", () => {
		useStore.setState({
			agentActivity: { a1: "working", a2: "waiting" },
			agents: [
				agentFixture({
					id: "a1",
					name: "Lead 1",
					provider: "codex",
					interactionProfile: {
						schemaVersion: 1,
						kind: "structured_protocol",
						backendProfileId: "work-server",
						interactionSessionId: "i1",
					},
				}),
				agentFixture({
					id: "a2",
					name: "Lead 2",
					provider: "codex",
					interactionProfile: {
						schemaVersion: 1,
						kind: "structured_protocol",
						backendProfileId: "work-server",
						interactionSessionId: "i2",
					},
				}),
			],
		});
		registriesMock.value = new Map([
			[
				"codex",
				{
					policy: null,
					profiles: [
						{
							schemaVersion: 1,
							providerId: "codex",
							referenceId: "codex-a",
							credentialGeneration: "gen-a",
						},
					],
					logins: null,
				},
			],
			[
				"claude",
				{
					policy: {
						schemaVersion: 1,
						providerId: "claude",
						revision: 1,
						enabled: true,
						accounts: [
							{
								profile: {
									schemaVersion: 1,
									providerId: "claude",
									referenceId: "claude-a",
									credentialGeneration: "gen-ca",
								},
								name: "A",
							},
							{
								profile: {
									schemaVersion: 1,
									providerId: "claude",
									referenceId: "claude-b",
									credentialGeneration: "gen-cb",
								},
								name: "B",
							},
						],
						continueAfterReset: false,
						groups: [],
						activatedAtMs: 1,
						updatedAtMs: 1,
					},
					profiles: [],
					logins: null,
				},
			],
		]);
		const onOpenAccounts = vi.fn();
		render(
			<BackendRecoverySummary
				backend={readyBackend}
				onOpenAccounts={onOpenAccounts}
			/>,
		);
		expect(screen.getByText("Codex: Off (2 running)")).toBeTruthy();
		expect(screen.getByText("Claude Code: On (2)")).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: "Configure" }));
		expect(onOpenAccounts).toHaveBeenCalledExactlyOnceWith(
			"work-server",
			"codex",
		);
	});

	it("renders nothing for unreachable servers", () => {
		const unreachable: BackendStatus = {
			kind: "unreachable",
			profileId: "work-server",
			remote: { host: "work.example.test", port: 22, user: "dev" },
		};
		const { container } = render(
			<BackendRecoverySummary backend={unreachable} />,
		);
		expect(container.firstChild).toBeNull();
	});
});
