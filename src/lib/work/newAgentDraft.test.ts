import { describe, expect, it } from "vitest";
import {
	accountAtLimit,
	changeNewAgentChoices,
	appendNewAgentDraft,
	onlyCurrentLead,
} from "./newAgentDraft";

describe("New agent draft", () => {
	it("forgets the selected environment when the login changes and leaves Cloud on a server or another provider", () => {
		const current = {
			cloud: { kind: "cloud" as const, environmentId: "ws~asenvcfg_qa" },
			projectId: null,
			hostId: null,
			accountId: "one",
			model: null,
			effort: null,
			permission: "inherit" as const,
			provider: "codex" as const,
			name: null,
			reportsTo: null,
		};
		expect(changeNewAgentChoices(current, { name: "review" }).cloud).toEqual(
			current.cloud,
		);
		const initial = { ...current, accountChoice: "app_selected" as const };
		expect(changeNewAgentChoices(initial, { name: "review" }).accountChoice).toBe("app_selected");
		expect(changeNewAgentChoices(initial, { accountId: initial.accountId }).accountChoice).toBe("fixed");
		expect(changeNewAgentChoices(initial, { accountId: "two" }).accountChoice).toBe("fixed");
		// Another provider or computer brings its own account, which nobody picked.
		const picked = { ...current, accountChoice: "fixed" as const };
		for (const patch of [{ provider: "claude" as const, accountId: "three" }, { hostId: "lab" }]) {
			const next = changeNewAgentChoices(picked, patch);
			expect(next.accountChoice).toBe("app_selected");
			expect(changeNewAgentChoices(next, { accountId: "four" }).accountChoice).toBe("fixed");
		}
		for (const patch of [{ projectId: "two" }, { folderPath: "/other" }]) {
			expect(changeNewAgentChoices(current, patch).cloud).toEqual({
				kind: "cloud",
			});
		}
		expect(changeNewAgentChoices(current, { accountId: "two" }).cloud).toEqual({
			kind: "cloud",
		});
		expect(
			changeNewAgentChoices(current, { hostId: "lab" }).cloud,
		).toBeUndefined();
		expect(
			changeNewAgentChoices(current, { provider: "claude" }).cloud,
		).toBeUndefined();
	});
	it("keeps one place: the cloud, the cloud if possible, or a computer", () => {
		const start = {
			projectId: "cedar", hostId: null, provider: "codex", accountId: "work", model: "model", effort: null,
			permission: "inherit", name: null, reportsTo: null, cloud: { kind: "cloud" },
		} as const;
		const ifPossible = changeNewAgentChoices(start, { cloudIfPossible: true, hostId: null });
		// It may run here, so what was picked for this computer stays.
		expect(ifPossible).toMatchObject({ cloud: undefined, cloudIfPossible: true, projectId: "cedar", model: "model" });
		expect(changeNewAgentChoices(ifPossible, { projectId: "grove", folderPath: undefined }).cloudIfPossible).toBe(true);
		expect(changeNewAgentChoices(ifPossible, { cloud: { kind: "cloud" } }).cloudIfPossible).toBeUndefined();
		expect(changeNewAgentChoices(ifPossible, { hostId: "server" }).cloudIfPossible).toBeUndefined();
		expect(changeNewAgentChoices(ifPossible, { provider: "grok" }).cloudIfPossible).toBeUndefined();
	});
	it("clears credentials and parent when the chosen project moves to another computer", () => {
		const next = changeNewAgentChoices(
			{
				projectId: "local",
				hostId: null,
				provider: "codex",
				accountId: "local-login",
				model: "model",
				effort: "high",
				permission: "inherit",
				name: "kept",
				reportsTo: "local-lead",
			},
			{ hostId: "remote", projectId: "remote-project" },
		);
		expect(next).toMatchObject({
			hostId: "remote",
			projectId: "remote-project",
			accountId: null,
			model: null,
			effort: null,
			reportsTo: null,
			name: "kept",
		});
	});
	it("blocks only known exhausted windows that have not reset", () => {
		expect(accountAtLimit([undefined, null], 100)).toBe(false);
		expect(accountAtLimit([{ usedPercent: 100, resetsAtMs: 101 }], 100)).toBe(
			true,
		);
		expect(accountAtLimit([{ usedPercent: 100, resetsAtMs: 99 }], 100)).toBe(
			false,
		);
		expect(accountAtLimit([{ usedPercent: 100, resetsAtMs: null }], 100)).toBe(
			true,
		);
	});
	it("appends the moved note and files without changing the destination's send state", () => {
		const draft = {
			body: "Already here",
			files: [],
			chosen: [],
			sending: false,
		};
		expect(appendNewAgentDraft(draft, { ...draft, body: "New note" })).toEqual({
			body: "Already here\n\nNew note",
			files: [],
		});
	});
	it("offers only one known current lead of the exact project", () => {
		const lead = { projectId: "cedar", lead: true, current: true };
		expect(onlyCurrentLead("cedar", [lead])).toBe(lead);
		expect(onlyCurrentLead("cedar", [lead, { ...lead }])).toBeUndefined();
		expect(onlyCurrentLead(null, [lead])).toBeUndefined();
		expect(
			onlyCurrentLead("cedar", [{ ...lead, current: false }]),
		).toBeUndefined();
	});
});
