// @vitest-environment jsdom

import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@/lib/ipc", () => ({
  gitStatus: vi.fn(),
}));
const chat = vi.hoisted(() => ({ window: vi.fn(), focus: vi.fn(), lookup: vi.fn(), inspect: vi.fn(), readQueue: vi.fn(), open: vi.fn() }));
vi.mock("@/lib/workspace/window/mountedPaneWindow", async (original) => ({
	...(await original<typeof import("@/lib/workspace/window/mountedPaneWindow")>()),
	agentDraftWindow: chat.window,
}));
vi.mock("@/lib/workspace/window/bringWindowForward", () => ({ bringWindowForward: chat.focus }));
vi.mock("@tauri-apps/api/webviewWindow", async (original) => ({
	...(await original<typeof import("@tauri-apps/api/webviewWindow")>()),
	WebviewWindow: { getByLabel: chat.lookup },
}));
vi.mock("@/lib/work/openWorkConversation", () => ({ openAgentInWork: chat.open }));
vi.mock("@/lib/ipc/dureAgentRuntime", () => ({
	createDureAgentRuntimeClient: () => chat,
}));
vi.mock("@/lib/ipc/dureAgentConversation", () => ({
	createDureAgentConversationClient: () => chat,
}));
vi.mock("@/lib/agents/resourceLifecycle", () => {
	class AgentRemovalScopeChangedError extends Error {
		constructor(readonly retry: "reprepare" | "same_operation") {
			super("agents.remove.worktreeUsersChanged");
		}
	}
	class AgentRemovalWorktreeUnsupportedError extends Error {
		constructor(readonly preview: unknown) {
			super("agents.remove.impactUnverified");
		}
	}
	return {
		AgentRemovalScopeChangedError,
		AgentRemovalWorktreeUnsupportedError,
	executeAgentRemoval: vi.fn(),
	prepareAgentRemoval: vi.fn(),
	};
});

import { KillAgentDialog } from "@/components/agents/KillAgentDialog";
import {
	agentRemovalRegistrationIdentity,
	sameAgentRemovalTarget,
} from "@/lib/agents/agentRemovalRegistration";
import { CanonicalAgentStopRetainedError } from "@/lib/agents/canonicalAgentStopRuntime";
import {
	AgentRemovalScopeChangedError,
	AgentRemovalWorktreeUnsupportedError,
	executeAgentRemoval,
	type PreparedAgentRemoval,
	prepareAgentRemoval,
} from "@/lib/agents/resourceLifecycle";
import { setLang, t } from "@/lib/i18n";
import { gitStatus } from "@/lib/ipc";
import { useStore } from "@/store";
import type { Agent } from "@/types";

const dedicatedAgent: Agent = {
  id: "agent-1",
  name: "agent-1",
  provider: "codex",
  projectId: "project-1",
  worktreePath: "/repo/.worktrees/agent-1",
  branch: "agent/agent-1",
  sessionId: "session-1",
  sessionKind: "pty",
};

const sharedAgent: Agent = {
  ...dedicatedAgent,
  id: "agent-2",
  name: "claude-review",
  provider: "claude",
  branch: "agent/claude-review",
  sessionId: "session-2",
};

beforeEach(() => {
  vi.mocked(gitStatus).mockResolvedValue({
    isRepo: true,
    branch: "agent/agent-1",
    ahead: 0,
    behind: 0,
    staged: 0,
    unstaged: 0,
    untracked: 0,
  });
	vi.mocked(prepareAgentRemoval).mockImplementation(
		async (_agentId, options): Promise<PreparedAgentRemoval> => ({
			preview: {
				agents: [dedicatedAgent],
				...(options.deleteWorktree
					? {
							worktree: {
								kind: "local" as const,
								repo: "/repo",
								wtPath: dedicatedAgent.worktreePath,
							},
						}
					: {}),
			},
		}),
	);
	vi.mocked(executeAgentRemoval).mockResolvedValue({
		agentIds: [dedicatedAgent.id],
	});
  useStore.setState({
    agents: [dedicatedAgent],
    projects: [
      {
        id: "project-1",
        name: "Project",
        path: "/repo",
        kind: "local",
        isRepo: true,
      },
    ],
  });
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("KillAgentDialog", () => {
	describe("removing a Chat", () => {
		const profile = { schemaVersion: 1, kind: "structured_protocol", backendProfileId: "local", interactionSessionId: "first" } as const;
		const target = { ...dedicatedAgent, interactionProfile: profile };
		const routeAuthority = { profileId: "local" };
		const emptyPage = { interactionSessionId: "first", inputs: [], nextAfter: null };

		beforeEach(() => {
			setLang("en");
			useStore.setState({ agents: [target], chatDrafts: {} });
			chat.inspect.mockResolvedValue({ state: "stable", routeAuthority });
			chat.readQueue.mockResolvedValue(emptyPage);
		});
		afterEach(() => {
			setLang("ko");
			useStore.setState({ chatDrafts: {} });
		});

		it("counts every queue page and the draft, then returns to the selected Chat on Cancel", async () => {
			useStore.getState().updateChatDraft({ ...profile, agentId: target.id }, () => ({ text: "Private", attachments: [] }));
			chat.readQueue.mockResolvedValueOnce({
				...emptyPage, inputs: Array.from({ length: 64 }, (_, i) => ({ sequence: i + 8 })), nextAfter: 71,
			}).mockResolvedValueOnce({ ...emptyPage, inputs: [{ sequence: 72 }] });
			const close = vi.fn();
			render(<KillAgentDialog agent={target} onClose={close} />);
			expect(screen.getByRole("button", { name: "Remove" }).hasAttribute("disabled")).toBe(true);
			await screen.findByText("You’ll lose 65 unsent messages and your draft. Copy anything you need first.");
			expect(chat.readQueue).toHaveBeenLastCalledWith({
				schemaVersion: 1, interactionSessionId: "first", afterSequence: 71,
			}, routeAuthority);
			fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
			expect(close).toHaveBeenCalledOnce();
			expect(chat.open).toHaveBeenCalledExactlyOnceWith(target);
			expect(prepareAgentRemoval).not.toHaveBeenCalled();
			expect(Object.values(useStore.getState().chatDrafts[target.id])[0].text).toBe("Private");
		});

		it("does not open a replacement Chat on Cancel", async () => {
			chat.readQueue.mockResolvedValue({ ...emptyPage, inputs: [{ sequence: 1 }] });
			render(<KillAgentDialog agent={target} onClose={vi.fn()} />);
			await screen.findByText(/1 unsent message/);
			useStore.setState({ agents: [{ ...target, sessionId: "replacement" }] });
			fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
			expect(chat.open).not.toHaveBeenCalled();
		});

		it("checks for new unsent work before retrying a failed stop", async () => {
			vi.mocked(executeAgentRemoval).mockRejectedValueOnce(new Error("Stop failed"));
			render(<KillAgentDialog agent={target} onClose={vi.fn()} />);
			await screen.findByRole("switch");
			const press = () => fireEvent.click(screen.getByRole("button", { name: "Remove" }));
			press();
			await screen.findByText("Stop failed");
			chat.readQueue.mockResolvedValue({ ...emptyPage, inputs: [{ sequence: 1 }] });
			press();
			await screen.findByText(/1 unsent message/);
			expect(executeAgentRemoval).toHaveBeenCalledOnce();
			await waitFor(() => expect(screen.getByRole("button", { name: "Remove" }).hasAttribute("disabled")).toBe(false));
			press();
			await waitFor(() => expect(executeAgentRemoval).toHaveBeenCalledTimes(2));
			expect(prepareAgentRemoval).toHaveBeenCalledOnce();
		});

		it("returns to the window holding the Work draft on Cancel", async () => {
			vi.stubGlobal("isTauri", true);
			try {
				const owner = { label: "win-100-2" };
				chat.window.mockResolvedValueOnce(owner.label);
				chat.lookup.mockResolvedValueOnce(owner);
				useStore.setState({ agents: [dedicatedAgent] });
				render(<KillAgentDialog agent={dedicatedAgent} onClose={vi.fn()} />);
				await screen.findByText(/lose your draft/);
				fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
				await waitFor(() => expect(chat.focus).toHaveBeenCalledWith(owner));
				expect(chat.open).not.toHaveBeenCalled();
			} finally {
				vi.unstubAllGlobals();
			}
		});

		it("warns for a Work draft on a terminal Agent without querying a Chat queue", async () => {
			useStore.setState({ agents: [dedicatedAgent] });
			useStore.getState().updateChatDraft({ ...profile, agentId: dedicatedAgent.id }, () => ({ text: "Private", attachments: [] }));
			render(<KillAgentDialog agent={dedicatedAgent} onClose={vi.fn()} />);
			await screen.findByText("You’ll lose your draft. Copy anything you need first.");
			expect(chat.readQueue).not.toHaveBeenCalled();
		});

		it("asks again when a message arrived while the confirmation was open", async () => {
			render(<KillAgentDialog agent={target} onClose={vi.fn()} />);
			await screen.findByRole("switch");
			chat.readQueue.mockResolvedValue({ ...emptyPage, inputs: [{ sequence: 1 }] });
			fireEvent.click(screen.getByRole("button", { name: "Remove" }));
			await screen.findByText(/1 unsent message/);
			expect(executeAgentRemoval).not.toHaveBeenCalled();
			fireEvent.click(screen.getByRole("button", { name: "Remove" }));
			await waitFor(() => expect(executeAgentRemoval).toHaveBeenCalledOnce());
		});

		it.each([true, false])("keeps a waiting Chat’s folder when its holder is known or still being identified (known: %s)", async (known) => {
			useStore.setState({ agents: [target, sharedAgent] });
			chat.inspect.mockResolvedValue({ state: "transitioning", stage: "source_stopped", targetInteractionProfile: "structured_protocol", ...(known && { conversationHolderSessionId: sharedAgent.sessionId }), routeAuthority });
			chat.readQueue.mockResolvedValue({ ...emptyPage, inputs: [{ sequence: 1 }] });
			render(<KillAgentDialog agent={target} onClose={vi.fn()} />);
			await screen.findByText("You’ll lose 1 unsent message. Copy anything you need first.");
			expect(screen.queryByRole("switch")).toBeNull();
			fireEvent.click(screen.getByRole("button", { name: "Remove" }));
			await waitFor(() => expect(prepareAgentRemoval).toHaveBeenCalledWith(target.id, {
				deleteWorktree: false, expectedIdentity: agentRemovalRegistrationIdentity(target),
			}));
		});

		it("warns of unknown input when a backend cannot read the queue", async () => {
			chat.readQueue.mockRejectedValue(new Error("unsupported"));
			render(<KillAgentDialog agent={target} onClose={vi.fn()} />);
			await screen.findByText("You’ll lose any unsent messages. Copy anything you need first.");
		});

		it("warns about just the draft when the queue is empty", async () => {
			useStore.getState().updateChatDraft({ ...profile, agentId: target.id }, () => ({ text: "Private", attachments: [] }));
			render(<KillAgentDialog agent={target} onClose={vi.fn()} />);
			await screen.findByText("You’ll lose your draft. Copy anything you need first.");
		});

		it("stays quiet for an empty Chat, even with a draft in another Chat", async () => {
			useStore.getState().updateChatDraft({ ...profile, agentId: sharedAgent.id }, () => ({ text: "Other", attachments: [] }));
			render(<KillAgentDialog agent={target} onClose={vi.fn()} />);
			await screen.findByRole("switch");
			expect(chat.readQueue).toHaveBeenCalledOnce();
			expect(screen.queryByText(/You’ll lose/)).toBeNull();
		});
	});
    it("says the No-project folder stays and shows its path without offering disk deletion", () => {
        const path = "/Users/person/Dure/Agents/release-notes-1a2b3c4d";
        const agent = { ...dedicatedAgent, branch: "", projectId: "", worktreePath: path };
        render(<KillAgentDialog agent={agent} onClose={vi.fn()} />);
        expect(screen.getByText(t("agents.remove.keptFolder", { path }))).toBeTruthy();
        expect(screen.queryByRole("switch")).toBeNull();
    });
	it("finishes agent removal without a disk step when the worktree is already absent", async () => {
		vi.mocked(prepareAgentRemoval).mockResolvedValueOnce({ preview: {
			agents: [dedicatedAgent],
			worktree: { kind: "local", repo: "/repo", wtPath: dedicatedAgent.worktreePath },
			worktreeAlreadyAbsent: true,
		} });
		render(<KillAgentDialog agent={dedicatedAgent} onClose={vi.fn()} />);
		fireEvent.click(screen.getByRole("switch"));
		fireEvent.click(screen.getByRole("button", { name: "제거" }));
		await waitFor(() => expect(screen.getByText("1/1 · 완료")).toBeTruthy());
		expect(screen.getByText("워크트리가 이미 없습니다. 선택한 에이전트와 세션만 제거합니다.")).toBeTruthy();
		expect(executeAgentRemoval).toHaveBeenCalledOnce();
	});
	it("refreshes a replaced target before retrying its deletion", async () => {
		const replacement = {
			...dedicatedAgent,
			name: "replacement",
			sessionId: "replacement-session",
			worktreePath: "/repo/.worktrees/replacement",
		};
		vi.mocked(prepareAgentRemoval).mockImplementation(async (_id, options) => {
			if (!options.expectedIdentity || !sameAgentRemovalTarget(replacement, options.expectedIdentity)) {
				throw new AgentRemovalScopeChangedError("reprepare");
			}
			return { preview: { agents: [replacement], worktree: {
				kind: "local", repo: "/repo", wtPath: replacement.worktreePath,
			} } };
		});
		render(<KillAgentDialog agent={dedicatedAgent} onClose={vi.fn()} />);
		fireEvent.click(screen.getByRole("switch"));
		useStore.setState({ agents: [replacement] });
		fireEvent.click(screen.getByRole("button", { name: "제거" }));
		await waitFor(() => expect(screen.getByText(replacement.worktreePath)).toBeTruthy());
		expect(executeAgentRemoval).not.toHaveBeenCalled();
		fireEvent.click(screen.getByRole("button", { name: "제거" }));
		await waitFor(() => expect(executeAgentRemoval).toHaveBeenCalledOnce());
		expect(prepareAgentRemoval).toHaveBeenLastCalledWith(replacement.id, {
			deleteWorktree: true, expectedIdentity: agentRemovalRegistrationIdentity(replacement),
		});
	});
	it.each(["source_retained", "superseded", "authorized"] as const)(
		"retries %s with a fresh plan only for a definitive refusal",
		async (status) => {
			const canonical = {
				...dedicatedAgent,
				canonicalSpawn: {
					schemaVersion: 1 as const,
					backendProfileId: "local",
					operationId: "spawn-1",
				},
			};
			useStore.setState({ agents: [canonical] });
			vi.mocked(executeAgentRemoval).mockRejectedValueOnce(
				new CanonicalAgentStopRetainedError({
					schemaVersion: 1,
					operationId: "stop-1",
					spawnOperationId: "spawn-1",
					agentId: canonical.id,
					planToken: `sha256:${"a".repeat(64)}`,
					journalRevision: 3,
					workspaceDisposition: "preserve",
					status,
				}),
			);
			render(<KillAgentDialog agent={canonical} onClose={vi.fn()} />);
			fireEvent.click(screen.getByRole("button", { name: "제거" }));
			await waitFor(() =>
				expect(
					screen.getByRole("button", { name: "제거" }).hasAttribute("disabled"),
				).toBe(false),
			);
			expect(executeAgentRemoval).toHaveBeenCalledOnce();
			expect(prepareAgentRemoval).toHaveBeenCalledOnce();

			fireEvent.click(screen.getByRole("button", { name: "제거" }));
			await waitFor(() => expect(executeAgentRemoval).toHaveBeenCalledTimes(2));
			expect(prepareAgentRemoval).toHaveBeenCalledTimes(
				status === "authorized" ? 1 : 2,
			);
			expect(prepareAgentRemoval).toHaveBeenLastCalledWith(canonical.id, {
				deleteWorktree: false,
				expectedIdentity: agentRemovalRegistrationIdentity(canonical),
			});
			const attempts = vi.mocked(executeAgentRemoval).mock.calls;
			expect(attempts[0]?.[0] === attempts[1]?.[0]).toBe(
				status === "authorized",
			);
		},
	);

  it("lets a pane removal include its dedicated worktree", async () => {
    render(<KillAgentDialog agent={dedicatedAgent} onClose={vi.fn()} />);

    const worktreeSwitch = screen.getByRole("switch", {
      name: /전용 워크트리도 디스크에서 삭제/,
    });
    expect(worktreeSwitch.getAttribute("data-state")).toBe("unchecked");
    expect(screen.getByText(dedicatedAgent.worktreePath)).toBeTruthy();

    fireEvent.click(worktreeSwitch);
    fireEvent.click(screen.getByRole("button", { name: "제거" }));

    await waitFor(() =>
			expect(prepareAgentRemoval).toHaveBeenCalledWith(dedicatedAgent.id, {
        deleteWorktree: true,
				expectedIdentity: agentRemovalRegistrationIdentity(dedicatedAgent),
      }),
    );
		expect(executeAgentRemoval).toHaveBeenCalledWith(
			expect.objectContaining({ preview: expect.any(Object) }),
			{ onProgress: expect.any(Function) },
		);
  });

  it("does not offer worktree deletion for an agent using the project root", async () => {
    const rootAgent = {
      ...dedicatedAgent,
      branch: "",
      worktreePath: "/repo",
    };
    render(<KillAgentDialog agent={rootAgent} onClose={vi.fn()} />);

    expect(screen.queryByRole("switch")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "제거" }));

    await waitFor(() =>
			expect(prepareAgentRemoval).toHaveBeenCalledWith(rootAgent.id, {
        deleteWorktree: false,
				expectedIdentity: agentRemovalRegistrationIdentity(rootAgent),
      }),
    );
  });

	it("does not expose worktree deletion for a canonical Agent", async () => {
		const canonical = {
			...dedicatedAgent,
			canonicalSpawn: {
				schemaVersion: 1 as const,
				backendProfileId: "local",
				operationId: "spawn-canonical",
			},
		};
		render(<KillAgentDialog agent={canonical} onClose={vi.fn()} />);

		expect(screen.queryByRole("switch")).toBeNull();
		fireEvent.click(screen.getByRole("button", { name: "제거" }));

		await waitFor(() =>
			expect(prepareAgentRemoval).toHaveBeenCalledWith(canonical.id, {
				deleteWorktree: false,
				expectedIdentity: agentRemovalRegistrationIdentity(canonical),
			}),
		);
	});

	it("shows only the selected Agent until Host preparation resolves aliases", () => {
    useStore.setState({ agents: [dedicatedAgent, sharedAgent] });
    render(<KillAgentDialog agent={dedicatedAgent} onClose={vi.fn()} />);

    fireEvent.click(
      screen.getByRole("switch", {
        name: /전용 워크트리도 디스크에서 삭제/,
      }),
    );

    expect(
			screen.getByText("이 워크트리와 아래 에이전트 1개를 함께 제거합니다."),
    ).toBeTruthy();
    expect(screen.getAllByText("agent-1").length).toBeGreaterThan(0);
		expect(screen.queryByText("claude-review")).toBeNull();
	});

	it("shows a changed prepared scope before requiring confirmation again", async () => {
		const expandedOperation: PreparedAgentRemoval = {
			preview: {
				agents: [sharedAgent, dedicatedAgent],
				worktree: {
					kind: "local",
					repo: "/repo",
					wtPath: dedicatedAgent.worktreePath,
				},
			},
		};
		vi.mocked(prepareAgentRemoval).mockResolvedValueOnce(expandedOperation);
		render(<KillAgentDialog agent={dedicatedAgent} onClose={vi.fn()} />);

		fireEvent.click(
			screen.getByRole("switch", {
				name: /전용 워크트리도 디스크에서 삭제/,
			}),
		);
		fireEvent.click(screen.getByRole("button", { name: "제거" }));

		await waitFor(() =>
			expect(
				screen.getByText(
					"삭제 대상 정보가 바뀌었습니다. 갱신된 대상을 확인하고 제거를 다시 눌러 주세요.",
				),
			).toBeTruthy(),
		);
    expect(screen.getByText("claude-review")).toBeTruthy();
		expect(executeAgentRemoval).not.toHaveBeenCalled();

		fireEvent.click(screen.getByRole("button", { name: "제거" }));
		await waitFor(() =>
			expect(executeAgentRemoval).toHaveBeenCalledWith(expandedOperation, {
				onProgress: expect.any(Function),
			}),
		);
		expect(prepareAgentRemoval).toHaveBeenCalledOnce();
  });

	it("shows canonical co-users while refusing raw worktree deletion", async () => {
		const canonical = {
			...sharedAgent,
			canonicalSpawn: {
				schemaVersion: 1 as const,
				backendProfileId: "local",
				operationId: "spawn-canonical",
			},
		};
		const preview = {
			agents: [canonical, dedicatedAgent],
			worktree: {
				kind: "local" as const,
				repo: "/repo",
				wtPath: dedicatedAgent.worktreePath,
			},
		};
		vi.mocked(prepareAgentRemoval).mockRejectedValue(
			new AgentRemovalWorktreeUnsupportedError(preview),
		);
		render(<KillAgentDialog agent={dedicatedAgent} onClose={vi.fn()} />);

		fireEvent.click(screen.getByRole("switch"));
		fireEvent.click(screen.getByRole("button", { name: "제거" }));

		await waitFor(() => expect(screen.getByText("claude-review")).toBeTruthy());
		expect(executeAgentRemoval).not.toHaveBeenCalled();
	});

	it("delegates ambiguous Agent paths to canonical Host preparation", async () => {
    useStore.setState({
			agents: [
				dedicatedAgent,
				{ ...sharedAgent, projectId: "missing-project" },
			],
    });
    render(<KillAgentDialog agent={dedicatedAgent} onClose={vi.fn()} />);

    const worktreeSwitch = screen.getByRole("switch", {
      name: /전용 워크트리도 디스크에서 삭제/,
    });
		expect(worktreeSwitch.hasAttribute("disabled")).toBe(false);

		fireEvent.click(worktreeSwitch);
    fireEvent.click(screen.getByRole("button", { name: "제거" }));
    await waitFor(() =>
			expect(prepareAgentRemoval).toHaveBeenCalledWith(dedicatedAgent.id, {
				deleteWorktree: true,
				expectedIdentity: agentRemovalRegistrationIdentity(dedicatedAgent),
			}),
		);
	});

	it("keeps the rendered Agent identity when a no-worktree removal is prepared", async () => {
		const rootAgent = {
			...dedicatedAgent,
			branch: "",
			worktreePath: "/repo",
		};
		vi.mocked(prepareAgentRemoval).mockRejectedValueOnce(
			new Error("agents.remove.worktreeUsersChanged"),
		);
		render(<KillAgentDialog agent={rootAgent} onClose={vi.fn()} />);
		useStore.setState({
			agents: [{ ...rootAgent, sessionId: "replacement-session" }],
		});

		fireEvent.click(screen.getByRole("button", { name: "제거" }));

		await waitFor(() =>
			expect(prepareAgentRemoval).toHaveBeenCalledWith(rootAgent.id, {
        deleteWorktree: false,
				expectedIdentity: agentRemovalRegistrationIdentity(rootAgent),
      }),
    );
		expect(executeAgentRemoval).not.toHaveBeenCalled();
  });

  it("keeps progress visible after the target registration disappears", async () => {
    const onClose = vi.fn();
    let finishWorktree: (() => void) | undefined;
    const worktreePending = new Promise<void>((resolve) => {
      finishWorktree = resolve;
    });
		vi.mocked(executeAgentRemoval).mockImplementation(
			async (_operation, options) => {
      options?.onProgress?.({
        kind: "agent",
        agentId: dedicatedAgent.id,
        status: "started",
      });
      useStore.setState({ agents: [] });
      options?.onProgress?.({
        kind: "worktree",
        path: dedicatedAgent.worktreePath,
        status: "started",
      });
      await worktreePending;
      options?.onProgress?.({
        kind: "worktree",
        path: dedicatedAgent.worktreePath,
        status: "completed",
      });
				options?.onProgress?.({
					kind: "agent",
					agentId: dedicatedAgent.id,
					status: "completed",
    });
				return { agentIds: [dedicatedAgent.id] };
			},
		);

    render(<KillAgentDialog agent={dedicatedAgent} onClose={onClose} />);
    fireEvent.click(
      screen.getByRole("switch", {
        name: /전용 워크트리도 디스크에서 삭제/,
      }),
    );
    fireEvent.click(screen.getByRole("button", { name: "제거" }));

		await waitFor(() =>
			expect(screen.getByText("0/2 · 제거 중…")).toBeTruthy(),
		);
		expect(screen.queryByRole("button", { name: "Close" })).toBeNull();
		fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.getAllByText("agent-1").length).toBeGreaterThan(0);
    expect(onClose).not.toHaveBeenCalled();

    finishWorktree?.();

    await waitFor(() => expect(screen.getByText("2/2 · 완료")).toBeTruthy());
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText("닫기", { selector: "button" }));
    expect(onClose).toHaveBeenCalledOnce();
  });

	it("reports the Agent removed when optional worktree cleanup fails", async () => {
		vi.mocked(executeAgentRemoval).mockImplementation(
			async (_operation, options) => {
				options?.onProgress?.({
					kind: "agent",
					agentId: dedicatedAgent.id,
					status: "started",
				});
				options?.onProgress?.({
					kind: "worktree",
					path: dedicatedAgent.worktreePath,
					status: "started",
				});
				options?.onProgress?.({
					kind: "agent",
					agentId: dedicatedAgent.id,
					status: "completed",
				});
				throw new Error("dirty checkout was preserved");
			},
		);
		render(<KillAgentDialog agent={dedicatedAgent} onClose={vi.fn()} />);
		fireEvent.click(
			screen.getByRole("switch", {
				name: /전용 워크트리도 디스크에서 삭제/,
			}),
		);
		fireEvent.click(screen.getByRole("button", { name: "제거" }));

		await waitFor(() =>
			expect(screen.getByText("dirty checkout was preserved")).toBeTruthy(),
		);
		expect(screen.getByText("1/2 · 실패")).toBeTruthy();
		expect(screen.getByText("완료")).toBeTruthy();
		expect(screen.getByText("실패")).toBeTruthy();
	});

	it("retries finalization with the same prepared operation after registration loss", async () => {
    const onClose = vi.fn();
		let attempt = 0;
		vi.mocked(executeAgentRemoval).mockImplementation(
			async (_operation, options) => {
				attempt += 1;
				if (attempt === 1) {
      options?.onProgress?.({
        kind: "agent",
        agentId: dedicatedAgent.id,
        status: "started",
      });
      options?.onProgress?.({
						kind: "worktree",
						path: dedicatedAgent.worktreePath,
						status: "started",
      });
      options?.onProgress?.({
        kind: "worktree",
        path: dedicatedAgent.worktreePath,
						status: "completed",
      });
					useStore.setState({ agents: [] });
					throw new Error("finalization failed");
				}
				options?.onProgress?.({
					kind: "agent",
					agentId: dedicatedAgent.id,
					status: "completed",
    });
				return { agentIds: [dedicatedAgent.id] };
			},
		);

    render(<KillAgentDialog agent={dedicatedAgent} onClose={onClose} />);
    fireEvent.click(
      screen.getByRole("switch", {
        name: /전용 워크트리도 디스크에서 삭제/,
      }),
    );
    fireEvent.click(screen.getByRole("button", { name: "제거" }));

		await waitFor(() =>
			expect(screen.getByText("finalization failed")).toBeTruthy(),
		);
    expect(screen.getByText("실패")).toBeTruthy();
		const retry = screen.getByRole("button", { name: "제거" });
		expect(
			screen
				.getByRole("switch", {
					name: /전용 워크트리도 디스크에서 삭제/,
				})
				.hasAttribute("disabled"),
		).toBe(true);
    expect(onClose).not.toHaveBeenCalled();

		fireEvent.click(retry);
		await waitFor(() => expect(screen.getByText("2/2 · 완료")).toBeTruthy());
		expect(prepareAgentRemoval).toHaveBeenCalledOnce();
		expect(executeAgentRemoval).toHaveBeenCalledTimes(2);
		expect(vi.mocked(executeAgentRemoval).mock.calls[0]?.[0]).toBe(
			vi.mocked(executeAgentRemoval).mock.calls[1]?.[0],
		);
    fireEvent.click(screen.getByText("닫기", { selector: "button" }));
    expect(onClose).toHaveBeenCalledOnce();
  });

	it("reprepares a stale operation when no destructive step began", async () => {
		vi.mocked(executeAgentRemoval)
			.mockRejectedValueOnce(new AgentRemovalScopeChangedError("reprepare"))
			.mockResolvedValueOnce({ agentIds: [dedicatedAgent.id] });
		render(<KillAgentDialog agent={dedicatedAgent} onClose={vi.fn()} />);
		fireEvent.click(
			screen.getByRole("switch", {
				name: /전용 워크트리도 디스크에서 삭제/,
			}),
		);

		fireEvent.click(screen.getByRole("button", { name: "제거" }));
		await waitFor(() =>
			expect(
				screen.getByText(
					"워크트리를 사용하는 에이전트가 변경되어 디스크 삭제를 중단했습니다.",
				),
			).toBeTruthy(),
		);

		fireEvent.click(screen.getByRole("button", { name: "제거" }));
		await waitFor(() => expect(executeAgentRemoval).toHaveBeenCalledTimes(2));
		expect(prepareAgentRemoval).toHaveBeenCalledTimes(2);
	});
});
