import { describe, expect, it } from "vitest";
import {
	buildNativeAgentRehostPresentation,
	parseNativeAgentRehostCommand,
	parseNativeAgentRehostPresentation,
} from "./agentRehostSurface";

describe("agentRehostSurface", () => {
	it("builds an update offer presentation from pane update state", () => {
		const presentation = buildNativeAgentRehostPresentation({
			refreshing: false,
			offer: {
				agentId: "agent-1",
				name: "Builder",
				profileId: "local",
				sessionId: "session-1",
				fromVersion: "0.2.75",
				toVersion: "0.2.76",
			},
		});
		expect(presentation).toEqual({
			refreshing: false,
			offerVersion: "0.2.76",
			rowText: null,
			refused: false,
		});
	});

	it("marks refused rows with their message and tone flag", () => {
		const presentation = buildNativeAgentRehostPresentation({
			refreshing: false,
			offer: {
				agentId: "agent-1",
				name: "Builder",
				profileId: "local",
				sessionId: "session-1",
				fromVersion: "0.2.75",
				toVersion: "0.2.76",
			},
			refused: {
				agentId: "agent-1",
				name: "Builder",
				profileId: "local",
				sessionId: "session-1",
				fromVersion: "0.2.75",
				toVersion: "0.2.76",
				state: { kind: "refused", message: "Backend busy" },
			},
		});
		expect(presentation.refused).toBe(true);
		expect(presentation.offerVersion).toBe("0.2.76");
		expect(presentation.rowText).toContain("Backend busy");
	});

	it("validates rehost presentations and rejects malformed or unbounded payloads", () => {
		expect(
			parseNativeAgentRehostPresentation({
				refreshing: true,
				offerVersion: "0.3.1",
				rowText: "Updating to 0.3.1",
				refused: false,
			}),
		).toEqual({
			refreshing: true,
			offerVersion: "0.3.1",
			rowText: "Updating to 0.3.1",
			refused: false,
		});

		expect(
			parseNativeAgentRehostPresentation({
				refreshing: false,
				offerVersion: null,
				rowText: null,
				refused: false,
			}),
		).toEqual({
			refreshing: false,
			offerVersion: null,
			rowText: null,
			refused: false,
		});

		expect(
			parseNativeAgentRehostPresentation({
				refreshing: "no",
				offerVersion: null,
				rowText: null,
				refused: false,
			}),
		).toBeUndefined();
		expect(
			parseNativeAgentRehostPresentation({
				refreshing: false,
				offerVersion: "x".repeat(65),
				rowText: null,
				refused: false,
			}),
		).toBeUndefined();
		expect(
			parseNativeAgentRehostPresentation({
				refreshing: false,
				offerVersion: null,
				rowText: "x".repeat(513),
				refused: false,
			}),
		).toBeUndefined();
	});

	it("validates only the update command", () => {
		expect(parseNativeAgentRehostCommand({ kind: "update" })).toEqual({
			kind: "update",
		});
		expect(parseNativeAgentRehostCommand({ kind: "other" })).toBeUndefined();
		expect(parseNativeAgentRehostCommand(null)).toBeUndefined();
	});
});
