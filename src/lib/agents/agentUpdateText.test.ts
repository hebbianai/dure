import { describe, expect, it } from "vitest";
import {
	agentUpdateProgressText,
	agentUpdateRowText,
} from "@/lib/agents/agentUpdateText";
import { t } from "@/lib/i18n";

const versions = { from: "0.2.142", to: "0.2.150" };

describe("Update agents texts", () => {
	it("names the version each failure leaves the agent on", () => {
		expect(
			agentUpdateRowText({ kind: "refused", message: "No." }, versions),
		).toBe(
			t("agents.update.state.refused", { message: "No.", version: "0.2.142" }),
		);
		expect(
			agentUpdateRowText({ kind: "start_failed", message: "No." }, versions),
		).toBe(
			t("agents.update.state.startFailed", {
				message: "No.",
				version: "0.2.150",
			}),
		);
	});

	it("says why an agent waits, or the backend's words for a reason it does not know", () => {
		expect(
			agentUpdateRowText(
				{ kind: "waiting", reason: "agent_provider_limit", message: "" },
				versions,
			),
		).toBe(t("agents.update.state.usageLimit"));
		expect(
			agentUpdateRowText(
				{ kind: "waiting", reason: "scheduled_beside_unknown", message: "" },
				versions,
			),
		).toBe(t("agents.update.state.unknownWork"));
		expect(
			agentUpdateRowText(
				{ kind: "waiting", reason: null, message: "The session is busy." },
				versions,
			),
		).toBe("The session is busy.");
		expect(
			agentUpdateRowText({ kind: "ready", scheduled: true }, versions),
		).toBe(t("agents.update.state.readyScheduled"));
	});

	it("counts a run's progress", () => {
		expect(agentUpdateProgressText({ total: 5, updated: 2, waiting: 3 })).toBe(
			t("agents.update.settings.progressMany", {
				updated: 2,
				total: 5,
				waiting: 3,
			}),
		);
		expect(agentUpdateProgressText({ total: 5, updated: 4, waiting: 1 })).toBe(
			t("agents.update.settings.progressOne", { updated: 4, total: 5 }),
		);
		expect(agentUpdateProgressText({ total: 5, updated: 5, waiting: 0 })).toBe(
			t("agents.update.settings.progressNone", { updated: 5, total: 5 }),
		);
	});
});
