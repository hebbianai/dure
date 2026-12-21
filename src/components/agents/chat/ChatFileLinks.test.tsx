// @vitest-environment jsdom

import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ChatMessageFiles } from "@/components/agents/chat/ChatAttachments";
import { ChatFileLinks } from "@/components/agents/chat/ChatFileLinks";
import { ChatMarkdown } from "@/components/agents/chat/ChatMarkdown";
import { ChatSystemText } from "@/components/agents/chat/ChatSystemRow";
import { WorkspaceRuntimeProvider } from "@/components/workspace/WorkspaceRuntimeContext";
import { openFileViewer } from "@/lib/files/fileViewerPane";
import { presentLocalFile } from "@/lib/files/localFilePresentation";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import { TerminalPresentationRoleStore } from "@/lib/terminal/presentation/terminalPresentationRoleStore";
import { useStore } from "@/store";
import type { Agent, Project } from "@/types";

vi.mock("@/lib/files/fileViewerPane", () => ({ openFileViewer: vi.fn() }));
vi.mock("@/lib/files/localFilePresentation", () => ({
	presentLocalFile: vi.fn(async () => ({})),
}));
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

function transcript(agent: Agent, markdown: string | ReactNode, desktopId?: string) {
	const content = (
		<ChatFileLinks agent={agent}>
			{typeof markdown === "string" ? <ChatMarkdown markdown={markdown} /> : markdown}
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

	it("opens a path the agent writes in its words or in backticks", async () => {
		render(
			transcript(
				agentIn("here", "/repo"),
				"The whole review is in /home/me/briefs/review.md, the fix in `src/app.ts:12`.",
				"space-1",
			),
		);
		fireEvent.click(
			screen.getByRole("button", { name: "/home/me/briefs/review.md" }),
		);
		fireEvent.click(screen.getByRole("button", { name: "src/app.ts:12" }));
		await waitFor(() => expect(openFileViewer).toHaveBeenCalledTimes(2));
		expect(openFileViewer).toHaveBeenNthCalledWith(1, "space-1", {
			path: "/home/me/briefs/review.md",
			source: "local",
		});
		expect(openFileViewer).toHaveBeenNthCalledWith(2, "space-1", {
			path: "/repo/src/app.ts",
			source: "local",
			reveal: { line: 12 },
		});
		// The path stays words a person can select and copy.
		expect(screen.getByText("/home/me/briefs/review.md").tagName).toBe("SPAN");
	});

	it("keeps names in the words, code blocks and paths that place nothing as text", () => {
		render(
			transcript(
				{ id: "agent-1", projectId: "here" } as Agent,
				"Built with Node.js, e.g. in src/app.ts.\n\n```\ncat /home/me/a.md\n```",
				"space-1",
			),
		);
		// A relative path with no folder of the agent's to read it from. The
		// one button is the code block's own copy button.
		expect(document.querySelectorAll("button[aria-labelledby]")).toHaveLength(
			0,
		);
		expect(screen.getAllByRole("button")).toHaveLength(1);
		expect(screen.getByText(/cat \/home\/me\/a\.md/)).toBeTruthy();
	});

	it("opens a file of this computer in the file window where there is no Space, as in Work", async () => {
		const agent = {
			...agentIn("here", "/repo"),
			sessionId: "session-1",
		} as Agent;
		render(
			transcript(agent, "Done: `docs/report.md:12` and [notes](~/notes.md)."),
		);
		// At its line, as in a Space.
		fireEvent.click(screen.getByRole("button", { name: "docs/report.md:12" }));
		fireEvent.click(screen.getByRole("button", { name: "notes" }));
		await waitFor(() => expect(presentLocalFile).toHaveBeenCalledTimes(2));
		expect(presentLocalFile).toHaveBeenNthCalledWith(
			1,
			"/repo/docs/report.md",
			"session-1",
			{ reveal: { line: 12 } },
		);
		expect(presentLocalFile).toHaveBeenNthCalledWith(
			2,
			"/Users/me/notes.md",
			"session-1",
			{ reveal: undefined },
		);
		expect(openFileViewer).not.toHaveBeenCalled();
	});

	it("opens a file the person sent from its name, where the paths open", async () => {
		// A name may end as a line would: it is still the whole name.
		const kept = "/Users/me/.dure/chat-attachments/a1/standup 50%#2 10:30";
		const sent = (
			<ChatMessageFiles align="start" files={[{ fileName: "standup 50%#2 10:30", path: kept }]} />
		);
		const agent = { ...agentIn("here", "/repo"), sessionId: "session-1" } as Agent;
		const view = render(transcript(agent, sent));
		fireEvent.click(screen.getByRole("button", { name: "standup 50%#2 10:30" }));
		await waitFor(() =>
			expect(presentLocalFile).toHaveBeenCalledExactlyOnceWith(kept, "session-1", { reveal: undefined }),
		);
		view.rerender(transcript(agent, sent, "space-1"));
		fireEvent.click(screen.getByRole("button", { name: "standup 50%#2 10:30" }));
		await waitFor(() =>
			expect(openFileViewer).toHaveBeenCalledExactlyOnceWith("space-1", {
				path: kept,
				source: "local",
			}),
		);
		// The file window reads only this computer's files: the name opens
		// nothing, and the file is still there to save (#3114).
		view.rerender(transcript(agentIn("there", "/srv"), sent));
		expect(screen.queryByRole("button", { name: "standup 50%#2 10:30" })).toBeNull();
		expect(screen.getByText("standup 50%#2 10:30")).toBeTruthy();
	});

	it("shows plain text where the file can't open", () => {
		const link = "[report](/srv/out/report.csv) and /srv/out/log.txt";
		// No Space to open it in, and the file window reads only this
		// computer's files.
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
