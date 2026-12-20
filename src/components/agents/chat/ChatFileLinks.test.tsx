// @vitest-environment jsdom

import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ChatFileLinks } from "@/components/agents/chat/ChatFileLinks";
import { ChatMarkdown } from "@/components/agents/chat/ChatMarkdown";
import { ChatSystemText } from "@/components/agents/chat/ChatSystemRow";
import { WorkspaceRuntimeProvider } from "@/components/workspace/WorkspaceRuntimeContext";
import { openFileViewer } from "@/lib/files/fileViewerPane";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import { TerminalPresentationRoleStore } from "@/lib/terminal/presentation/terminalPresentationRoleStore";
import { useStore } from "@/store";
import type { Agent, Project } from "@/types";

vi.mock("@/lib/files/fileViewerPane", () => ({ openFileViewer: vi.fn() }));
vi.mock("@/lib/platform/externalOpen", () => ({ openExternalUrl: vi.fn() }));
vi.mock("@/lib/ipc", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc")>()),
	homeDir: vi.fn(async () => "/Users/me"),
}));

const roles = new TerminalPresentationRoleStore();

/** A Chat agent with no terminal binding runs where its project is. */
function agentIn(projectId: string, worktreePath: string) {
	return { id: "agent-1", projectId, worktreePath } as Agent;
}

function transcript(agent: Agent, markdown: string, desktopId?: string) {
	const content = (
		<ChatFileLinks agent={agent}>
			<ChatMarkdown markdown={markdown} />
		</ChatFileLinks>
	);
	return desktopId === undefined ? (
		content
	) : (
		<WorkspaceRuntimeProvider
			desktopId={desktopId}
			active
			presentationRoleStore={roles}
			commitLayout={() => true}
		>
			{content}
		</WorkspaceRuntimeProvider>
	);
}

describe("files an agent links in Chat", () => {
	beforeEach(() => {
		useStore.setState({
			projects: [
				{ id: "here", kind: "local" },
				{ id: "there", kind: "ssh", sshHostId: "host-1" },
			] as Project[],
		});
	});
	afterEach(() => {
		cleanup();
		vi.clearAllMocks();
	});

	it("opens a server agent's file from that server, in the chat's Space", async () => {
		render(
			transcript(
				agentIn("there", "/srv/work"),
				"Here is [the report](/srv/out/report.csv).",
				"space-1",
			),
		);
		fireEvent.click(screen.getByRole("button", { name: "the report" }));
		await waitFor(() =>
			expect(openFileViewer).toHaveBeenCalledExactlyOnceWith("space-1", {
				path: "/srv/out/report.csv",
				source: "ssh",
				hostId: "host-1",
			}),
		);
		expect(openExternalUrl).not.toHaveBeenCalled();
	});

	it("opens a local agent's relative path in its own folder, at the line", async () => {
		render(
			transcript(
				agentIn("here", "/repo/.worktrees/a"),
				"Changed [app.ts](src/app.ts:12) and [main.ts](main.ts:3).",
				"space-1",
			),
		);
		fireEvent.click(screen.getByRole("button", { name: "app.ts" }));
		fireEvent.click(screen.getByRole("button", { name: "main.ts" }));
		await waitFor(() => expect(openFileViewer).toHaveBeenCalledTimes(2));
		expect(openFileViewer).toHaveBeenNthCalledWith(1, "space-1", {
			path: "/repo/.worktrees/a/src/app.ts",
			source: "local",
			reveal: { line: 12 },
		});
		expect(openFileViewer).toHaveBeenNthCalledWith(2, "space-1", {
			path: "/repo/.worktrees/a/main.ts",
			source: "local",
			reveal: { line: 3 },
		});
	});

	it("reads ~/ from this computer's home only for an agent here", async () => {
		const view = render(
			transcript(agentIn("here", "/repo"), "[notes](~/notes.md)", "space-1"),
		);
		fireEvent.click(screen.getByRole("button", { name: "notes" }));
		await waitFor(() =>
			expect(openFileViewer).toHaveBeenLastCalledWith("space-1", {
				path: "/Users/me/notes.md",
				source: "local",
			}),
		);
		view.rerender(
			transcript(agentIn("there", "/srv"), "[notes](~/notes.md)", "space-1"),
		);
		fireEvent.click(screen.getByRole("button", { name: "notes" }));
		await waitFor(() =>
			expect(openFileViewer).toHaveBeenLastCalledWith("space-1", {
				path: "~/notes.md",
				source: "ssh",
				hostId: "host-1",
			}),
		);
	});

	it("shows plain text where the file can't open", () => {
		const link = "[report](/srv/out/report.csv)";
		// No Space to open it in, as in the agent's large window.
		const view = render(transcript(agentIn("there", "/srv"), link));
		expect(screen.queryByRole("button")).toBeNull();
		// No known computer to read it from.
		view.rerender(transcript(agentIn("gone", "/srv"), link, "space-1"));
		expect(screen.queryByRole("button")).toBeNull();
		expect(screen.getByText("report")).toBeTruthy();
	});

	it("links a file on a network share only for an agent that works on it", () => {
		const report = "[report](</%5Cserver/share/report.csv>)";
		const view = render(
			transcript(agentIn("here", "C:\\repo"), report, "space-1"),
		);
		expect(screen.queryByRole("button")).toBeNull();
		view.rerender(
			transcript(agentIn("here", "\\\\server\\share\\repo"), report, "space-1"),
		);
		expect(screen.getByRole("button", { name: "report" })).toBeTruthy();
	});

	it("opens no file another agent's words link: it may be on another computer", () => {
		render(
			<WorkspaceRuntimeProvider
				desktopId="space-1"
				active
				presentationRoleStore={roles}
				commitLayout={() => true}
			>
				<ChatFileLinks agent={agentIn("here", "/repo")}>
					<ChatSystemText markdown="Child: [report](/srv/out/report.csv), [docs](https://example.com/)" />
				</ChatFileLinks>
			</WorkspaceRuntimeProvider>,
		);
		expect(screen.getByText("report")).toBeTruthy();
		expect(screen.getAllByRole("button")).toEqual([
			screen.getByRole("button", { name: "docs" }),
		]);
	});

	it("keeps web links, and makes no link of other schemes", () => {
		render(
			transcript(
				agentIn("here", "/repo"),
				"[docs](https://example.com/a.csv) [run](javascript:alert(1)) [mail](mailto:me@example.com) [share](//server/share/a.csv)",
				"space-1",
			),
		);
		expect(screen.getAllByRole("button")).toHaveLength(1);
		fireEvent.click(screen.getByRole("button", { name: "docs" }));
		expect(openExternalUrl).toHaveBeenCalledExactlyOnceWith(
			"https://example.com/a.csv",
		);
		expect(openFileViewer).not.toHaveBeenCalled();
	});
});
