import { pageWork } from "@/lib/workspace/performance/pageWork";
import { describe, expect, it, vi } from "vitest";
import type {
	AgentInteractionBindingV1,
	AgentTimelineRowV1,
} from "@/lib/agents/chat/agentConversationContract";
import { createDureAgentConversationClient } from "@/lib/ipc/dureAgentConversation";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

function read() {
	return {
		type: "page",
		page: {
			binding: {
				schemaVersion: 1,
				interactionSessionId: "interaction-1",
				agentId: "agent-1",
				providerId: "claude",
				executionProfile: { kind: "provider_default" },
				providerConversationRef: null,
				runtime: {
					runtimeGeneration: "runtime-1",
					providerEpoch: "query-1",
				},
				timelineEpoch: "timeline-1",
				bindingRevision: 1,
				historyComplete: true,
				createdAtMs: 10,
				updatedAtMs: 10,
			} satisfies AgentInteractionBindingV1,
			rows: [] as AgentTimelineRowV1[],
			liveText: [],
			pendingRequests: [],
			activeTurn: null,
			recovery: null,
			latestFailure: null,
			goal: null,
			queuedInputs: {
				interactionSessionId: "interaction-1",
				inputs: [],
				nextAfter: null,
			},
			finalCursor: { epoch: "timeline-1", sequence: 0 },
			hasMore: false,
		},
	};
}

function envelope(result: Record<string, unknown>) {
	return {
		schemaVersion: 1,
		backendId: "backend-local",
		backendGeneration: "generation-1",
		routeAuthority: testDureBackendRouteAuthority(
			"backend-local",
			"generation-1",
		),
		result: { schemaVersion: 1, ...result },
	};
}

function routeAuthority() {
	return testDureBackendRouteAuthority("backend-local", "generation-1");
}

describe("Dure agent conversation client", () => {
	it("tells the backend turn input is the person's only when asked", async () => {
		const turn = {
			schemaVersion: 1 as const,
			interactionSessionId: "interaction-1",
			runtime: read().page.binding.runtime,
			turnId: "turn-1",
			clientMessageId: "input-1",
			input: "Write it to the other folder instead.",
			requestedAtMs: 10,
		};
		const accepted = {
			intent: turn,
			state: "accepted",
			providerReceipt: null,
			timelineCursor: { epoch: "timeline-1", sequence: 3 },
			newlyPrepared: true,
			updatedAtMs: 11,
		};
		const queued = {
			intent: turn,
			state: "queued",
			timelineCursor: { epoch: "timeline-1", sequence: 3 },
		};
		const invokeCommand = vi.fn(
			async (_command: string, arguments_: Record<string, unknown>) =>
				envelope({
					receipt:
						arguments_.operation === "agent_conversation.enqueue_turn"
							? queued
							: accepted,
				}),
		);
		const client = createDureAgentConversationClient({ invokeCommand });
		for (const inputOrigin of ["person", undefined] as const) {
			await client.startTurn(turn, routeAuthority(), inputOrigin);
			await client.steerTurn(turn, routeAuthority(), inputOrigin);
			await client.enqueueTurn(turn, routeAuthority(), inputOrigin);
		}
		const sent = invokeCommand.mock.calls.map(([, arguments_]) => ({
			operation: arguments_.operation,
			inputOrigin: arguments_.inputOrigin,
			marked: "inputOrigin" in arguments_,
		}));
		const operations = [
			"agent_conversation.start_turn",
			"agent_conversation.steer_turn",
			"agent_conversation.enqueue_turn",
		];
		expect(sent).toEqual([
			...operations.map((operation) => ({
				operation,
				inputOrigin: "person",
				marked: true,
			})),
			...operations.map((operation) => ({
				operation,
				inputOrigin: undefined,
				marked: false,
			})),
		]);
	});

	it("asks the backend where one input goes, without a runtime, and throws a refused turn", async () => {
		const turn = {
			schemaVersion: 1 as const,
			interactionSessionId: "interaction-1",
			runtime: read().page.binding.runtime,
			turnId: "turn-1",
			clientMessageId: "input-1",
			input: "Write it to the other folder instead.",
			requestedAtMs: 10,
		};
		const { runtime: _, ...asked } = turn;
		const answer = (
			delivery: string,
			providerReceipt: unknown = null,
			intent: object = turn,
		) =>
			envelope({
				delivery,
				input: { kind: "turn", receipt: { intent, providerReceipt } },
			});
		const invokeCommand = vi.fn(
			async (_command: string, _arguments: Record<string, unknown>) =>
				answer("steered"),
		);
		const client = createDureAgentConversationClient({ invokeCommand });
		expect(await client.deliverInput(turn, routeAuthority(), "person")).toBe(
			"steered",
		);
		const [, sent] = invokeCommand.mock.calls[0]!;
		expect(sent).toMatchObject({
			operation: "agent_conversation.deliver_input",
			body: asked,
			inputOrigin: "person",
		});
		expect(sent.body).not.toHaveProperty("runtime");

		invokeCommand.mockResolvedValueOnce(
			answer("refused", { errorCode: "usage_limit", errorDetail: "Wait." }),
		);
		await expect(
			client.deliverInput(turn, routeAuthority()),
		).rejects.toMatchObject({
			code: "agent_conversation_provider_failed",
			details: { providerCode: "usage_limit" },
		});
		// Kept under its second ID after a refused steer.
		const queued = { ...turn, clientMessageId: "input-1-queued" };
		invokeCommand.mockResolvedValueOnce(
			answer("refused", { errorCode: "cloud_future", errorDetail: "Check your thread." }, queued),
		);
		await expect(client.deliverInput(turn, routeAuthority())).rejects.toMatchObject({
			message: "Check your thread.",
			details: { providerCode: "cloud_future", clientMessageId: queued.clientMessageId },
		});
		invokeCommand.mockResolvedValueOnce(answer("queued", null, queued));
		expect(await client.deliverInput(turn, routeAuthority())).toBe("queued");
		for (const wrong of [
			answer("delivered"),
			answer("started", null, { ...turn, clientMessageId: "input-2" }),
			answer("started", null, { ...turn, interactionSessionId: "other" }),
			answer("started", null, { ...turn, input: "Something else." }),
		]) {
			invokeCommand.mockResolvedValueOnce(wrong);
			await expect(
				client.deliverInput(turn, routeAuthority()),
			).rejects.toMatchObject({ code: "agent_conversation_receipt_invalid" });
		}
	});

	it("retains the provider explanation and terminal disposition without replaying a failed command", async () => {
		const failure = {
			code: "agent_conversation_provider_failed",
			message:
				"provider command provider_busy: Wait for the current tool to finish.",
			details: { providerCode: "provider_busy", disposition: "terminal" },
		};
		const invokeCommand = vi.fn().mockRejectedValue(failure);
		const client = createDureAgentConversationClient({ invokeCommand });
		await expect(
			client.steerTurn(
				{
					schemaVersion: 1,
					interactionSessionId: "interaction-1",
					runtime: read().page.binding.runtime,
					turnId: "turn-1",
					clientMessageId: "message-failed",
					input: "change direction",
					requestedAtMs: 10,
				},
				routeAuthority(),
			),
		).rejects.toMatchObject({
			...failure,
			failure: { kind: "operation", disposition: "terminal" },
		});
		expect(invokeCommand).toHaveBeenCalledTimes(1);
	});

	it("inspects the original input using a read operation and never grants execution", async () => {
		const intent = {
			schemaVersion: 1 as const,
			interactionSessionId: "interaction-1",
			runtime: read().page.binding.runtime,
			turnId: "turn-1",
			clientMessageId: "input-1",
			input: "retained",
			requestedAtMs: 10,
		};
		const receipt = {
			intent,
			state: "accepted",
			newlyPrepared: false,
			providerReceipt: null,
			timelineCursor: { epoch: "timeline-1", sequence: 1 },
			updatedAtMs: 11,
		};
		const invokeCommand = vi
			.fn()
			.mockResolvedValueOnce(envelope({ input: null }))
			.mockResolvedValueOnce(envelope({ input: { kind: "turn", receipt } }))
			.mockResolvedValueOnce(
				envelope({
					input: { kind: "turn", receipt: { ...receipt, newlyPrepared: true } },
				}),
			);
		const client = createDureAgentConversationClient({ invokeCommand });
		const request = {
			schemaVersion: 1 as const,
			interactionSessionId: intent.interactionSessionId,
			clientMessageId: intent.clientMessageId,
		};
		expect(await client.inspectInput(request, routeAuthority())).toBeNull();
		expect(await client.inspectInput(request, routeAuthority())).toEqual({
			kind: "turn",
			intent,
			state: "accepted",
		});
		await expect(
			client.inspectInput(request, routeAuthority()),
		).rejects.toThrow();
		expect(invokeCommand).toHaveBeenNthCalledWith(
			1,
			"dure_backend_request",
			expect.objectContaining({
				operation: "agent_conversation.inspect_input",
				body: request,
				route: { kind: "exact", authority: routeAuthority() },
			}),
		);
	});

	it("retains dispatched queue receipts and cancels another input by immutable identity", async () => {
		const turn = {
			schemaVersion: 1 as const,
			interactionSessionId: "interaction-1",
			runtime: read().page.binding.runtime,
			turnId: "turn-queued",
			clientMessageId: "queued-input",
			input: "continue after this turn",
			requestedAtMs: 10,
		};
		const queued = {
			intent: turn,
			state: "dispatched",
			timelineCursor: { epoch: "timeline-1", sequence: 7 },
		};
		const canceled = {
			...queued,
			intent: {
				...turn,
				clientMessageId: "queued-other",
				turnId: "turn-other",
			},
			state: "canceled",
		};
		const invokeCommand = vi
			.fn()
			.mockResolvedValueOnce(envelope({ receipt: queued }))
			.mockResolvedValueOnce(envelope({ receipt: canceled }));
		const client = createDureAgentConversationClient({ invokeCommand });
		expect(await client.enqueueTurn(turn, routeAuthority())).toEqual(queued);
		const cancel = {
			schemaVersion: 1 as const,
			interactionSessionId: turn.interactionSessionId,
			clientMessageId: canceled.intent.clientMessageId,
		};
		expect(
			(await client.cancelQueuedTurn(cancel, routeAuthority())).intent.input,
		).toBe(turn.input);
		expect(invokeCommand).toHaveBeenNthCalledWith(
			1,
			"dure_backend_request",
			expect.objectContaining({
				operation: "agent_conversation.enqueue_turn",
				body: turn,
				route: { kind: "exact", authority: routeAuthority() },
			}),
		);
		expect(invokeCommand).toHaveBeenNthCalledWith(
			2,
			"dure_backend_request",
			expect.objectContaining({
				operation: "agent_conversation.cancel_queued_turn",
				body: cancel,
				route: { kind: "exact", authority: routeAuthority() },
			}),
		);
	});

	it("rejects a foreign queue receipt and does not report an already-dispatched input as canceled", async () => {
		const turn = {
			schemaVersion: 1 as const,
			interactionSessionId: "interaction-1",
			runtime: read().page.binding.runtime,
			turnId: "turn-queued",
			clientMessageId: "queued-input",
			input: "continue after this turn",
			requestedAtMs: 10,
		};
		const queued = {
			intent: turn,
			state: "dispatched",
			timelineCursor: { epoch: "timeline-1", sequence: 7 },
		};
		const invokeCommand = vi
			.fn()
			.mockResolvedValueOnce(
				envelope({
					receipt: {
						...queued,
						intent: { ...turn, interactionSessionId: "other-conversation" },
					},
				}),
			)
			.mockResolvedValueOnce(envelope({ receipt: queued }));
		const client = createDureAgentConversationClient({ invokeCommand });
		await expect(
			client.enqueueTurn(turn, routeAuthority()),
		).rejects.toMatchObject({ code: "agent_conversation_receipt_invalid" });
		await expect(
			client.cancelQueuedTurn(
				{
					schemaVersion: 1,
					interactionSessionId: turn.interactionSessionId,
					clientMessageId: turn.clientMessageId,
				},
				routeAuthority(),
			),
		).rejects.toMatchObject({ code: "agent_conversation_receipt_invalid" });
		expect(invokeCommand).toHaveBeenCalledTimes(2);
	});

	it.each(["prepared", "uncertain", "failed"])(
		"does not report a %s steering receipt as delivered",
		async (state) => {
			const turn = {
				schemaVersion: 1 as const,
				interactionSessionId: "interaction-1",
				runtime: read().page.binding.runtime,
				turnId: "turn-1",
				clientMessageId: "message-steer",
				input: "change direction",
				requestedAtMs: 10,
			};
			const invokeCommand = vi.fn(async () =>
				envelope({
					receipt: {
						intent: turn,
						state,
						providerReceipt: {
							errorCode: "steer_unsupported",
							errorDetail: "Steering is unavailable for this turn.",
						},
					},
				}),
			);
			const client = createDureAgentConversationClient({ invokeCommand });
			await expect(
				client.steerTurn(turn, routeAuthority()),
			).rejects.toMatchObject(
				state === "failed"
					? {
							code: "agent_conversation_provider_failed",
							message:
								"steer_unsupported: Steering is unavailable for this turn.",
							failure: { kind: "operation", disposition: "terminal" },
						}
					: { code: "agent_conversation_steer_unconfirmed" },
			);
			expect(invokeCommand).toHaveBeenCalledTimes(1);
		},
	);

	it("does not dispatch a turn to selected backend B after inspecting A", async () => {
		const routeA = testDureBackendRouteAuthority("backend-a", "generation-a");
		const routeB = testDureBackendRouteAuthority("backend-b", "generation-b");
		let selected = routeA;
		let backendBMutationCount = 0;
		const turn = {
			schemaVersion: 1 as const,
			interactionSessionId: "interaction-1",
			runtime: read().page.binding.runtime,
			turnId: "turn-1",
			clientMessageId: "message-1",
			input: "hello",
			requestedAtMs: 10,
		};
		const invokeCommand = vi.fn(
			async (command: string, arguments_: Record<string, unknown>) => {
				if (command !== "dure_backend_request") throw new Error(command);
				const requestRoute = arguments_.route as
					| { kind: "selected" }
					| { kind: "exact"; authority: typeof routeA };
				const routed =
					requestRoute.kind === "exact" ? requestRoute.authority : selected;
				if (routed.backend.id === "backend-b") backendBMutationCount += 1;
				if (
					requestRoute.kind === "exact" &&
					requestRoute.authority.backend.id !== selected.backend.id
				) {
					throw {
						code: "backend_transport_authority_changed",
						message: "route changed",
					};
				}
				return {
					schemaVersion: 1,
					backendId: routed.backend.id,
					backendGeneration: routed.backend.generation,
					routeAuthority: routed,
					result:
						arguments_.operation === "agent_conversation.inspect"
							? { schemaVersion: 1, binding: read().page.binding }
							: {
									schemaVersion: 1,
									receipt: { intent: turn, state: "accepted" },
								},
				};
			},
		);
		const client = createDureAgentConversationClient({ invokeCommand });

		const inspected = await client.inspect("agent-1");
		selected = routeB;
		await expect(
			client.startTurn(turn, inspected.routeAuthority),
		).rejects.toMatchObject({
			failure: { kind: "authority_changed" },
		});
		expect(backendBMutationCount).toBe(0);
	});

	it("opens a durable subscription on the current backend after inspecting A", async () => {
		const routeA = testDureBackendRouteAuthority("backend-a", "generation-a");
		const routeB = testDureBackendRouteAuthority("backend-b", "generation-b");
		let selected = routeA;
		let backendBSubscriptionOpenCount = 0;
		const invokeCommand = vi.fn(
			async (command: string, arguments_: Record<string, unknown>) => {
				if (command === "dure_backend_request") {
					return {
						schemaVersion: 1,
						backendId: routeA.backend.id,
						backendGeneration: routeA.backend.generation,
						routeAuthority: routeA,
						result: { schemaVersion: 1, binding: read().page.binding },
					};
				}
				if (command === "dure_backend_subscribe") {
					const requestRoute = arguments_.route as
						| { kind: "selected" }
						| { kind: "exact"; authority: typeof routeA }
						| undefined;
					const routed =
						requestRoute?.kind === "exact" ? requestRoute.authority : selected;
					if (routed.backend.id === "backend-b") {
						backendBSubscriptionOpenCount += 1;
					}
					if (
						requestRoute?.kind === "exact" &&
						requestRoute.authority.backend.id !== selected.backend.id
					) {
						throw {
							code: "backend_transport_authority_changed",
							message: "route changed",
						};
					}
					return {
						schemaVersion: 1,
						backendId: routed.backend.id,
						backendGeneration: routed.backend.generation,
						routeAuthority: routed,
						result: { schemaVersion: 1, read: read() },
					};
				}
				if (command === "dure_backend_unsubscribe") return true;
				throw new Error(command);
			},
		);
		const client = createDureAgentConversationClient({
			invokeCommand,
			channelFactory: () => ({ onmessage: () => {} }),
			subscriptionId: () => "chat-subscription-1",
		});

		await client.inspect("agent-1");
		selected = routeB;
		await expect(
			client.subscribe(
				{
					schemaVersion: 1,
					interactionSessionId: "interaction-1",
					direction: "tail",
					cursor: null,
					limit: 128,
				},
				() => {},
			),
		).resolves.toMatchObject({ routeAuthority: routeB });
		expect(backendBSubscriptionOpenCount).toBe(1);
	});

	it.each(["claude", "codex"])(
		"recovers one exact %s conversation binding through the common operation",
		async (providerId) => {
			const binding = { ...read().page.binding, providerId };
			const recovered = {
				...binding,
				runtime: {
					runtimeGeneration: "runtime-2",
					providerEpoch: "query-2",
				},
				bindingRevision: binding.bindingRevision + 1,
				updatedAtMs: binding.updatedAtMs + 1,
			};
			const invokeCommand = vi.fn(async () => envelope({ binding: recovered }));
			const client = createDureAgentConversationClient({ invokeCommand });

			await expect(client.recover(binding, routeAuthority())).resolves.toEqual(
				recovered,
			);
			expect(invokeCommand).toHaveBeenCalledWith("dure_backend_request", {
				route: { kind: "exact", authority: routeAuthority() },
				operation: "agent_conversation.recover",
				body: {
					schemaVersion: 1,
					expectedBinding: binding,
				},
			});
		},
	);

	it("accepts the backend-authoritative recovery projection without replaying its state machine", async () => {
		const binding = read().page.binding;
		const skipped = {
			...binding,
			runtime: {
				runtimeGeneration: "runtime-2",
				providerEpoch: "query-2",
			},
			bindingRevision: binding.bindingRevision + 2,
			updatedAtMs: binding.updatedAtMs + 1,
		};
		const client = createDureAgentConversationClient({
			invokeCommand: vi.fn(async () => envelope({ binding: skipped })),
		});

		await expect(client.recover(binding, routeAuthority())).resolves.toEqual(
			skipped,
		);
	});

	it("rejects a recovery response for another immutable conversation", async () => {
		const binding = read().page.binding;
		const client = createDureAgentConversationClient({
			invokeCommand: vi.fn(async () =>
				envelope({
					binding: { ...binding, interactionSessionId: "interaction-other" },
				}),
			),
		});

		await expect(
			client.recover(binding, routeAuthority()),
		).rejects.toMatchObject({
			code: "agent_conversation_recover_receipt_invalid",
		});
	});

	it("accepts the durable provider-reference and history-gap projection published during recovery", async () => {
		const binding = read().page.binding;
		const recovered = {
			...binding,
			providerConversationRef: "conversation-established",
			runtime: {
				runtimeGeneration: "runtime-2",
				providerEpoch: "query-2",
			},
			bindingRevision: binding.bindingRevision + 2,
			historyComplete: false,
			updatedAtMs: binding.updatedAtMs + 1,
		};
		const client = createDureAgentConversationClient({
			invokeCommand: vi.fn(async () => envelope({ binding: recovered })),
		});

		await expect(client.recover(binding, routeAuthority())).resolves.toEqual(
			recovered,
		);
	});

	it("uses a dedicated subscription command and closes only that observer", async () => {
		const before = pageWork.current.backendSubscriptions;
		const channel = { onmessage: (_message: unknown) => {} };
		const invokeCommand = vi.fn(async (command: string) => {
			if (command === "dure_backend_subscribe") {
				return envelope({ read: read(), place: { kind: "cloud" } });
			}
			if (command === "dure_backend_unsubscribe") return true;
			throw new Error(command);
		});
		const invalidations: unknown[] = [];
		const client = createDureAgentConversationClient({
			invokeCommand,
			channelFactory: () => channel,
			subscriptionId: () => "chat-subscription-1",
		});

		const subscription = await client.subscribe(
			{
				schemaVersion: 1,
				interactionSessionId: "interaction-1",
				direction: "tail",
				cursor: null,
				limit: 128,
			},
			(event) => invalidations.push(event),
		);
		expect(subscription.initial).toMatchObject({
			page: { place: { kind: "cloud" } },
		});
		expect(invokeCommand).toHaveBeenNthCalledWith(1, "dure_backend_subscribe", {
			route: { kind: "selected", profileId: "local" },
			subscriptionId: "chat-subscription-1",
			body: {
				schemaVersion: 1,
				interactionSessionId: "interaction-1",
				direction: "tail",
				cursor: null,
				limit: 128,
			},
			channel,
		});
		channel.onmessage({
			schemaVersion: 1,
			kind: "event",
			subscriptionId: "chat-subscription-1",
			backendId: "backend-local",
			backendGeneration: "generation-1",
			event: {
				schemaVersion: 1,
				topic: "agent_conversation.changed",
				subscriptionRequestId: "request-private-1",
				notification: {
					interactionSessionId: "interaction-1",
					timelineCursor: { epoch: "timeline-1", sequence: 1 },
					kinds: ["timeline", "goal"],
				},
			},
		});
		expect(invalidations).toEqual([
			{
				kind: "changed",
				interactionSessionId: "interaction-1",
				timelineCursor: { epoch: "timeline-1", sequence: 1 },
				kinds: ["timeline", "goal"],
			},
		]);

		expect(pageWork.current.backendSubscriptions).toBe(before + 1);
		await subscription.close();
		await subscription.close();
		expect(pageWork.current.backendSubscriptions).toBe(before);
		expect(invokeCommand).toHaveBeenCalledTimes(2);
		expect(invokeCommand.mock.calls[1]).toEqual([
			"dure_backend_unsubscribe",
			{ subscriptionId: "chat-subscription-1" },
		]);
	});

	it("keeps a subscription independent from sibling selected snapshots", async () => {
		const routeA = testDureBackendRouteAuthority("backend-a", "generation-a");
		const routeB = testDureBackendRouteAuthority("backend-b", "generation-b");
		let inspectCount = 0;
		let releaseSubscription!: () => void;
		const subscriptionBlocked = new Promise<void>((resolve) => {
			releaseSubscription = resolve;
		});
		const response = (
			route: typeof routeA,
			result: Record<string, unknown>,
		) => ({
			schemaVersion: 1,
			backendId: route.backend.id,
			backendGeneration: route.backend.generation,
			routeAuthority: route,
			result: { schemaVersion: 1, ...result },
		});
		const invokeCommand = vi.fn(async (command: string) => {
			if (command === "dure_backend_request") {
				inspectCount += 1;
				return response(inspectCount === 1 ? routeA : routeB, {
					binding: read().page.binding,
				});
			}
			if (command === "dure_backend_subscribe") {
				await subscriptionBlocked;
				return response(routeA, { read: read() });
			}
			if (command === "dure_backend_unsubscribe") return true;
			throw new Error(command);
		});
		const client = createDureAgentConversationClient({
			invokeCommand,
			channelFactory: () => ({ onmessage: () => {} }),
			subscriptionId: () => "chat-subscription-1",
		});
		await client.inspect("agent-1");
		const subscription = client.subscribe(
			{
				schemaVersion: 1,
				interactionSessionId: "interaction-1",
				direction: "tail",
				cursor: null,
				limit: 128,
			},
			() => {},
		);

		await client.inspect("agent-1");
		releaseSubscription();

		await expect(subscription).resolves.toMatchObject({
			routeAuthority: routeA,
		});
	});

	it.each(["cloud", "future", undefined])(
		"projects only a known place beside the strict read (%s)",
		async (kind) => {
			const payload = envelope({
				read: read(),
				...(kind ? { place: { kind } } : {}),
			});
			const client = createDureAgentConversationClient({
				invokeCommand: async () => payload,
			});
			const request = {
				schemaVersion: 1 as const,
				interactionSessionId: "interaction-1",
				direction: "tail" as const,
				cursor: null,
				limit: 128,
			};
			const { read: result } = await client.read(request);
			expect(result.type === "page" && result.page.place).toEqual(
				kind === "cloud" ? { kind } : undefined,
			);
			expect(payload.result).toMatchObject({ read: read() });
		},
	);

	it.each([
		[{ "message-1": 2, "message-2": 1 }, { "message-1": 2, "message-2": 1 }],
		[{ "message-1": 0, "message-2": "2", "message-3": 1.5, "message-4": 3 }, { "message-4": 3 }],
		[{ "message-1": -1 }, undefined],
		["2", undefined],
		[undefined, undefined],
	])("reads how many private details were left out beside the strict read (%o)", async (privateDetailsOmitted, kept) => {
		const client = createDureAgentConversationClient({
			invokeCommand: async () => envelope({ read: read(), privateDetailsOmitted }),
		});
		const { read: result } = await client.read({
			schemaVersion: 1,
			interactionSessionId: "interaction-1",
			direction: "tail",
			cursor: null,
			limit: 128,
		});
		expect(result.type === "page" && result.page.privateDetailsOmitted).toEqual(kept);
	});

	it.each([
		[false, false],
		[true, undefined],
		["no", undefined],
		[undefined, undefined],
	])("keeps only a provider's missing Stop beside the strict read (%s)", async (stops, kept) => {
		const client = createDureAgentConversationClient({
			invokeCommand: async () => envelope({ read: read(), stops }),
		});
		const { read: result } = await client.read({
			schemaVersion: 1,
			interactionSessionId: "interaction-1",
			direction: "tail",
			cursor: null,
			limit: 128,
		});
		expect(result.type === "page" && result.page.stops).toBe(kept);
	});

	it.each([
		["claude", { kind: "cloud" }, false],
		["claude", undefined, undefined],
		["codex", { kind: "cloud" }, undefined],
	])("knows a backend that never says it can't stop (%s, %o)", async (providerId, place, kept) => {
		const page = read();
		const client = createDureAgentConversationClient({
			invokeCommand: async () =>
				envelope({
					read: {
						...page,
						page: { ...page.page, binding: { ...page.page.binding, providerId } },
					},
					place,
				}),
		});
		const { read: result } = await client.read({
			schemaVersion: 1,
			interactionSessionId: "interaction-1",
			direction: "tail",
			cursor: null,
			limit: 128,
		});
		expect(result.type === "page" && result.page.stops).toBe(kept);
	});

	it.each([
		[{ providerId: "claude", credentialReferenceId: "account-work" }, { provider: "claude", credentialId: "account-work" }],
		[{ providerId: "claude", credentialReferenceId: null }, { provider: "claude" }],
		[{ providerId: "claude" }, undefined],
		[{ credentialReferenceId: "account-work" }, undefined],
		[undefined, undefined],
	])("reads the login a failure is about beside the strict page (%o)", async (failedOn, login) => {
		const page = read();
		const latestFailure = { itemId: "failed-1", createdAtMs: 5, reason: "usage_limit", userInput: null };
		const client = createDureAgentConversationClient({
			invokeCommand: async () =>
				envelope({ read: { ...page, page: { ...page.page, latestFailure } }, failedOn }),
		});
		const { read: result } = await client.read({
			schemaVersion: 1,
			interactionSessionId: "interaction-1",
			direction: "tail",
			cursor: null,
			limit: 128,
		});
		expect(result.type === "page" && result.page.latestFailure).toEqual({
			...latestFailure,
			...(login && { login }),
		});
	});

	it("reads the timeline from the current complete backend snapshot", async () => {
		const invokeCommand = vi.fn(async () => envelope({ read: read() }));
		const client = createDureAgentConversationClient({ invokeCommand });
		const request = {
			schemaVersion: 1 as const,
			interactionSessionId: "interaction-1",
			direction: "after" as const,
			cursor: { epoch: "timeline-1", sequence: 0 },
			limit: 128,
		};

		await client.read(request);
		expect(invokeCommand).toHaveBeenCalledWith("dure_backend_request", {
			route: { kind: "selected", profileId: "local" },
			operation: "agent_conversation.read",
			body: request,
		});
	});

	it("accepts a canonical multi-row before page from the current route", async () => {
		const before = read();
		before.page.rows = [3, 4].map((sequence) => ({
			cursor: { epoch: "timeline-1", sequence },
			item: {
				itemId: `item-${sequence}`,
				turnId: null,
				clientMessageId: null,
				providerMessageId: `provider-message-${sequence}`,
				body: {
					type: "message",
					role: "assistant",
					markdown: `${sequence}`,
				},
				createdAtMs: sequence,
			},
		}));
		before.page.finalCursor.sequence = 3;
		const invokeCommand = vi.fn(async () => envelope({ read: before }));
		const client = createDureAgentConversationClient({ invokeCommand });
		const request = {
			schemaVersion: 1 as const,
			interactionSessionId: "interaction-1",
			direction: "before" as const,
			cursor: { epoch: "timeline-1", sequence: 5 },
			limit: 128,
		};

		await expect(client.read(request)).resolves.toMatchObject({
			read: {
				type: "page",
				page: {
					rows: [{ cursor: { sequence: 3 } }, { cursor: { sequence: 4 } }],
					finalCursor: { sequence: 3 },
				},
			},
		});
	});

	it("rejects an event from another backend generation", async () => {
		const channel = { onmessage: (_message: unknown) => {} };
		const client = createDureAgentConversationClient({
			invokeCommand: async (command) =>
				command === "dure_backend_subscribe"
					? envelope({ read: read() })
					: true,
			channelFactory: () => channel,
			subscriptionId: () => "chat-subscription-1",
		});
		const invalidations: Array<{ kind: string }> = [];
		await client.subscribe(
			{
				schemaVersion: 1,
				interactionSessionId: "interaction-1",
				direction: "tail",
				cursor: null,
				limit: 128,
			},
			(event) => invalidations.push(event),
		);
		channel.onmessage({
			schemaVersion: 1,
			kind: "event",
			subscriptionId: "chat-subscription-1",
			backendId: "backend-local",
			backendGeneration: "generation-stale",
			event: {},
		});
		expect(invalidations[0]?.kind).toBe("error");
	});

	it("accepts a reset from the replacement backend generation", async () => {
		const channel = { onmessage: (_message: unknown) => {} };
		const client = createDureAgentConversationClient({
			invokeCommand: async (command) =>
				command === "dure_backend_subscribe"
					? envelope({ read: read() })
					: true,
			channelFactory: () => channel,
			subscriptionId: () => "chat-subscription-1",
		});
		const invalidations: unknown[] = [];
		await client.subscribe(
			{
				schemaVersion: 1,
				interactionSessionId: "interaction-1",
				direction: "tail",
				cursor: null,
				limit: 128,
			},
			(event) => invalidations.push(event),
		);

		channel.onmessage({
			schemaVersion: 1,
			kind: "event",
			subscriptionId: "chat-subscription-1",
			backendId: "backend-local",
			backendGeneration: "generation-2",
			event: {
				schemaVersion: 1,
				topic: "agent_conversation.reset_required",
				subscriptionRequestId: "request-private-1",
				interactionSessionId: "interaction-1",
			},
		});

		expect(invalidations).toEqual([
			{
				kind: "reset_required",
				interactionSessionId: "interaction-1",
				backendReplaced: true,
			},
		]);
	});

	it("delivers a replacement reset emitted before the initial subscription resolves", async () => {
		const channel = { onmessage: (_message: unknown) => {} };
		const invokeCommand = vi.fn(async (command: string) => {
			if (command === "dure_backend_subscribe") {
				channel.onmessage({
					schemaVersion: 1,
					kind: "event",
					subscriptionId: "chat-subscription-1",
					backendId: "backend-local",
					backendGeneration: "generation-2",
					event: {
						schemaVersion: 1,
						topic: "agent_conversation.reset_required",
						subscriptionRequestId: "request-private-1",
						interactionSessionId: "interaction-1",
					},
				});
				return envelope({ read: read() });
			}
			if (command === "dure_backend_unsubscribe") return true;
			throw new Error(command);
		});
		const invalidations: unknown[] = [];
		const client = createDureAgentConversationClient({
			invokeCommand,
			channelFactory: () => channel,
			subscriptionId: () => "chat-subscription-1",
		});

		await client.subscribe(
			{
				schemaVersion: 1,
				interactionSessionId: "interaction-1",
				direction: "tail",
				cursor: null,
				limit: 128,
			},
			(event) => invalidations.push(event),
		);

		expect(invalidations).toEqual([
			{
				kind: "reset_required",
				interactionSessionId: "interaction-1",
				backendReplaced: true,
			},
		]);
	});

	it("accepts a provider-neutral runtime invalidation", async () => {
		const channel = { onmessage: (_message: unknown) => {} };
		const client = createDureAgentConversationClient({
			invokeCommand: async (command) =>
				command === "dure_backend_subscribe"
					? envelope({ read: read() })
					: true,
			channelFactory: () => channel,
			subscriptionId: () => "chat-subscription-1",
		});
		const invalidations: unknown[] = [];
		await client.subscribe(
			{
				schemaVersion: 1,
				interactionSessionId: "interaction-1",
				direction: "tail",
				cursor: null,
				limit: 128,
			},
			(event) => invalidations.push(event),
		);
		channel.onmessage({
			schemaVersion: 1,
			kind: "event",
			subscriptionId: "chat-subscription-1",
			backendId: "backend-local",
			backendGeneration: "generation-1",
			event: {
				schemaVersion: 1,
				topic: "agent_conversation.changed",
				subscriptionRequestId: "request-private-1",
				notification: {
					interactionSessionId: "interaction-1",
					timelineCursor: { epoch: "timeline-1", sequence: 1 },
					kinds: ["runtime"],
				},
			},
		});

		expect(invalidations).toEqual([
			{
				kind: "changed",
				interactionSessionId: "interaction-1",
				timelineCursor: { epoch: "timeline-1", sequence: 1 },
				kinds: ["runtime"],
			},
		]);
	});

	it.each(["prepared", "failed", "uncertain", "succeeded"])(
		"confirms only a succeeded pending-answer receipt after recovery: %s",
		async (state) => {
			const answer = {
				schemaVersion: 1 as const,
				interactionSessionId: "interaction-1",
				runtime: {
					runtimeGeneration: "runtime-1",
					providerEpoch: "query-1",
				},
				requestId: "permission-1",
				clientMessageId: "message-1",
				idempotencyKey: "answer-1",
				answer: { decision: "allow" },
				requestedAtMs: 10,
			};
			const invokeCommand = vi.fn().mockResolvedValue(
				envelope({
					receipt: {
						intent: answer,
						request: { request: { requestId: "permission-1" } },
						state,
						providerReceipt:
							state === "failed"
								? {
										errorCode: "answer_rejected",
										errorDetail: "This request is no longer pending.",
									}
								: null,
						newlyPrepared: false,
						updatedAtMs: 11,
					},
				}),
			);
			const client = createDureAgentConversationClient({ invokeCommand });

			const result = client.answerPending(answer, routeAuthority());
			if (state === "succeeded") {
				await expect(result).resolves.toBeUndefined();
			} else {
				await expect(result).rejects.toMatchObject(
					state === "failed"
						? {
								code: "agent_conversation_provider_failed",
								message: "answer_rejected: This request is no longer pending.",
								failure: { kind: "operation", disposition: "terminal" },
							}
						: {
								code: "agent_conversation_answer_unconfirmed",
								failure: { kind: "operation", disposition: "terminal" },
								details: { state },
							},
				);
			}
			expect(invokeCommand).toHaveBeenCalledTimes(1);
			expect(invokeCommand).toHaveBeenCalledWith("dure_backend_request", {
				route: { kind: "exact", authority: routeAuthority() },
				operation: "agent_conversation.answer_pending",
				body: answer,
			});
		},
	);

	it("reads older provider history from the session's own backend", async () => {
		const binding = {
			...read().page.binding,
			providerConversationRef: "conversation-1",
		};
		const activity = {
			schemaVersion: 1,
			provider: "claude",
			conversationId: "conversation-1",
			historyComplete: false,
			finalResponse: null,
			entries: [{ role: "user", text: "earlier prompt" }],
			tools: [],
			olderCursor: 400,
		};
		const invokeCommand = vi
			.fn()
			.mockResolvedValueOnce(envelope({ activity }))
			.mockResolvedValueOnce(
				envelope({ activity: { ...activity, conversationId: "other" } }),
			)
			.mockResolvedValueOnce(
				envelope({ activity: { ...activity, olderCursor: 900 } }),
			)
			.mockRejectedValueOnce({
				code: "backend_transport_capability_missing",
				details: { capability: "agent_conversation.read_provider_history" },
			})
			.mockRejectedValueOnce({
				code: "agent_conversation_history_unavailable",
				message: "agent_conversation_history_unavailable",
				details: { disposition: "terminal" },
			});
		const client = createDureAgentConversationClient({ invokeCommand });

		expect(
			await client.readProviderHistory(
				binding,
				{ before: 900, after: 0 },
				routeAuthority(),
			),
		).toEqual(activity);
		expect(invokeCommand).toHaveBeenCalledWith("dure_backend_request", {
			route: { kind: "exact", authority: routeAuthority() },
			operation: "agent_conversation.read_provider_history",
			body: {
				schemaVersion: 1,
				interactionSessionId: "interaction-1",
				providerConversationRef: "conversation-1",
				before: 900,
			},
		});
		// Another conversation's page, or one that does not move back, is
		// never shown.
		for (let attempt = 0; attempt < 2; attempt += 1) {
			await expect(
				client.readProviderHistory(
					binding,
					{ before: 900, after: 0 },
					routeAuthority(),
				),
			).rejects.toMatchObject({ code: "agent_conversation_response_invalid" });
		}
		// A backend that predates the read cannot answer it at all.
		expect(
			await client.readProviderHistory(
				binding,
				{ before: 900, after: 0 },
				routeAuthority(),
			),
		).toBeNull();
		await expect(
			client.readProviderHistory(
				binding,
				{ before: 900, after: 0 },
				routeAuthority(),
			),
		).rejects.toMatchObject({ code: "agent_conversation_history_unavailable" });
		// A session with no provider conversation yet has none to page.
		invokeCommand.mockClear();
		expect(
			await client.readProviderHistory(
				read().page.binding,
				{ before: 900, after: 0 },
				routeAuthority(),
			),
		).toBeNull();
		expect(invokeCommand).not.toHaveBeenCalled();
	});

	it("reads a gap's history between its ends, where the backend can", async () => {
		const binding = {
			...read().page.binding,
			providerConversationRef: "conversation-1",
		};
		const activity = {
			schemaVersion: 1,
			provider: "claude",
			conversationId: "conversation-1",
			historyComplete: true,
			finalResponse: null,
			entries: [{ role: "user", text: "terminal prompt" }],
			tools: [],
		};
		const invokeCommand = vi
			.fn()
			.mockResolvedValueOnce(envelope({ activity }))
			.mockResolvedValueOnce(
				envelope({ activity: { ...activity, olderCursor: 400 } }),
			)
			.mockRejectedValueOnce({
				code: "backend_transport_capability_missing",
				details: {
					capability: "agent_conversation.read_provider_history.after.v1",
				},
			});
		const client = createDureAgentConversationClient({ invokeCommand });

		expect(
			await client.readProviderHistory(
				binding,
				{ before: 900, after: 400 },
				routeAuthority(),
			),
		).toEqual(activity);
		expect(invokeCommand).toHaveBeenCalledWith("dure_backend_request", {
			route: { kind: "exact", authority: routeAuthority() },
			operation: "agent_conversation.read_provider_history",
			body: {
				schemaVersion: 1,
				interactionSessionId: "interaction-1",
				providerConversationRef: "conversation-1",
				before: 900,
				after: 400,
			},
		});
		// A page that would read past the gap's floor is never shown.
		await expect(
			client.readProviderHistory(
				binding,
				{ before: 900, after: 400 },
				routeAuthority(),
			),
		).rejects.toMatchObject({ code: "agent_conversation_response_invalid" });
		// A backend that reads older history but not a gap keeps the gap.
		expect(
			await client.readProviderHistory(
				binding,
				{ before: 900, after: 400 },
				routeAuthority(),
			),
		).toBeNull();
	});

	it("interrupts only through the observed exact route", async () => {
		const interrupt = {
			schemaVersion: 1 as const,
			interactionSessionId: "interaction-1",
			runtime: {
				runtimeGeneration: "runtime-1",
				providerEpoch: "query-1",
			},
			turnId: "turn-1",
			clientMessageId: "message-1",
			interruptRequestId: "interrupt-1",
			requestedAtMs: 10,
		};
		const invokeCommand = vi.fn().mockResolvedValue(
			envelope({
				receipt: {
					intent: interrupt,
					request: interrupt,
					completedAtMs: 11,
				},
			}),
		);
		const client = createDureAgentConversationClient({ invokeCommand });

		await client.interruptTurn(interrupt, routeAuthority());
		expect(invokeCommand).toHaveBeenCalledWith("dure_backend_request", {
			route: { kind: "exact", authority: routeAuthority() },
			operation: "agent_conversation.interrupt_turn",
			body: interrupt,
		});
	});
});

it("writes a goal to the exact observed server and checks the returned revision", async () => {
	const request = {
		schemaVersion: 1 as const,
		agentId: "agent-1",
		expectedRevision: 1,
		idempotencyKey: "goal-write-1",
		objective: "Ship the feature",
		status: "active" as const,
		detail: null,
	};
	const goal = {
		schemaVersion: 1,
		agentId: "agent-1",
		revision: 2,
		objective: request.objective,
		status: request.status,
		detail: null,
		activationCursor: { epoch: "timeline-1", sequence: 0 },
		createdAtMs: 1,
		updatedAtMs: 2,
	};
	const invokeCommand = vi.fn(async () => envelope({ goal }));
	const client = createDureAgentConversationClient({ invokeCommand });
	await expect(client.putGoal(request, routeAuthority())).resolves.toEqual(
		goal,
	);
	expect(invokeCommand).toHaveBeenCalledExactlyOnceWith(
		"dure_backend_request",
		{
			route: { kind: "exact", authority: routeAuthority() },
			operation: "agent_goal.put",
			body: request,
		},
	);
	invokeCommand.mockResolvedValueOnce(
		envelope({ goal: { ...goal, agentId: "agent-other" } }),
	);
	await expect(client.putGoal(request, routeAuthority())).rejects.toMatchObject(
		{ code: "agent_conversation_response_invalid" },
	);
});

it("keeps a shared conversation's reads and subscription on its proven route", async () => {
	const pinned = routeAuthority();
	let moved = false;
	const invokeCommand = vi.fn(
		async (command: string, args: Record<string, unknown>) => {
			expect(args.route).toEqual({ kind: "exact", authority: pinned });
			if (moved)
				throw {
					code: "backend_transport_authority_changed",
					message: "changed",
				};
			if (command === "dure_backend_subscribe")
				return envelope({ read: read() });
			return envelope(
				args.operation === "agent_conversation.inspect"
					? { binding: read().page.binding }
					: { read: read() },
			);
		},
	);
	const client = createDureAgentConversationClient({
		routeAuthority: pinned,
		invokeCommand,
		channelFactory: () => ({ onmessage: () => {} }),
		subscriptionId: () => "shared-subscription",
	});
	await client.inspect("agent-1");
	const request = {
		schemaVersion: 1 as const,
		interactionSessionId: "interaction-1",
		direction: "tail" as const,
		cursor: null,
		limit: 100,
	};
	await client.read(request);
	await client.subscribe(request, () => {});
	moved = true;
	await expect(client.inspect("agent-1")).rejects.toMatchObject({
		failure: { kind: "authority_changed" },
	});
	await expect(client.read(request)).rejects.toMatchObject({
		failure: { kind: "authority_changed" },
	});
	await expect(client.subscribe(request, () => {})).rejects.toMatchObject({
		failure: { kind: "authority_changed" },
	});
});
