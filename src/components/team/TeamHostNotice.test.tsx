// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TeamHostNotice } from "@/components/team/TeamHostNotice";
import { t } from "@/lib/i18n";
import { useRestoreNoticeMemory } from "@/lib/team/restoreNoticeStore";
import type { TeamChannelsSnapshot, TeamRestored } from "@/lib/team/teamModel";

type Organization = TeamChannelsSnapshot["organizations"][number];

const bo = { principal: "prn-bo", handle: "bo", name: "Bo" };
const cy = { principal: "prn-cy", handle: "cy" };
const leftBo: TeamRestored = { lost: [{ kind: "leave", person: bo }] };

const organization = (extra: Partial<Organization>): Organization => ({
	id: "o",
	name: "Studio",
	granted: [],
	membershipConflict: true,
	...extra,
});

// The Channels view it heads: only what the notice asks of it.
const source = {
	snapshot: {},
	actions: { signAgain: vi.fn(async () => ({ taken: true as const, signed: 0 })) },
} as unknown as Parameters<typeof TeamChannelsProvider>[0]["source"];
const InChannels = ({ children }: { children: ReactNode }) => (
	<TeamChannelsProvider source={source}>{children}</TeamChannelsProvider>
);

const shows = (extra: Partial<Organization>) =>
	render(<TeamHostNotice organization={organization(extra)} />, { wrapper: InChannels });
const gotIt = () => screen.getByRole("button", { name: t("team.restore.gotIt") });
const text = () => document.body.textContent ?? "";

beforeEach(() => useRestoreNoticeMemory.setState({ putAway: {}, endSeen: {} }));
afterEach(cleanup);

describe("TeamHostNotice of a host restored from an earlier copy", () => {
	it("takes the place of the line that the host shows other members", () => {
		shows({ restored: leftBo });
		expect(text()).toContain(t("team.restore.heading"));
		expect(text()).not.toContain(t("team.host.members"));
	});

	it("is put away on this device for these very changes, and comes back with a new one", () => {
		const { rerender } = shows({ restored: leftBo });
		fireEvent.click(gotIt());
		expect(text()).toBe("");
		// Told again, as after a start: it stays away.
		rerender(<TeamHostNotice organization={organization({ restored: { lost: [...leftBo.lost] } })} />);
		expect(text()).toBe("");
		// A change it did not tell of before brings it back, with that change
		// alone.
		rerender(
			<TeamHostNotice
				organization={organization({ restored: { lost: [...leftBo.lost, { kind: "leave", person: cy }] } })}
			/>,
		);
		expect(text()).toContain(t("team.restore.heading"));
		fireEvent.click(screen.getByRole("button", { name: t("team.restore.changes.one") }));
		expect(screen.getAllByRole("listitem").map((row) => row.textContent)).toEqual([
			t("team.restore.leave", { person: "@cy" }),
		]);
	});

	it("tells the same change again once an answer no longer told it, as when the host is restored once more", () => {
		const { rerender } = shows({ restored: leftBo });
		fireEvent.click(gotIt());
		expect(text()).toBe("");
		// An answer with nothing to tell; then the same change is lost again.
		useRestoreNoticeMemory.getState().told("o", []);
		rerender(<TeamHostNotice organization={organization({ restored: { lost: [...leftBo.lost] } })} />);
		expect(text()).toContain(t("team.restore.heading"));
	});

	it("says once, quietly, that the host has the changes again, until it is put away", () => {
		const { rerender } = shows({ restoreEnded: true, membershipConflict: undefined });
		expect(text()).toContain(t("team.restore.caughtUp"));
		fireEvent.click(gotIt());
		expect(text()).toBe("");
		// Another restore, and its end, are told again.
		useRestoreNoticeMemory.getState().told("o", ["leave:prn-bo"]);
		rerender(<TeamHostNotice organization={organization({ restored: leftBo })} />);
		useRestoreNoticeMemory.getState().told("o", []);
		rerender(<TeamHostNotice organization={organization({ restoreEnded: true, membershipConflict: undefined })} />);
		expect(text()).toContain(t("team.restore.caughtUp"));
	});
});
