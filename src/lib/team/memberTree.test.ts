import { describe, expect, it } from "vitest";
import { memberTree, membersLeftOut, membersShown, subtreeStates } from "@/lib/team/memberTree";
import { conversationKey, type TeamAgent, type TeamPrincipal } from "@/lib/team/teamModel";

const person = (id: string, name: string): TeamPrincipal => ({
	kind: "person",
	id,
	name,
	handle: id,
});
const agent = (
	id: string,
	owner: string,
	extra: Partial<TeamAgent> = {},
): TeamPrincipal => ({ kind: "agent", id, name: id, handle: id, owner, ...extra });

const directory = new Map(
	[
		person("mina", "Mina"),
		person("ray", "Ray"),
		person("ana", "Ana"),
		agent("lead", "mina", { state: "working" }),
		agent("child-a", "mina", { manager: "lead", state: "working" }),
		agent("child-b", "mina", { manager: "lead", state: "needs_owner" }),
		agent("grandchild", "mina", { manager: "child-a" }),
		agent("ray-agent", "ray", { manager: "lead" }),
		agent("loop-a", "ray", { manager: "loop-b" }),
		agent("loop-b", "ray", { manager: "loop-a" }),
	].map((principal) => [principal.id, principal]),
);

const outline = (nodes: ReturnType<typeof memberTree>["agents"], depth = 0): string[] =>
	nodes.flatMap((node) => [
		`${"  ".repeat(depth)}${node.agent.id}${node.outsideManager ? ` (outside: ${node.outsideManager})` : ""}`,
		...outline(node.children, depth + 1),
	]);

describe("memberTree", () => {
	const tree = memberTree({ directory, viewer: "ray" }, [...directory.keys()]);

	it("lists the viewer first, then people by name", () => {
		expect(tree.people.map((each) => each.id)).toEqual(["ray", "ana", "mina"]);
	});

	it("hangs agents under managers of the same owner, and never across owners or in a ring", () => {
		expect(outline(tree.agents)).toEqual([
			"loop-a",
			"loop-b",
			"ray-agent (outside: lead)",
			"lead",
			"  child-a",
			"    grandchild",
			"  child-b",
		]);
	});

	it("leaves an agent whose manager is not a member at the root", () => {
		const only = memberTree({ directory, viewer: "mina" }, ["child-a", "grandchild"]);
		expect(outline(only.agents)).toEqual(["child-a", "  grandchild"]);
	});

	it("counts a folded subtree by state only", () => {
		const lead = tree.agents.find((node) => node.agent.id === "lead");
		expect(lead && subtreeStates(lead)).toEqual([
			{ state: "needs_owner", count: 1 },
			{ state: "working", count: 1 },
			{ state: "offline", count: 1 },
		]);
	});
});

const C = conversationKey("o", "c");
const OTHER = conversationKey("o", "other");

describe("membersShown", () => {
	it("counts the members the list can name, more while the host has more or lists someone unknown", () => {
		const snapshot = (members: string[], more = false) => ({
			directory,
			members: new Map([[C, members]]),
			moreMembers: new Set(more ? [C] : []),
		});
		expect(membersShown(snapshot(["mina", "ray", "lead", "mina"]), C)).toEqual({ count: 3, more: false });
		expect(membersShown(snapshot(["mina", "ray"], true), C)).toEqual({ count: 2, more: true });
		expect(membersShown(snapshot(["mina", "zed"]), C)).toEqual({ count: 1, more: true });
	});

	it("says what the list leaves out once the people are read, named or not", () => {
		const snapshot = (members: string[], more = false, people = ["mina"]) => ({
			directory,
			members: new Map([[C, members]]),
			moreMembers: new Set(more ? [C] : []),
			organizationMembers: new Map([["o", people]]),
		});
		expect(membersLeftOut(snapshot(["mina", "ray"]), "o", C)).toBeUndefined();
		expect(membersLeftOut(snapshot(["zed"]), "o", C)).toBe("unnamed");
		expect(membersLeftOut(snapshot(["mina", "zed"], true), "o", C)).toBe("page");
		expect(membersLeftOut(snapshot([], true), "o", C)).toBe("page");
		expect(membersLeftOut(snapshot(["zed"], true, []), "o", C)).toBeUndefined();
		expect(membersLeftOut(snapshot(["mina"]), "o", OTHER)).toBeUndefined();
	});

	it("gives no count until the members are read and someone among them can be named", () => {
		const snapshot = (known: typeof directory, more = false) => ({
			directory: known,
			members: new Map([[C, ["mina", "ray"]]]),
			moreMembers: new Set(more ? [C] : []),
		});
		expect(membersShown(snapshot(directory), OTHER)).toBeUndefined();
		// The members came before the people who say their names.
		expect(membersShown(snapshot(new Map()), C)).toBeUndefined();
		expect(membersShown(snapshot(new Map(), true), C)).toBeUndefined();
		expect(membersShown(snapshot(directory), C)).toEqual({ count: 2, more: false });
		// A host's page may list nobody and go on.
		const empty = { directory, members: new Map([[C, []]]) };
		expect(membersShown({ ...empty, moreMembers: new Set([C]) }, C)).toBeUndefined();
		expect(membersShown(empty, C)).toEqual({ count: 0, more: false });
	});
});
