import { beforeEach, describe, expect, it } from "vitest";
import type { RemoteGitStatus, SourceControlAction } from "./gitStatusBridge";
import { type HubGitStatusReply, answerHubGitStatus } from "@/lib/hub/gitStatusBridge";
import type { AgentDiffStat } from "@/lib/ipc/diffReview";
import { setLang } from "@/lib/i18n";
import type { GitStatus } from "@/types";

function stat(partial: Partial<AgentDiffStat> = {}): AgentDiffStat {
	return { baseRef: "main", mergeBase: "abc123", files: [], ...partial };
}

function repo(partial: Partial<GitStatus> = {}): GitStatus {
	return {
		isRepo: true,
		branch: "fix/payment-retry",
		ahead: 2,
		behind: 0,
		staged: 0,
		unstaged: 0,
		untracked: 0,
		...partial,
	};
}

function collect() {
	const sent: { requestId: string; reply: HubGitStatusReply }[] = [];
	const written: { worktreePath: string; action: SourceControlAction }[] = [];
	return {
		sent,
		written,
		report: async (requestId: string, reply: HubGitStatusReply) => {
			sent.push({ requestId, reply });
		},
		write: async (worktreePath: string, action: SourceControlAction) => {
			written.push({ worktreePath, action });
		},
	};
}

beforeEach(() => setLang("en"));

/** 상자가 답한 모양 하나. 시험은 관심 있는 자리만 말한다. */
function boxAnswer(partial: Partial<RemoteGitStatus> = {}): RemoteGitStatus {
	return {
		kind: "read",
		reason: null,
		branch: "fix/payment-retry",
		ahead: null,
		behind: null,
		baseRef: null,
		files: [],
		filesRead: false,
		...partial,
	};
}

describe("a session on a box this window reaches", () => {
	it("reports only the requested changes from a box with extra status fields", async () => {
		const { sent, report, write } = collect();
		const file = { path: "src/app.ts", status: "M", added: 3 };
		const answer = { ...boxAnswer({ files: [file], filesRead: true }), commitsRead: true, reviewRead: true };
		await answerHubGitStatus(
			{ request_id: "r", session_id: "s", intent: "read", want: "changes" },
			{
				locate: () => ({ kind: "remote", boxId: "host", workspaceId: "w" }),
				status: async () => repo(),
				diffStat: async () => stat(),
				remoteStatus: async () => answer,
				report,
				write,
			},
		);
		expect(sent).toEqual([{
			requestId: "r",
			reply: { files: [file], files_read: true, branch: "fix/payment-retry" },
		}]);
	});

	/**
	 * 이 창은 그 상자와 짝을 지었다 — 세션이 거기 간 경로가 그것이다. 그러니
	 * 거절이 아니라 물어보는 것이 정직한 답이다. 터미널은 이미 그렇게 중계된다.
	 */
	it("거절하지 않고 그 상자에 물어본다", async () => {
		const { sent, report, write } = collect();
		const asked: string[] = [];

		await answerHubGitStatus(
			{ request_id: "r", session_id: "hmux-1", want: "changes", intent: "read" as const },
			{
				locate: () => ({ kind: "remote", boxId: "host-1", workspaceId: "workspace_1" }),
				status: async () => repo(),
				diffStat: async () => stat(),
				remoteStatus: async (boxId, sessionId, workspaceId, want) => {
					asked.push(`${boxId}/${sessionId}/${workspaceId}/${want}`);
					return boxAnswer({
						filesRead: true,
						files: [{ path: "src/app.ts", status: "M", added: 3 }],
					});
				},
				report,
				write,
			},
		);

		expect(asked).toEqual(["host-1/hmux-1/workspace_1/changes"]);
		expect(sent[0]?.reply.files_read).toBe(true);
		expect(sent[0]?.reply.files).toEqual([{ path: "src/app.ts", status: "M", added: 3 }]);
		expect(sent[0]?.reply.code).toBeUndefined();
	});

	/**
	 * **이 창이 못 닿는 것은 폰도 못 닿는다는 뜻이 아니다.**
	 *
	 * 폰은 `session_elsewhere` 에서만 자기 SSH 로 폴백한다. 그런데 이 창은 폰이
	 * 성공하는 곳에서 실패할 수 있다 — 그 상자가 이 기계의 `known_hosts` 에
	 * 없다든가, 열쇠 재료가 다르다든가. 실패에 다른 코드를 붙이면 그 상자와
	 * 짝지은 폰이 오늘 읽던 것도 못 읽게 된다.
	 */
	it("이 창이 못 물어보면 폰이 직접 물을 수 있게 남겨 둔다", async () => {
		for (const locate of [
			() => ({ kind: "remote" as const }),
			() => ({ kind: "remote" as const, boxId: "host-1" }),
		]) {
			const { sent, report, write } = collect();
			await answerHubGitStatus(
				{ request_id: "r", session_id: "hmux-1", intent: "read" as const },
				{
					locate,
					status: async () => repo(),
					diffStat: async () => stat(),
					remoteStatus: async () => {
						throw new Error("this window has no route");
					},
					report,
					write,
				},
			);
			expect(sent[0]?.reply.code).toBe("session_elsewhere");
		}

		// 닿을 수는 있는데 왕복이 실패한 경우도 같다.
		const { sent, report, write } = collect();
		await answerHubGitStatus(
			{ request_id: "r", session_id: "hmux-1", intent: "read" as const },
			{
				locate: () => ({ kind: "remote", boxId: "host-1", workspaceId: "workspace_1" }),
				status: async () => repo(),
				diffStat: async () => stat(),
				remoteStatus: async () => {
					throw new Error("hmux_protocol_version_unsupported: …");
				},
				report,
				write,
			},
		);
		expect(sent[0]?.reply.code).toBe("session_elsewhere");
	});

	/**
	 * 상자가 **답을 준** 실패는 다르다. 폰이 그 상자에 다시 물어봐야 할 이유가
	 * 없다 — 방금 우리를 통해 물어봤고, 그 상자가 이유를 말했다.
	 */
	it("상자가 이유를 말하면 그 이유를 그대로 전한다", async () => {
		const { sent, report, write } = collect();

		await answerHubGitStatus(
			{ request_id: "r", session_id: "hmux-1", want: "changes", intent: "read" as const },
			{
				locate: () => ({ kind: "remote", boxId: "host-1", workspaceId: "workspace_1" }),
				status: async () => repo(),
				diffStat: async () => stat(),
				remoteStatus: async () => boxAnswer({ kind: "unavailable", reason: "reader_missing" }),
				report,
				write,
			},
		);

		expect(sent[0]?.reply.code).toBe("remote_reader_missing");
		expect(sent[0]?.reply.detail).toBe("git is not installed on that box");
		// 브랜치는 살아남는다 — 읽어낸 사실이다.
		expect(sent[0]?.reply.branch).toBe("fix/payment-retry");
	});
});

describe("answerHubGitStatus", () => {
	it("파일과 ±줄 수를 그대로 넘긴다", async () => {
		const { sent, report, write } = collect();

		await answerHubGitStatus(
			{ request_id: "git-status-0", session_id: "hmux-1", intent: "read" as const },
			{
				locate: () => ({ kind: "local", worktreePath: "/repo" }),
				remoteStatus: async () => {
					throw new Error("a local session must never ask a box");
				},
				status: async () => repo(),
				diffStat: async () =>
					stat({
						files: [{ path: "src/app.ts", oldPath: null, added: 14, deleted: 3, status: "M" }],
						ahead: 2,
						behind: 0,
					}),
				report,
				write,
			},
		);

		expect(sent[0]).toEqual({
			requestId: "git-status-0",
			reply: {
				files: [{ path: "src/app.ts", status: "M", added: 14, deleted: 3 }],
				files_read: true,
				branch: "fix/payment-retry",
				ahead: 2,
				behind: 0,
				baseRef: "main",
			},
		});
	});

	/**
	 * 이진 파일은 0 줄이 아니라 **모르는** 줄이다. 0 으로 넘기면 폰이 `+0 −0` 을
	 * 그리고, 그건 바뀐 파일을 "안 바뀜" 으로 읽게 한다.
	 */
	it("이진 파일에는 줄 수를 붙이지 않는다", async () => {
		const { sent, report, write } = collect();

		await answerHubGitStatus(
			{ request_id: "git-status-0", session_id: "hmux-1", intent: "read" as const },
			{
				locate: () => ({ kind: "local", worktreePath: "/repo" }),
				remoteStatus: async () => {
					throw new Error("a local session must never ask a box");
				},
				status: async () => repo(),
				diffStat: async () =>
					stat({ files: [{ path: "logo.png", oldPath: null, added: null, deleted: null, status: "M" }] }),
				report,
				write,
			},
		);

		expect(sent[0]?.reply.files[0]).toEqual({ path: "logo.png", status: "M" });
	});

	/**
	 * 모르는 세션과 못 읽은 저장소는 사용자에게 다른 조치를 뜻한다 — 앞은 다른
	 * 컴퓨터를 보라는 뜻이고, 뒤는 다시 해보라는 뜻이다.
	 */
	it("모르는 세션은 그렇다고 말한다", async () => {
		const { sent, report, write } = collect();

		await answerHubGitStatus(
			{ request_id: "git-status-0", session_id: "없는-세션", intent: "read" as const },
			{
				locate: () => undefined,
				remoteStatus: async () => {
					throw new Error("a local session must never ask a box");
				},
				status: async () => repo(),
				diffStat: async () => {
					throw new Error("불려서는 안 된다");
				},
				report,
				write,
			},
		);

		expect(sent[0]?.reply.detail).toBe("This computer could not find that session.");
		expect(sent[0]?.reply.files).toEqual([]);
	});

	/** 던지면 기다리는 쪽은 마감까지 회색 화면을 본다. 이유를 돌려준다. */
	it("git 이 실패해도 이유를 돌려준다", async () => {
		const { sent, report, write } = collect();

		await answerHubGitStatus(
			{ request_id: "git-status-0", session_id: "hmux-1", intent: "read" as const },
			{
				locate: () => ({ kind: "local", worktreePath: "/repo" }),
				remoteStatus: async () => {
					throw new Error("a local session must never ask a box");
				},
				status: async () => repo(),
				diffStat: async () => {
					throw new Error("not a git repository");
				},
				report,
				write,
			},
		);

		expect(sent[0]?.reply.detail).toBe("not a git repository");
	});

	/**
	 * 다른 컴퓨터에서 도는 세션은 **못 찾은** 것이 아니다. 노트북은 그게 뭔지
	 * 정확히 알고, 여기서 `git` 을 못 돌릴 뿐이다 — "못 찾았다" 로 말하면
	 * 사용자는 자기 사이드바에 서 있는 세션을 딴 데서 찾게 된다.
	 */
	it("원격 세션은 못 찾은 것과 다르게 말한다", async () => {
		const { sent, report, write } = collect();

		await answerHubGitStatus(
			{ request_id: "git-status-0", session_id: "hmux-1", intent: "read" as const },
			{
				locate: () => ({ kind: "remote" }),
				remoteStatus: async () => {
					throw new Error("a local session must never ask a box");
				},
				status: async () => repo(),
				diffStat: async () => {
					throw new Error("불려서는 안 된다");
				},
				report,
				write,
			},
		);

		expect(sent[0]?.reply.detail).toBe(
			"That session is running on another computer, so its changes cannot be read here.",
		);
		// 폰이 문장이 아니라 이 값으로 분기한다: 이 거절은 포기가 아니라 "그
		// 컴퓨터에 직접 물어라" 다. 문구를 다듬는다고 폴백이 사라지면 안 된다.
		expect(sent[0]?.reply.code).toBe("session_elsewhere");
	});

	/** 옮긴 파일은 어디서 왔는지가 그 줄의 전부다. */
	it("이름이 바뀐 파일은 원래 경로를 싣는다", async () => {
		const { sent, report, write } = collect();

		await answerHubGitStatus(
			{ request_id: "git-status-0", session_id: "hmux-1", intent: "read" as const },
			{
				locate: () => ({ kind: "local", worktreePath: "/repo" }),
				remoteStatus: async () => {
					throw new Error("a local session must never ask a box");
				},
				status: async () => repo(),
				diffStat: async () =>
					stat({
						files: [
							{
								path: "src/lib/hub/gitStatus.ts",
								oldPath: "src/gitStatus.ts",
								added: 2,
								deleted: 0,
								status: "R",
							},
						],
					}),
				report,
				write,
			},
		);

		expect(sent[0]?.reply.files[0]).toEqual({
			path: "src/lib/hub/gitStatus.ts",
			status: "R",
			old_path: "src/gitStatus.ts",
			added: 2,
			deleted: 0,
		});
	});

	/**
	 * 보고가 실패해도 두 번 보고하지 않는다. 두 번째까지 실패하면 그 거절은
	 * 아무도 안 듣는 곳으로 새어 나간다 — 훅이 `void` 로 부르기 때문이다.
	 */
	it("보고는 한 번뿐이다", async () => {
		let calls = 0;

		await expect(
			answerHubGitStatus(
				{ request_id: "git-status-0", session_id: "hmux-1", intent: "read" as const },
				{
					locate: () => ({ kind: "local", worktreePath: "/repo" }),
					remoteStatus: async () => {
						throw new Error("a local session must never ask a box");
					},
					status: async () => repo(),
					diffStat: async () => stat(),
					report: async () => {
						calls += 1;
						throw new Error("창이 내려가는 중");
					},
					write: async () => {},
				},
			),
		).rejects.toThrow("창이 내려가는 중");
		expect(calls).toBe(1);
	});

	/**
	 * 브랜치는 배치표(캐시)가 아니라 파일 목록을 읽은 그 순간의 git 에서 온다.
	 * 캐시는 터미널 pane 을 못 담고, 기존 체크아웃에서 만든 에이전트에는 비어
	 * 있고, 나머지는 만든 시각의 스냅샷이다.
	 */
	it("브랜치와 앞뒤 수는 지금 읽은 git 에서 온다", async () => {
		const { sent, report, write } = collect();

		await answerHubGitStatus(
			{ request_id: "git-status-0", session_id: "hmux-1", intent: "read" as const },
			{
				locate: () => ({ kind: "local", worktreePath: "/repo" }),
				remoteStatus: async () => {
					throw new Error("a local session must never ask a box");
				},
				status: async () => repo({ branch: "worktree/card-tokens", ahead: 7, behind: 1 }),
				// diffstat 의 앞뒤 수는 기본 브랜치와의 merge-base 기준이라 노트북
				// 뱃지(upstream 기준)와 다른 숫자다. 이 값이 이기면 두 화면이 서로
				// 다른 "2 ahead" 를 말한다.
				diffStat: async () => stat({ ahead: 40, behind: 0 }),
				report,
				write,
			},
		);

		expect(sent[0]?.reply.branch).toBe("worktree/card-tokens");
		expect(sent[0]?.reply.ahead).toBe(7);
		expect(sent[0]?.reply.behind).toBe(1);
	});

	/** detached HEAD 에는 이름이 없다. 지어내지 않는다. */
	it("detached HEAD 는 브랜치를 안 싣는다", async () => {
		const { sent, report, write } = collect();

		await answerHubGitStatus(
			{ request_id: "git-status-0", session_id: "hmux-1", intent: "read" as const },
			{
				locate: () => ({ kind: "local", worktreePath: "/repo" }),
				remoteStatus: async () => {
					throw new Error("a local session must never ask a box");
				},
				status: async () => repo({ branch: "" }),
				diffStat: async () => stat(),
				report,
				write,
			},
		);

		expect(sent[0]?.reply.branch).toBeUndefined();
	});

	/** 저장소가 아니면 앞뒤 수도 없다 — 0 은 "같다" 는 주장이다. */
	it("저장소가 아니면 앞뒤 수를 주장하지 않는다", async () => {
		const { sent, report, write } = collect();

		await answerHubGitStatus(
			{ request_id: "git-status-0", session_id: "hmux-1", intent: "read" as const },
			{
				locate: () => ({ kind: "local", worktreePath: "/repo" }),
				remoteStatus: async () => {
					throw new Error("a local session must never ask a box");
				},
				status: async () => repo({ isRepo: false, branch: "", ahead: 0, behind: 0 }),
				diffStat: async () => stat(),
				report,
				write,
			},
		);

		expect(sent[0]?.reply.ahead).toBeUndefined();
		expect(sent[0]?.reply.behind).toBeUndefined();
		expect(sent[0]?.reply.branch).toBeUndefined();
	});

	/**
	 * 두 읽기는 서로 다른 질문이다. diffstat 이 실패했다고 브랜치가 없어지면,
	 * 폰은 방금 읽어낸 브랜치를 들고 있으면서 "아직 받지 못했습니다" 라고 한다.
	 */
	it("파일 목록이 실패해도 브랜치는 살아남는다", async () => {
		const { sent, report, write } = collect();

		await answerHubGitStatus(
			{ request_id: "git-status-0", session_id: "hmux-1", intent: "read" as const },
			{
				locate: () => ({ kind: "local", worktreePath: "/repo" }),
				remoteStatus: async () => {
					throw new Error("a local session must never ask a box");
				},
				status: async () => repo({ branch: "worktree/card-tokens" }),
				diffStat: async () => {
					throw new Error("기준 ref 를 찾지 못했습니다");
				},
				report,
				write,
			},
		);

		expect(sent[0]?.reply.branch).toBe("worktree/card-tokens");
		expect(sent[0]?.reply.detail).toBe("기준 ref 를 찾지 못했습니다");
	});

	/** 반대쪽도 같다 — 브랜치를 못 읽어도 바뀐 파일은 그대로 보여준다. */
	it("브랜치를 못 읽어도 파일 목록은 살아남는다", async () => {
		const { sent, report, write } = collect();

		await answerHubGitStatus(
			{ request_id: "git-status-0", session_id: "hmux-1", intent: "read" as const },
			{
				locate: () => ({ kind: "local", worktreePath: "/repo" }),
				remoteStatus: async () => {
					throw new Error("a local session must never ask a box");
				},
				status: async () => {
					throw new Error("git status 실패");
				},
				diffStat: async () =>
					stat({ files: [{ path: "a.ts", oldPath: null, added: 1, deleted: 0, status: "M" }] }),
				report,
				write,
			},
		);

		expect(sent[0]?.reply.files).toHaveLength(1);
		expect(sent[0]?.reply.detail).toBeUndefined();
		expect(sent[0]?.reply.branch).toBeUndefined();
	});

	/**
	 * 둘 다 못 읽었으면 빈 목록을 내면 안 된다 — 그건 "깨끗함" 으로 그려지고,
	 * 어느 쪽 읽기도 그런 말을 한 적이 없다.
	 */
	it("둘 다 실패하면 깨끗하다고 하지 않는다", async () => {
		const { sent, report, write } = collect();

		await answerHubGitStatus(
			{ request_id: "git-status-0", session_id: "hmux-1", intent: "read" as const },
			{
				locate: () => ({ kind: "local", worktreePath: "/repo" }),
				remoteStatus: async () => {
					throw new Error("a local session must never ask a box");
				},
				status: async () => {
					throw new Error("git status 실패");
				},
				diffStat: async () => stat({ files: [] }),
				report,
				write,
			},
		);

		expect(sent[0]?.reply.detail).toBe("git status 실패");
	});
});

describe("a phone that asks for a change", () => {
	const local = {
		locate: () => ({ kind: "local" as const, worktreePath: "/repo" }),
		remoteStatus: async () => {
			throw new Error("a local session must never ask a box");
		},
		status: async () => repo(),
	};

	it("returns the refreshed changes after discarding the selected files once", async () => {
		const { sent, written, report, write } = collect();
		const action = { kind: "discard" as const, paths: ["src/app.ts"] };
		await answerHubGitStatus(
			{ request_id: "r", session_id: "s", intent: "write", action_id: "press-1", action },
			{
				...local,
				diffStat: async () => {
					expect(written).toEqual([{ worktreePath: "/repo", action }]);
					return stat({ files: [], worktreeFiles: [] });
				},
				report,
				write,
			},
		);
		expect(written).toHaveLength(1);
		expect(sent).toEqual([{
			requestId: "r",
			reply: { files: [], files_read: true, branch: "fix/payment-retry", ahead: 2, behind: 0, baseRef: "main" },
		}]);
	});

	/**
	 * 답은 바뀐 뒤의 상태다. "보냈다" 로 끝내면 폰이 다시 물어야 하고, 그 사이에
	 * 이 창이 닫혀 있을 수 있다 — 그러면 사람은 성공한 커밋을 못 본 채로 남는다.
	 */
	it("바꾼 뒤의 목록을 그대로 돌려준다", async () => {
		const { sent, written, report, write } = collect();

		await answerHubGitStatus(
			{
				request_id: "git-status-0",
				session_id: "hmux-1",
				intent: "write",
				action_id: "press-1",
				action: { kind: "commit", paths: ["src/app.ts"], message: "fix it" },
			},
			{
				...local,
				diffStat: async () => stat({ files: [], worktreeFiles: [] }),
				report,
				write,
			},
		);

		expect(written).toEqual([
			{
				worktreePath: "/repo",
				action: { kind: "commit", paths: ["src/app.ts"], message: "fix it" },
			},
		]);
		// 그리고 답은 거절이 아니라 읽은 목록이다.
		expect(sent[0]?.reply.detail).toBeUndefined();
		expect(sent[0]?.reply.files_read).toBe(true);
	});

	it("거절의 이유를 백엔드가 말한 그대로 싣는다", async () => {
		const { sent, report } = collect();

		await answerHubGitStatus(
			{
				request_id: "git-status-0",
				session_id: "hmux-1",
				intent: "write",
				action_id: "press-1",
				action: { kind: "commit", paths: [], message: "test" },
			},
			{
				...local,
				diffStat: async () => stat(),
				report,
				write: async () => {
					throw new Error("No files are selected");
				},
			},
		);

		expect(sent[0]?.reply.detail).toBe("No files are selected");
		expect(sent[0]?.reply.code).toBe("write_failed");
	});

	/**
	 * 다른 상자의 저장소는 여기서 바꿀 수 없다. 이 노트북이 그 상자에 대해
	 * 들고 있는 열쇠도, 폰이 들고 있는 열쇠도 읽기 전용 forced command 다 —
	 * 메울 구멍이 아니라 의도된 경계다.
	 */
	it("다른 상자의 저장소는 바꾸지 않는다", async () => {
		const { sent, written, report, write } = collect();

		await answerHubGitStatus(
			{
				request_id: "git-status-0",
				session_id: "hmux-1",
				intent: "write",
				action_id: "press-1",
				action: { kind: "discard", paths: ["src/app.ts"] },
			},
			{
				...local,
				locate: () => ({ kind: "remote", boxId: "host-1", workspaceId: "w1" }),
				diffStat: async () => stat(),
				report,
				write,
			},
		);

		expect(written).toEqual([]);
		expect(sent[0]?.reply.code).toBe("write_elsewhere");
		// `session_elsewhere` 가 아니다 — 그 코드는 폰에게 "그 상자에 직접
		// 물어라" 라는 뜻이고, 그 길은 쓰기에는 없다.
		expect(sent[0]?.reply.code).not.toBe("session_elsewhere");
	});

	/**
	 * 실패한 쓰기 뒤에 목록을 읽지 않는다. 읽으면 아무것도 안 바뀐 목록이
	 * 성공한 답과 같은 모양으로 돌아가고, 화면은 거절을 못 본다.
	 */
	it("쓰기가 실패하면 목록을 읽지 않는다", async () => {
		const { sent, report } = collect();
		let reads = 0;

		await answerHubGitStatus(
			{
				request_id: "git-status-0",
				session_id: "hmux-1",
				intent: "write",
				action_id: "press-1",
				action: { kind: "discard", paths: ["src/app.ts"] },
			},
			{
				...local,
				diffStat: async () => {
					reads += 1;
					return stat();
				},
				report,
				write: async () => {
					throw new Error("nope");
				},
			},
		);

		expect(reads).toBe(0);
		expect(sent[0]?.reply.detail).toBe("nope");
	});
});
