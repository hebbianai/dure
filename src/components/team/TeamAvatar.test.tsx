// @vitest-environment jsdom

import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { TeamAvatar } from "@/components/team/TeamAvatar";
import type { TeamPrincipal } from "@/lib/team/teamModel";

const agent: TeamPrincipal = {
	kind: "agent",
	id: "p-a",
	name: "a",
	handle: "a",
	owner: "me",
	provider: "claude",
	state: "working",
};

afterEach(cleanup);

describe("TeamAvatar", () => {
	it("draws an agent's live state on its corner, and none where it says who wrote a message", () => {
		const listed = render(<TeamAvatar principal={agent} size={16} />);
		expect(listed.container.querySelector("[data-agent-tone]")).not.toBeNull();
		listed.unmount();

		const author = render(<TeamAvatar principal={agent} size={24} live={false} />);
		expect(author.container.querySelector("svg")).not.toBeNull();
		expect(author.container.querySelector("[data-agent-tone]")).toBeNull();
	});
});
