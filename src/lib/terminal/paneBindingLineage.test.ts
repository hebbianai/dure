import { describe, expect, it } from "vitest";
import {
	attachPaneBinding,
	paneBindingLineage,
	paneLineageParameter,
	replacePaneBinding,
} from "@/lib/terminal/paneBindingLineage";
import {
	hmuxManagedBinding,
	hmuxStandaloneBinding,
} from "@/lib/terminal/terminalBinding";

const shell = (sessionId: string) => hmuxStandaloneBinding(sessionId, "ws");
const session = (sessionId: string) => ({ sessionId, workspaceId: "ws" });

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
			bindingLineage: [session("s-1")],
		});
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
			bindingLineage: [session("s-1")],
		};
		expect(replacePaneBinding(params, shell("s-2"))).toEqual(params);
	});

	it("takes a Session the pane shows again out of its past", () => {
		const back = replacePaneBinding(
			{
				sessionId: "s-2",
				binding: shell("s-2"),
				bindingLineage: [session("s-1")],
			},
			shell("s-1"),
		);
		expect(back.bindingLineage).toEqual([session("s-2")]);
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

	it("clears an emptied lineage explicitly, since Dockview merges updates", () => {
		const next = replacePaneBinding(
			{ sessionId: "term-1", bindingLineage: [session("s-1")] },
			shell("s-1"),
		);
		expect(next).toHaveProperty("bindingLineage", undefined);
	});
});

describe("attachPaneBinding", () => {
	it("records nothing and drops what the pane remembered for another Session", () => {
		expect(
			attachPaneBinding(
				{
					sessionId: "s-2",
					binding: shell("s-2"),
					bindingLineage: [session("s-1")],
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
			bindingLineage: [session("s-1")],
		};
		expect(attachPaneBinding(params, shell("s-2"))).toEqual(params);
	});
});

describe("paneLineageParameter", () => {
	it("carries the pane's past and the Session it shows into new parameters", () => {
		expect(
			paneLineageParameter(
				{
					sessionId: "s-2",
					binding: shell("s-2"),
					bindingLineage: [session("s-1")],
				},
				hmuxManagedBinding("s-3", "ws"),
			),
		).toEqual({ bindingLineage: [session("s-1"), session("s-2")] });
		// An Agent pane has no binding of its own: its lineage stays.
		expect(
			paneLineageParameter(
				{ agentRef: { agentId: "a1" }, bindingLineage: [session("s-1")] },
				hmuxManagedBinding("s-3", "ws"),
			),
		).toEqual({ bindingLineage: [session("s-1")] });
		expect(
			paneLineageParameter({ agentRef: { agentId: "a1" } }, shell("s-1")),
		).toEqual({});
	});
});

describe("paneBindingLineage", () => {
	it("reads well-formed entries and drops the rest", () => {
		expect(
			paneBindingLineage({
				bindingLineage: [
					session("s-1"),
					{ sessionId: "s-2" },
					"s-3",
					{ sessionId: "", workspaceId: "ws" },
					session("s-4"),
				],
			}),
		).toEqual([session("s-1"), session("s-4")]);
		expect(paneBindingLineage({ bindingLineage: "s-1" })).toEqual([]);
		expect(paneBindingLineage({})).toEqual([]);
	});
});
