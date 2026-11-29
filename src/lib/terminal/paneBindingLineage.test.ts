import { describe, expect, it } from "vitest";
import {
	agentPaneLineageParameter,
	attachPaneBinding,
	convertedPaneLineageParameter,
	paneBindingLineage,
	replacePaneBinding,
} from "@/lib/terminal/paneBindingLineage";
import {
	hmuxManagedBinding,
	hmuxStandaloneBinding,
} from "@/lib/terminal/terminalBinding";

const shell = (sessionId: string) => hmuxStandaloneBinding(sessionId, "ws");
const session = (sessionId: string) => ({ sessionId, workspaceId: "ws" });
/** A lineage recorded as the pane went on in `through`. */
const recorded = (through: string, ...shown: string[]) => ({
	through: session(through),
	sessions: shown.map(session),
});

describe("replacePaneBinding", () => {
	it("moves the pane to the new Session and records the one it showed", () => {
		const next = replacePaneBinding(
			{ sessionId: "s-1", cwd: "/repo", binding: shell("s-1"), title: "x" },
			hmuxManagedBinding("s-2", "ws"),
		);
		expect(next).toEqual({
			sessionId: "s-2",
			cwd: "/repo",
			binding: hmuxManagedBinding("s-2", "ws"),
			title: "x",
			bindingLineage: recorded("s-2", "s-1"),
		});
		expect(paneBindingLineage(next)).toEqual([session("s-1")]);
	});

	it("keeps every Session the pane showed, oldest first", () => {
		const rehosted = replacePaneBinding(
			{ sessionId: "s-1", binding: shell("s-1") },
			shell("s-2"),
		);
		const upgraded = replacePaneBinding(rehosted, shell("s-3"));
		expect(paneBindingLineage(upgraded)).toEqual([
			session("s-1"),
			session("s-2"),
		]);
	});

	it("changes nothing when the pane already shows the Session", () => {
		const params = {
			sessionId: "s-2",
			binding: shell("s-2"),
			bindingLineage: recorded("s-2", "s-1"),
		};
		expect(replacePaneBinding(params, shell("s-2"))).toEqual(params);
	});

	it("takes a Session the pane shows again out of its past", () => {
		const back = replacePaneBinding(
			{
				sessionId: "s-2",
				binding: shell("s-2"),
				bindingLineage: recorded("s-2", "s-1"),
			},
			shell("s-1"),
		);
		expect(back.bindingLineage).toEqual(recorded("s-1", "s-2"));
	});

	it("keeps the newest sixteen Sessions", () => {
		let params: Record<string, unknown> = {
			sessionId: "s-0",
			binding: shell("s-0"),
		};
		for (let index = 1; index <= 20; index += 1) {
			params = replacePaneBinding(params, shell(`s-${index}`));
		}
		const lineage = paneBindingLineage(params);
		expect(lineage).toHaveLength(16);
		expect(lineage[0]).toEqual(session("s-4"));
		expect(lineage[lineage.length - 1]).toEqual(session("s-19"));
	});

	it("records nothing for a pane that had no Session", () => {
		expect(
			replacePaneBinding({ sessionId: "term-1" }, shell("s-1")),
		).not.toHaveProperty("bindingLineage");
	});

	it("does not carry a lineage recorded for another Session", () => {
		const next = replacePaneBinding(
			{
				sessionId: "s-2",
				binding: shell("s-2"),
				bindingLineage: recorded("s-other", "s-1"),
			},
			shell("s-3"),
		);
		expect(paneBindingLineage(next)).toEqual([session("s-2")]);
	});
});

describe("paneBindingLineage", () => {
	it("counts only while the pane shows what the lineage was recorded for", () => {
		const rehosted = replacePaneBinding(
			{ sessionId: "s-0", binding: shell("s-0") },
			shell("s-1"),
		);
		expect(paneBindingLineage(rehosted)).toEqual([session("s-0")]);
		// A write that bypasses the owner moves the pane to another Session.
		const direct = { ...rehosted, sessionId: "s-2", binding: shell("s-2") };
		expect(paneBindingLineage(direct)).toEqual([]);
	});

	it("reads well-formed entries and drops the rest", () => {
		expect(
			paneBindingLineage({
				binding: shell("s-9"),
				bindingLineage: {
					through: session("s-9"),
					sessions: [
						session("s-1"),
						{ sessionId: "s-2" },
						"s-3",
						{ sessionId: "", workspaceId: "ws" },
						session("s-4"),
					],
				},
			}),
		).toEqual([session("s-1"), session("s-4")]);
		expect(
			paneBindingLineage({
				binding: shell("s-9"),
				bindingLineage: [session("s-1")],
			}),
		).toEqual([]);
		expect(paneBindingLineage({})).toEqual([]);
	});

	it("anchors an Agent pane's lineage to its Agent, never to a leftover binding", () => {
		const params = {
			agentRef: { agentId: "a1" },
			binding: shell("s-stale"),
			bindingLineage: {
				through: { agentId: "a1" },
				sessions: [session("s-1")],
			},
		};
		expect(paneBindingLineage(params)).toEqual([session("s-1")]);
		expect(
			paneBindingLineage({ ...params, agentRef: { agentId: "a2" } }),
		).toEqual([]);
	});
});

describe("attachPaneBinding", () => {
	it("records nothing and drops what the pane remembered for another Session", () => {
		expect(
			attachPaneBinding(
				{
					sessionId: "s-2",
					binding: shell("s-2"),
					bindingLineage: recorded("s-2", "s-1"),
					cwd: "/repo",
				},
				shell("s-other"),
			),
		).toEqual({
			sessionId: "s-other",
			binding: shell("s-other"),
			bindingLineage: undefined,
			cwd: "/repo",
		});
		expect(
			attachPaneBinding(
				{ sessionId: "s-1", binding: shell("s-1") },
				shell("s-2"),
			),
		).not.toHaveProperty("bindingLineage");
	});

	it("keeps the lineage when the pane already shows the Session", () => {
		const params = {
			sessionId: "s-2",
			binding: shell("s-2"),
			bindingLineage: recorded("s-2", "s-1"),
		};
		expect(attachPaneBinding(params, shell("s-2"))).toEqual(params);
	});
});

describe("Agent pane lineage", () => {
	it("carries a converted shell's past and the Session it showed to its Agent", () => {
		expect(
			convertedPaneLineageParameter(
				{
					sessionId: "s-2",
					binding: shell("s-2"),
					bindingLineage: recorded("s-2", "s-1"),
				},
				"a1",
				hmuxManagedBinding("s-3", "ws"),
			),
		).toEqual({
			bindingLineage: {
				through: { agentId: "a1" },
				sessions: [session("s-1"), session("s-2")],
			},
		});
	});

	it("keeps what was recorded for the Agent when its pane is rewritten", () => {
		const kept = {
			bindingLineage: {
				through: { agentId: "a1" },
				sessions: [session("s-1")],
			},
		};
		expect(
			agentPaneLineageParameter({ agentRef: { agentId: "a1" }, ...kept }, "a1"),
		).toEqual(kept);
		expect(
			agentPaneLineageParameter({ agentRef: { agentId: "a2" }, ...kept }, "a2"),
		).toEqual({});
		expect(
			agentPaneLineageParameter({ agentRef: { agentId: "a1" } }, "a1"),
		).toEqual({});
	});
});
