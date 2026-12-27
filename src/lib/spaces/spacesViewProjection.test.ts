import { expect, it } from "vitest";
import { spacesRowFacets } from "./spacesViewProjection";

it("preserves unknown and host-specific locations in the phone projection", () => {
	expect(spacesRowFacets({})).toMatchObject({
		status: "unknown",
		environment: "unknown",
		location: { value: "unknown" },
	});
	const row = {
		kind: "term" as const,
		cwd: "/repo",
		provider: "claude",
		branch: "main",
	};
	const ssh = spacesRowFacets({ ...row, hostId: "remote", hostLabel: "Host" });
	expect(ssh).toMatchObject({
		environment: "ssh",
		source: "provider:claude",
		branch: "main",
		location: { label: "Host · /repo" },
	});
	expect(ssh.location.value).not.toBe(spacesRowFacets(row).location.value);
});
