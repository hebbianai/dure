// Synthetic QA fixture for Settings → Stats and usage → Usage by agent (#5199).
// Uses synthetic agent names, logins, and token figures only (zero real accounts).
// `?scene=` selects `<state>-<lang>` where state is `full`, `partial-prior`, or
// `older-host`, and lang is `en` or `ko`.

import { createRoot } from "react-dom/client";
import type {
	AccountUsageByAgentProvider,
	AccountUsageByAgentSnapshot,
} from "../../cli/lib/contracts/account-usage-by-agent.mjs";
import { AgentUsageSection } from "@/components/settings/AgentUsageSection";
import { ensureLangLoaded, type Lang, setLang } from "@/lib/i18n";
import type { AccountUsageByAgentReadResult } from "@/lib/ipc/dureAccountUsageByAgent";
import type { DureBackendProfileSummary } from "@/lib/ipc/dureBackendProfiles";
import { exposeQaHarnessGlobals } from "@/lib/qa/qaHarnessGlobals";
import {
	testDureBackendProfile,
	testDureBackendRouteAuthority,
} from "@/test/dureBackendRouteFixtures";
import { useStore } from "@/store";
import "@/index.css";

const rawScene = new URLSearchParams(location.search).get("scene") ?? "full-en";
const match = rawScene.match(/^(full|partial-prior|older-host)-(en|ko)$/u);
const mode = (match?.[1] ?? "full") as "full" | "partial-prior" | "older-host";
const lang = (match?.[2] ?? "en") as Lang;

await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;
exposeQaHarnessGlobals(window, useStore, undefined);

const HOUR = 3_600_000;
const TO = Date.UTC(2026, 11, 30, 12, 0, 0);
const SPAN_HOURS = mode === "partial-prior" ? 48 : 24;
const FROM = TO - SPAN_HOURS * HOUR;
const PREV_TO = FROM - 1;
const PREV_FROM = FROM - (TO - FROM);

const PROFILES: DureBackendProfileSummary[] = [
	testDureBackendProfile("local", "local", { default: true }),
	testDureBackendProfile("build-linux", "ssh"),
];

const ROUTE = testDureBackendRouteAuthority("backend-local", "local-v1", "local");
const CLAUDE: AccountUsageByAgentProvider = "claude";
const CODEX: AccountUsageByAgentProvider = "codex";

const FINCH_SONNET_CURRENT = {
	providerId: CLAUDE,
	model: "claude-sonnet-synthetic",
	modelTokens: 1_546_000,
	calls: 12,
	input: 400_000,
	cached: 940_000,
	cacheWrite: 160_000,
	output: 46_000,
	breakdown: {
		itself: { calls: 6, input: 220_000, cached: 460_000, cacheWrite: 80_000, output: 26_000 },
		forks: { calls: 6, input: 180_000, cached: 480_000, cacheWrite: 80_000, output: 20_000 },
		unknown: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
	},
	compaction: {
		count: 2,
		paired: 1,
		medianBeforeTokens: 160_000,
		medianAfterTokens: 80_000,
		intervals: 1,
		medianIntervalMs: 2_700_000,
	},
};

const WREN_CODEX_CURRENT = {
	providerId: CODEX,
	model: "codex-synthetic",
	modelTokens: 468_000,
	calls: 5,
	input: 140_000,
	cached: 310_000,
	cacheWrite: null,
	output: 18_000,
	breakdown: {
		itself: { calls: 5, input: 140_000, cached: 310_000, cacheWrite: null, output: 18_000 },
		forks: { calls: 0, input: 0, cached: 0, cacheWrite: null, output: 0 },
		unknown: { calls: 0, input: 0, cached: 0, cacheWrite: null, output: 0 },
	},
};

const FINCH_SONNET_PREVIOUS_PARTIAL = {
	providerId: CLAUDE,
	model: "claude-sonnet-synthetic",
	modelTokens: 377_000,
	calls: 4,
	input: 115_000,
	cached: 220_000,
	cacheWrite: 30_000,
	output: 12_000,
	breakdown: {
		itself: { calls: 3, input: 95_000, cached: 180_000, cacheWrite: 25_000, output: 9_000 },
		forks: { calls: 1, input: 20_000, cached: 40_000, cacheWrite: 5_000, output: 3_000 },
		unknown: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
	},
	compaction: {
		count: 1,
		paired: 0,
		medianBeforeTokens: null,
		medianAfterTokens: null,
		intervals: 0,
		medianIntervalMs: null,
	},
};

const FINCH_SONNET_PREVIOUS_FULL = {
	providerId: CLAUDE,
	model: "claude-sonnet-synthetic",
	modelTokens: 665_000,
	calls: 6,
	input: 200_000,
	cached: 380_000,
	cacheWrite: 65_000,
	output: 20_000,
	breakdown: {
		itself: { calls: 5, input: 180_000, cached: 340_000, cacheWrite: 60_000, output: 16_000 },
		forks: { calls: 1, input: 20_000, cached: 40_000, cacheWrite: 5_000, output: 4_000 },
		unknown: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
	},
	compaction: {
		count: 2,
		paired: 1,
		medianBeforeTokens: 150_000,
		medianAfterTokens: 75_000,
		intervals: 1,
		medianIntervalMs: 5_400_000,
	},
};

const FULL_SNAPSHOT: AccountUsageByAgentSnapshot = {
	fromMs: FROM,
	toMs: TO,
	complete: true,
	resumable: false,
	rows: [
		{
			providerId: "claude",
			accountId: "login-alpha",
			agentId: "agent-1234567890abcdef",
			agentName: "Finch",
			calls: 8,
			input: 280_000,
			cached: 620_000,
			cacheWrite: 120_000,
			output: 32_000,
			firstAtMs: FROM + 60_000,
			lastAtMs: TO - 60_000,
			uncertain: false,
			breakdown: {
				itself: { calls: 4, input: 160_000, cached: 320_000, cacheWrite: 60_000, output: 18_000 },
				forks: { calls: 4, input: 120_000, cached: 300_000, cacheWrite: 60_000, output: 14_000 },
				unknown: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
			},
		},
		{
			providerId: "claude",
			accountId: "login-beta",
			agentId: "agent-1234567890abcdef",
			agentName: "Finch",
			calls: 4,
			input: 120_000,
			cached: 320_000,
			cacheWrite: 40_000,
			output: 14_000,
			firstAtMs: FROM + 120_000,
			lastAtMs: TO - 30_000,
			uncertain: false,
			breakdown: {
				itself: { calls: 2, input: 60_000, cached: 140_000, cacheWrite: 20_000, output: 8_000 },
				forks: { calls: 2, input: 60_000, cached: 180_000, cacheWrite: 20_000, output: 6_000 },
				unknown: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
			},
		},
		{
			providerId: "codex",
			accountId: "login-gamma",
			agentId: "agent-fedcba9876543210",
			agentName: "Wren",
			calls: 5,
			input: 140_000,
			cached: 310_000,
			cacheWrite: null,
			output: 18_000,
			firstAtMs: FROM + 180_000,
			lastAtMs: TO - 90_000,
			uncertain: false,
			breakdown: {
				itself: { calls: 5, input: 140_000, cached: 310_000, cacheWrite: null, output: 18_000 },
				forks: { calls: 0, input: 0, cached: 0, cacheWrite: null, output: 0 },
				unknown: { calls: 0, input: 0, cached: 0, cacheWrite: null, output: 0 },
			},
		},
		{
			providerId: "claude",
			accountId: null,
			agentId: null,
			agentName: null,
			calls: 2,
			input: 22_000,
			cached: 48_000,
			cacheWrite: 6_000,
			output: 4_000,
			firstAtMs: FROM + 300_000,
			lastAtMs: TO - 200_000,
			uncertain: true,
			breakdown: {
				itself: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
				forks: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
				unknown: { calls: 2, input: 22_000, cached: 48_000, cacheWrite: 6_000, output: 4_000 },
			},
		},
	],
	agents: [
		{
			agentId: "agent-1234567890abcdef",
			agentName: "Finch",
			loginCount: 2,
			uncertain: false,
			models: [FINCH_SONNET_CURRENT],
		},
		{
			agentId: "agent-fedcba9876543210",
			agentName: "Wren",
			loginCount: 1,
			uncertain: false,
			models: [WREN_CODEX_CURRENT],
		},
		{
			agentId: null,
			agentName: null,
			loginCount: 0,
			uncertain: true,
			models: [
				{
					providerId: "claude",
					model: null,
					modelTokens: null,
					calls: 2,
					input: 22_000,
					cached: 48_000,
					cacheWrite: 6_000,
					output: 4_000,
					breakdown: {
						itself: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
						forks: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
						unknown: { calls: 2, input: 22_000, cached: 48_000, cacheWrite: 6_000, output: 4_000 },
					},
				},
			],
		},
	],
	previous: {
		fromMs: PREV_FROM,
		toMs: PREV_TO,
		complete: mode !== "partial-prior",
		resumable: false,
		rows:
			mode === "partial-prior"
				? [
						{
							providerId: "claude",
							accountId: "login-alpha",
							agentId: "agent-1234567890abcdef",
							agentName: "Finch",
							calls: 4,
							input: 115_000,
							cached: 220_000,
							cacheWrite: 30_000,
							output: 12_000,
							firstAtMs: PREV_FROM + 60_000,
							lastAtMs: PREV_TO - 60_000,
							uncertain: false,
							breakdown: {
								itself: { calls: 3, input: 95_000, cached: 180_000, cacheWrite: 25_000, output: 9_000 },
								forks: { calls: 1, input: 20_000, cached: 40_000, cacheWrite: 5_000, output: 3_000 },
								unknown: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
							},
						},
					]
				: [
						{
							providerId: "claude",
							accountId: "login-alpha",
							agentId: "agent-1234567890abcdef",
							agentName: "Finch",
							calls: 6,
							input: 200_000,
							cached: 380_000,
							cacheWrite: 65_000,
							output: 20_000,
							firstAtMs: PREV_FROM + 60_000,
							lastAtMs: PREV_TO - 60_000,
							uncertain: false,
							breakdown: {
								itself: { calls: 5, input: 180_000, cached: 340_000, cacheWrite: 60_000, output: 16_000 },
								forks: { calls: 1, input: 20_000, cached: 40_000, cacheWrite: 5_000, output: 4_000 },
								unknown: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
							},
						},
					],
		agents:
			mode === "partial-prior"
				? [
						{
							agentId: "agent-1234567890abcdef",
							agentName: "Finch",
							loginCount: 1,
							uncertain: false,
							models: [FINCH_SONNET_PREVIOUS_PARTIAL],
						},
					]
				: [
						{
							agentId: "agent-1234567890abcdef",
							agentName: "Finch",
							loginCount: 1,
							uncertain: false,
							models: [FINCH_SONNET_PREVIOUS_FULL],
						},
					],
	},
};

const OLDER_HOST_SNAPSHOT: AccountUsageByAgentSnapshot = {
	fromMs: FROM,
	toMs: TO,
	complete: true,
	resumable: false,
	rows: FULL_SNAPSHOT.rows.slice(0, 3).map(({ breakdown: _drop, ...rest }) => rest),
};

const readUsage = async (): Promise<AccountUsageByAgentReadResult> => {
	if (mode === "older-host") {
		return {
			kind: "ready",
			snapshot: OLDER_HOST_SNAPSHOT,
			routeAuthority: ROUTE,
			compareSupported: false,
			modelsSupported: false,
		};
	}
	return {
		kind: "ready",
		snapshot: FULL_SNAPSHOT,
		routeAuthority: ROUTE,
		compareSupported: true,
		modelsSupported: true,
	};
};

createRoot(document.getElementById("root")!).render(
	<div className="mx-auto max-w-[740px] p-4">
		<AgentUsageSection
			initialHours={SPAN_HOURS}
			defaultExpandedAgentKeys={["agent-1234567890abcdef"]}
			listProfiles={async () => PROFILES}
			readUsage={readUsage}
		/>
	</div>,
);
