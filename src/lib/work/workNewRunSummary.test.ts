import { describe, expect, it } from "vitest";
import { launchPermissionLabel } from "@/lib/agents/providerPermissions";
import { t } from "@/lib/i18n";
import { PROVIDERS } from "@/types";
import {
	buildWorkNewRunSummary,
	type WorkNewRunSummaryInput,
} from "./workNewRunSummary";

function baseInput(
	patch: Partial<WorkNewRunSummaryInput> = {},
): WorkNewRunSummaryInput {
	return {
		provider: "claude",
		hostId: null,
		hostName: t("common.backend.thisComputer"),
		hasRemoteHosts: false,
		isRepo: true,
		checkout: { kind: "new" },
		accountId: null,
		accountChoices: [],
		weeklyPercent: null,
		model: null,
		effort: null,
		permission: "inherit",
		...patch,
	};
}

describe("buildWorkNewRunSummary", () => {
	it("shows only the provider when all settings are at defaults on a single-host, single-account setup", () => {
		expect(buildWorkNewRunSummary(baseInput())).toEqual([
			{ key: "provider", text: PROVIDERS.claude.label },
		]);
	});

	it("shows weekly usage once known and omits it when not checked yet", () => {
		expect(buildWorkNewRunSummary(baseInput({ weeklyPercent: 12 }))).toEqual([
			{ key: "provider", text: PROVIDERS.claude.label },
			{ key: "weekly", text: t("work.new.weekUse", { percent: 12 }) },
		]);
		expect(buildWorkNewRunSummary(baseInput({ weeklyPercent: null }))).toEqual([
			{ key: "provider", text: PROVIDERS.claude.label },
		]);
	});

	it("says that the cloud is used if possible, beside what this computer would use", () => {
		expect(
			buildWorkNewRunSummary(baseInput({ provider: "codex", cloudIfPossible: true, model: "gpt" })).map(({ key, text }) => [key, text]),
		).toEqual([
			["host", t("work.place.ifPossible", { name: "Codex Cloud" })],
			["provider", PROVIDERS.codex.label],
			["model", "gpt"],
		]);
	});

	it("keeps the host visible when remote hosts are configured or a remote host is selected", () => {
		expect(buildWorkNewRunSummary(baseInput({ hasRemoteHosts: true }))).toEqual(
			[
				{ key: "host", text: t("common.backend.thisComputer") },
				{ key: "provider", text: PROVIDERS.claude.label },
			],
		);
		expect(
			buildWorkNewRunSummary(
				baseInput({ hostId: "host-1", hostName: "Build box", hasRemoteHosts: true }),
			),
		).toEqual([
			{ key: "host", text: "Build box" },
			{ key: "provider", text: PROVIDERS.claude.label },
		]);
	});

	it("shows the account when a named account is selected or multiple accounts exist", () => {
		const work = { id: "claude-work", name: "work" };
		expect(
			buildWorkNewRunSummary(
				baseInput({ accountId: "claude-work", accountChoices: [work] }),
			),
		).toEqual([
			{ key: "account", text: "work" },
			{ key: "provider", text: PROVIDERS.claude.label },
		]);
		expect(
			buildWorkNewRunSummary(
				baseInput({ accountId: null, accountChoices: [work] }),
			),
		).toEqual([
			{ key: "account", text: t("agents.quickDispatch.defaultAccount") },
			{ key: "provider", text: PROVIDERS.claude.label },
		]);
	});

	it("shows explicit overrides for model, labeled effort, non-default checkout, and danger-toned bypass permission", () => {
		expect(
			buildWorkNewRunSummary(
				baseInput({
					checkout: { kind: "own" },
					model: "claude-sonnet-4-6",
					modelLabel: "Sonnet 4.6",
					effort: "high",
					effortLabel: "High",
					permission: "bypass_approvals",
				}),
			),
		).toEqual([
			{ key: "place", text: t("work.new.inOwnCheckout") },
			{ key: "provider", text: PROVIDERS.claude.label },
			{ key: "model", text: "Sonnet 4.6" },
			{ key: "effort", text: t("work.new.effortSummary", { effort: "High" }) },
			{
				key: "permission",
				text: launchPermissionLabel("bypass_approvals"),
				tone: "danger",
			},
		]);
	});

	it("omits local model, effort, permission, and checkout for cloud destinations", () => {
		expect(
			buildWorkNewRunSummary(
				baseInput({
					provider: "codex",
					cloud: { kind: "cloud", environmentId: "env-1" },
					environmentName: "Production",
					checkout: { kind: "own" },
					model: "gpt-5",
					effort: "high",
					permission: "bypass_approvals",
				}),
			),
		).toEqual([
			{ key: "host", text: t("work.cloud.on", { name: "Codex Cloud" }) },
			{ key: "environment", text: "Production" },
			{ key: "provider", text: PROVIDERS.codex.label },
		]);
	});

	it("shows the target server backend's effective approval mode and origin for fallback, saved default, override, and unreadable states", () => {
		const server = { hostId: "host-1", hostName: "Build box", hasRemoteHosts: true };

		expect(
			buildWorkNewRunSummary(
				baseInput({
					...server,
					remotePermission: {
						status: "ready",
						resolved: { mode: "default", origin: "backend_fallback" },
					},
				}),
			),
		).toEqual([
			{ key: "host", text: "Build box" },
			{ key: "provider", text: PROVIDERS.claude.label },
			{
				key: "permission",
				text: t("work.new.permissionOrigin.serverFallback", {
					mode: t("agents.chat.permissionDefault"),
					host: "Build box",
				}),
			},
		]);

		expect(
			buildWorkNewRunSummary(
				baseInput({
					...server,
					remotePermission: {
						status: "ready",
						resolved: { mode: "default", origin: "backend_default" },
					},
				}),
			),
		).toEqual([
			{ key: "host", text: "Build box" },
			{ key: "provider", text: PROVIDERS.claude.label },
			{
				key: "permission",
				text: t("work.new.permissionOrigin.serverDefault", {
					mode: t("agents.chat.permissionDefault"),
					host: "Build box",
				}),
			},
		]);

		expect(
			buildWorkNewRunSummary(
				baseInput({
					...server,
					remotePermission: {
						status: "ready",
						resolved: { mode: "skip_permissions", origin: "backend_default" },
					},
				}),
			),
		).toEqual([
			{ key: "host", text: "Build box" },
			{ key: "provider", text: PROVIDERS.claude.label },
			{
				key: "permission",
				text: t("work.new.permissionOrigin.serverDefault", {
					mode: t("agents.chat.permissionSkip"),
					host: "Build box",
				}),
				tone: "danger",
			},
		]);

		expect(
			buildWorkNewRunSummary(
				baseInput({
					...server,
					permission: "auto_edit",
					remotePermission: { status: "reading" },
				}),
			),
		).toEqual([
			{ key: "host", text: "Build box" },
			{ key: "provider", text: PROVIDERS.claude.label },
			{
				key: "permission",
				text: t("work.new.permissionOrigin.override", {
					mode: launchPermissionLabel("auto_edit"),
				}),
			},
		]);

		expect(
			buildWorkNewRunSummary(
				baseInput({
					...server,
					permission: "bypass_approvals",
					remotePermission: {
						status: "ready",
						resolved: { mode: "default", origin: "backend_fallback" },
					},
				}),
			),
		).toEqual([
			{ key: "host", text: "Build box" },
			{ key: "provider", text: PROVIDERS.claude.label },
			{
				key: "permission",
				text: t("work.new.permissionOrigin.override", {
					mode: launchPermissionLabel("bypass_approvals"),
				}),
				tone: "danger",
			},
		]);

		expect(
			buildWorkNewRunSummary(
				baseInput({
					...server,
					remotePermission: { status: "unreadable" },
				}),
			),
		).toEqual([
			{ key: "host", text: "Build box" },
			{ key: "provider", text: PROVIDERS.claude.label },
			{
				key: "permission",
				text: t("work.new.permissionOrigin.unavailable", {
					host: "Build box",
				}),
			},
		]);

		// While the remote backend's defaults are still being read, omit rather than guess.
		expect(
			buildWorkNewRunSummary(
				baseInput({
					...server,
					remotePermission: { status: "reading" },
				}),
			),
		).toEqual([
			{ key: "host", text: "Build box" },
			{ key: "provider", text: PROVIDERS.claude.label },
		]);
	});
});
