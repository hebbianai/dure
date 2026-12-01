import { readFileSync } from "node:fs";
import { create, toBinary } from "@bufbuild/protobuf";
import { BinaryWriter, WireType } from "@bufbuild/protobuf/wire";
import { describe, expect, it } from "vitest";
import {
	AgentPromptInputIntentSchema,
	BellEventSchema,
	BufferId,
	CellStyleSchema,
	CursorShape,
	CursorStateSchema,
	DraftResolution,
	DraftResolutionInputIntentSchema,
	ExistingConversationPromptTargetSchema,
	FreshAgentPromptTargetSchema,
	GraphemeSchema,
	InputIntentSchema,
	InputModesSchema,
	InputOutputTimingSchema,
	InputReceiptSchema,
	InputRefusalReason,
	InputRefusedSchema,
	InputWrittenToPtySchema,
	MouseEncoding,
	MouseTrackingMode,
	PasteInputIntentSchema,
	RowTermination,
	ScrollRowsSchema,
	TerminalColorOverridesSchema,
	TerminalEventSchema,
	TerminalRowSchema,
	TerminalStateRecordSchema,
	TerminalTablesSchema,
	TextInputIntentSchema,
	UnderlineKind,
	UnicodeWidthProfileSchema,
	ViewportAnchorStatus,
	ViewportFrameSchema,
	ViewportIntentSchema,
	WheelAppliedToViewportSchema,
	WheelReceiptSchema,
} from "../../../contracts/terminalStateProtocol";
import {
	decodeTerminalStateRecord,
	encodeTerminalStateRecord,
	TerminalStateProtocolError,
} from "./terminalStateProtocol";

const PREVIOUS_RELEASE_RECORD = protocolFile(
	"compat/previous/terminal-state-v1.bin",
);
/** Envelope kind byte and oneof field of each retired replica and
 * history-paging record: snapshot, mutation, history page, snapshot part and
 * history request. */
const RETIRED_RECORDS = [
	[1, 10],
	[2, 11],
	[3, 12],
	[6, 15],
	[7, 16],
] as const;

function bellRecord() {
	return create(TerminalStateRecordSchema, {
		schemaMinor: 4,
		terminalEpoch: "typed-records",
		throughOutputSeq: 17n,
		stateRevision: 9n,
		body: {
			case: "event",
			value: create(TerminalEventSchema, {
				eventId: 1n,
				event: { case: "bell", value: create(BellEventSchema) },
			}),
		},
	});
}

describe("TerminalSurface binary protocol", () => {
	it("preserves content-free decode cause and still accepts a later valid record", () => {
		const valid = encodeTerminalStateRecord(1n, bellRecord());
		const corrupt = valid.slice(0, 21);
		new DataView(corrupt.buffer).setUint32(8, 1, true);
		corrupt[20] = 0x80;
		try {
			decodeTerminalStateRecord(corrupt);
			expect.fail("Truncated protobuf was accepted");
		} catch (cause) {
			expect(cause).toMatchObject({
				code: "invalid_protobuf",
				decodeDiagnostic: { stage: "record", causeType: "RangeError" },
			});
		}
		expect(decodeTerminalStateRecord(valid).record.body.case).toBe("event");
	});

	it("decodes the record the previous release emitted and re-encodes it exactly", () => {
		const decoded = decodeTerminalStateRecord(PREVIOUS_RELEASE_RECORD);
		expect(decoded.metadata).toEqual({
			protocolMinor: 5,
			recordId: 41n,
			kind: "viewport_frame_part",
		});
		expect(encodeTerminalStateRecord(41n, decoded.record)).toEqual(
			PREVIOUS_RELEASE_RECORD,
		);
	});

	it("rejects retired replica and history records instead of downgrading", () => {
		for (const [kind, bodyField] of RETIRED_RECORDS) {
			expectProtocolError(
				() => decodeTerminalStateRecord(retiredRecord(kind, bodyField)),
				"invalid_record",
			);
			const bell = encodeTerminalStateRecord(1n, bellRecord());
			bell[6] = kind;
			expectProtocolError(
				() => decodeTerminalStateRecord(bell),
				"invalid_envelope",
			);
		}
	});

	it("uses a direct binary envelope and tolerates additive unknown fields", () => {
		const encoded = encodeTerminalStateRecord(1n, bellRecord());
		expect(new TextDecoder().decode(encoded.subarray(0, 4))).toBe("TSPB");
		expect(encoded.includes("{".charCodeAt(0))).toBe(false);

		const extended = new Uint8Array(encoded.byteLength + 3);
		extended.set(encoded);
		extended.set([0x98, 0x06, 0x07], encoded.byteLength); // field 99, varint 7
		new DataView(extended.buffer).setUint32(
			8,
			encoded.byteLength - 20 + 3,
			true,
		);

		expect(decodeTerminalStateRecord(extended).record.stateRevision).toBe(9n);
	});

	it("rejects semantic cap violations before encoding", () => {
		const oversized = create(TerminalStateRecordSchema, {
			...bellRecord(),
			terminalEpoch: "x".repeat(129),
		});

		try {
			encodeTerminalStateRecord(1n, oversized);
			expect.fail("oversized terminal epoch was accepted");
		} catch (error) {
			expect(error).toBeInstanceOf(TerminalStateProtocolError);
			expect((error as TerminalStateProtocolError).code).toBe("invalid_record");
		}
	});

	it("rejects a peer-declared oversized payload before protobuf decode", () => {
		const header = encodeTerminalStateRecord(1n, bellRecord()).slice(0, 20);
		new DataView(header.buffer).setUint32(8, 1024 * 1024 + 1, true);

		expectProtocolError(
			() => decodeTerminalStateRecord(header),
			"frame_too_large",
		);
	});

	it("round-trips typed terminal events and input intents as distinct records", () => {
		const base = {
			schemaMinor: 2,
			terminalEpoch: "typed-records",
			throughOutputSeq: 17n,
			stateRevision: 9n,
		};
		const event = create(TerminalStateRecordSchema, {
			...base,
			body: {
				case: "event",
				value: create(TerminalEventSchema, {
					eventId: 1n,
					event: { case: "bell", value: create(BellEventSchema) },
				}),
			},
		});
		const input = create(TerminalStateRecordSchema, {
			...base,
			body: {
				case: "inputIntent",
				value: create(InputIntentSchema, {
					intent: {
						case: "text",
						value: create(TextInputIntentSchema, {
							utf8: new TextEncoder().encode("계"),
						}),
					},
				}),
			},
		});

		expect(
			decodeTerminalStateRecord(encodeTerminalStateRecord(1n, event)).metadata
				.kind,
		).toBe("event");
		expect(
			decodeTerminalStateRecord(encodeTerminalStateRecord(2n, input)).metadata
				.kind,
		).toBe("input_intent");
	});

	it("round-trips complete viewport frames and ordered viewport intents", () => {
		const fence = {
			schemaMinor: 3,
			terminalEpoch: "viewport-terminal",
			throughOutputSeq: 7n,
			stateRevision: 5n,
		};
		const frame = create(TerminalStateRecordSchema, {
			...fence,
			body: {
				case: "viewportFrame",
				value: create(ViewportFrameSchema, {
					projectionRevision: 1n,
					canonicalColumns: 80,
					viewportRows: 1,
					activeBuffer: BufferId.NORMAL,
					rows: [
						create(TerminalRowSchema, {
							rowId: 1n,
							logicalLineId: 1n,
							logicalCellSpan: 1,
							termination: RowTermination.HARD_BREAK,
							cells: [{ graphemeIndex: 0, styleIndex: 0 }],
						}),
					],
					tables: create(TerminalTablesSchema, {
						graphemes: [create(GraphemeSchema, { text: "x", displayWidth: 1 })],
						styles: [
							create(CellStyleSchema, { underline: UnderlineKind.NONE }),
						],
					}),
					cursor: create(CursorStateSchema, {
						visible: true,
						shape: CursorShape.BLOCK,
					}),
					inputModes: create(InputModesSchema, {
						mouseTracking: MouseTrackingMode.NONE,
						mouseEncoding: MouseEncoding.DEFAULT,
					}),
					colorOverrides: create(TerminalColorOverridesSchema),
					unicodeWidth: create(UnicodeWidthProfileSchema, {
						unicodeVersion: "15.1.0",
						ambiguousWidth: 1,
						emojiWidth: 2,
					}),
					followTail: true,
					appliedIntentSeq: 1n,
					anchorStatus: ViewportAnchorStatus.FOLLOW_TAIL,
					rowsFromTail: 0n,
					inputOutputTiming: create(InputOutputTimingSchema, {
						inputBaselineOutputSequence: 6n,
						firstOutputSequence: 7n,
						inputToOutputMicros: 4_200n,
						outputToProjectionStartMicros: 1_500n,
						inputRecordId: 8n,
					}),
				}),
			},
		});
		const intent = create(TerminalStateRecordSchema, {
			...fence,
			body: {
				case: "viewportIntent",
				value: create(ViewportIntentSchema, {
					observedProjectionRevision: 1n,
					intentSeq: 2n,
					intent: {
						case: "scrollRows",
						value: create(ScrollRowsSchema, { rows: 3 }),
					},
				}),
			},
		});

		const decodedFrame = decodeTerminalStateRecord(
			encodeTerminalStateRecord(8n, frame),
		);
		expect(decodedFrame.metadata.kind).toBe("viewport_frame");
		expect(
			decodedFrame.record.body.case === "viewportFrame"
				? decodedFrame.record.body.value.inputOutputTiming
				: undefined,
		).toMatchObject({
			inputBaselineOutputSequence: 6n,
			firstOutputSequence: 7n,
			inputToOutputMicros: 4_200n,
			outputToProjectionStartMicros: 1_500n,
			inputRecordId: 8n,
		});
		if (
			frame.body.case !== "viewportFrame" ||
			!frame.body.value.inputOutputTiming
		) {
			throw new Error("viewport timing fixture is missing");
		}
		frame.body.value.inputOutputTiming.firstOutputSequence = 8n;
		expect(() => encodeTerminalStateRecord(8n, frame)).toThrowError(
			/viewport input\/output timing exceeds its output high-water/,
		);
		frame.body.value.inputOutputTiming.firstOutputSequence = 7n;
		frame.body.value.inputOutputTiming.inputRecordId = 0n;
		expect(() => encodeTerminalStateRecord(8n, frame)).toThrowError(
			/viewport input\/output timing record ID is missing/,
		);
		expect(
			decodeTerminalStateRecord(encodeTerminalStateRecord(9n, intent)).metadata
				.kind,
		).toBe("viewport_intent");
	});

	it("accepts an InputIntent without a controller lease receipt", () => {
		const input = create(TerminalStateRecordSchema, {
			schemaMinor: 2,
			terminalEpoch: "typed-records",
			throughOutputSeq: 17n,
			stateRevision: 9n,
			body: {
				case: "inputIntent",
				value: create(InputIntentSchema, {
					intent: {
						case: "text",
						value: create(TextInputIntentSchema, {
							utf8: new TextEncoder().encode("계"),
						}),
					},
				}),
			},
		});

		expect(() => encodeTerminalStateRecord(2n, input)).not.toThrow();
	});

	it("carries the person's draft resolution and its draft-changed refusal", () => {
		const intent = (revision: bigint, resolution: DraftResolution) =>
			create(TerminalStateRecordSchema, {
				schemaMinor: 4,
				terminalEpoch: "draft",
				throughOutputSeq: 0n,
				stateRevision: 1n,
				body: {
					case: "inputIntent",
					value: create(InputIntentSchema, {
						intent: {
							case: "draftResolution",
							value: create(DraftResolutionInputIntentSchema, {
								expectedDraftRevision: revision,
								resolution,
							}),
						},
					}),
				},
			});
		expect(() =>
			encodeTerminalStateRecord(3n, intent(7n, DraftResolution.CLEAR)),
		).not.toThrow();
		expect(() =>
			encodeTerminalStateRecord(3n, intent(0n, DraftResolution.SUBMIT)),
		).toThrow(/draft resolution revision must be nonzero/);
		expect(() =>
			encodeTerminalStateRecord(3n, intent(7n, DraftResolution.UNSPECIFIED)),
		).toThrow(/draft resolution is unspecified or unknown/);

		const refused = create(TerminalStateRecordSchema, {
			schemaMinor: 4,
			terminalEpoch: "draft",
			throughOutputSeq: 0n,
			stateRevision: 1n,
			body: {
				case: "inputReceipt",
				value: create(InputReceiptSchema, {
					inReplyToRecordId: 3n,
					outcome: {
						case: "refused",
						value: create(InputRefusedSchema, {
							reason: InputRefusalReason.DRAFT_CHANGED,
						}),
					},
				}),
			},
		});
		const decoded = decodeTerminalStateRecord(
			encodeTerminalStateRecord(3n, refused),
		).record;
		expect(
			decoded.body.case === "inputReceipt" &&
				decoded.body.value.outcome.case === "refused"
				? decoded.body.value.outcome.value.reason
				: undefined,
		).toBe(InputRefusalReason.DRAFT_CHANGED);
	});

	it("preserves exact input write baselines within the receipt high-water", () => {
		const receipt = create(TerminalStateRecordSchema, {
			schemaMinor: 4,
			terminalEpoch: "input-baseline",
			throughOutputSeq: 0n,
			stateRevision: 1n,
			body: {
				case: "inputReceipt",
				value: create(InputReceiptSchema, {
					inReplyToRecordId: 17n,
					outcome: {
						case: "writtenToPty",
						value: create(InputWrittenToPtySchema, {
							inputBaselineOutputSequence: 0n,
						}),
					},
				}),
			},
		});
		const decoded = decodeTerminalStateRecord(
			encodeTerminalStateRecord(17n, receipt),
		).record;
		expect(
			decoded.body.case === "inputReceipt" &&
				decoded.body.value.outcome.case === "writtenToPty"
				? decoded.body.value.outcome.value.inputBaselineOutputSequence
				: undefined,
		).toBe(0n);

		if (
			receipt.body.case !== "inputReceipt" ||
			receipt.body.value.outcome.case !== "writtenToPty"
		) {
			throw new Error("input receipt fixture is missing");
		}
		receipt.body.value.outcome.value.inputBaselineOutputSequence = undefined;
		expect(() => encodeTerminalStateRecord(17n, receipt)).not.toThrow();
		receipt.body.value.outcome.value.inputBaselineOutputSequence = 1n;
		expect(() => encodeTerminalStateRecord(17n, receipt)).toThrow(
			/input receipt write baseline exceeds its output high-water/,
		);
		receipt.body.value.outcome.value.inputBaselineOutputSequence = -1n;
		expect(() => encodeTerminalStateRecord(17n, receipt)).toThrow(
			/input receipt write baseline is not a uint64/,
		);
	});

	it("rejects wheel receipts below the additive wheel minor", () => {
		const receipt = create(TerminalStateRecordSchema, {
			schemaMinor: 4,
			terminalEpoch: "typed-records",
			throughOutputSeq: 17n,
			stateRevision: 9n,
			body: {
				case: "wheelReceipt",
				value: create(WheelReceiptSchema, {
					inReplyToRecordId: 8n,
					outcome: {
						case: "appliedToViewport",
						value: create(WheelAppliedToViewportSchema, {
							appliedIntentSeq: 3n,
						}),
					},
				}),
			},
		});

		expect(() => encodeTerminalStateRecord(2n, receipt)).toThrow(
			/wheel protocol minor/,
		);
	});

	it("uses the Host wheel receipt record kind", () => {
		const receipt = create(TerminalStateRecordSchema, {
			schemaMinor: 5,
			terminalEpoch: "typed-records",
			throughOutputSeq: 17n,
			stateRevision: 9n,
			body: {
				case: "wheelReceipt",
				value: create(WheelReceiptSchema, {
					inReplyToRecordId: 8n,
					outcome: {
						case: "appliedToViewport",
						value: create(WheelAppliedToViewportSchema, {
							appliedIntentSeq: 3n,
						}),
					},
				}),
			},
		});

		const encoded = encodeTerminalStateRecord(8n, receipt);
		expect(encoded[6]).toBe(13);
		expect(decodeTerminalStateRecord(encoded).metadata.kind).toBe(
			"wheel_receipt",
		);
	});

	it("validates targeted agent prompts and their correlated runtime revision", () => {
		const prompt = create(TerminalStateRecordSchema, {
			schemaMinor: 4,
			terminalEpoch: "current-epoch",
			stateRevision: 1n,
			body: {
				case: "inputIntent",
				value: create(InputIntentSchema, {
					intent: {
						case: "agentPrompt",
						value: create(AgentPromptInputIntentSchema, {
							utf8: new TextEncoder().encode("ship it"),
							target: {
								case: "freshAgent",
								value: create(FreshAgentPromptTargetSchema),
							},
						}),
					},
				}),
			},
		});
		expect(() => encodeTerminalStateRecord(1n, prompt)).not.toThrow();

		const existing =
			prompt.body.case === "inputIntent"
				? create(TerminalStateRecordSchema, {
						...prompt,
						body: {
							case: "inputIntent",
							value: create(InputIntentSchema, {
								intent: {
									case: "agentPrompt",
									value: create(AgentPromptInputIntentSchema, {
										utf8: new TextEncoder().encode("continue"),
										admissionWaitMs: 1,
										target: {
											case: "existingConversation",
											value: create(ExistingConversationPromptTargetSchema, {
												expectedProviderId: "codex",
												expectedConversationId: "conversation-1",
											}),
										},
									}),
								},
							}),
						},
					})
				: prompt;
		expect(() => encodeTerminalStateRecord(2n, existing)).toThrow(
			/existing conversation prompt cannot wait/,
		);

		const receipt = create(TerminalStateRecordSchema, {
			schemaMinor: 4,
			terminalEpoch: "current-epoch",
			throughOutputSeq: 7n,
			stateRevision: 1n,
			body: {
				case: "inputReceipt",
				value: create(InputReceiptSchema, {
					inReplyToRecordId: 9n,
					outcome: {
						case: "writtenToPty",
						value: create(InputWrittenToPtySchema, {
							inputBaselineOutputSequence: 7n,
							agentRuntimeRevision: 3n,
						}),
					},
				}),
			},
		});
		expect(() => encodeTerminalStateRecord(9n, receipt)).not.toThrow();
	});

	it("does not let clients select bracketed-paste encoding", () => {
		const utf8 = new TextEncoder().encode("paste");
		const plain = create(PasteInputIntentSchema, { utf8 });
		const clientSelected = create(PasteInputIntentSchema, {
			utf8,
			...({ bracketed: true } as Record<string, unknown>),
		});

		expect(toBinary(PasteInputIntentSchema, clientSelected)).toEqual(
			toBinary(PasteInputIntentSchema, plain),
		);
	});
});

function protocolFile(relative: string): Uint8Array {
	return new Uint8Array(
		readFileSync(
			new URL(
				`../../../../hmux/crates/terminal-state-protocol/${relative}`,
				import.meta.url,
			),
		),
	);
}

/** The envelope an old peer sent: a valid record fence whose only body is an
 * empty message in a retired oneof field. */
function retiredRecord(kind: number, bodyField: number): Uint8Array {
	const fence = toBinary(
		TerminalStateRecordSchema,
		create(TerminalStateRecordSchema, {
			schemaMinor: 4,
			terminalEpoch: "retired-records",
			throughOutputSeq: 1n,
			stateRevision: 1n,
		}),
	);
	const body = new BinaryWriter()
		.tag(bodyField, WireType.LengthDelimited)
		.bytes(new Uint8Array())
		.finish();
	const envelope = new Uint8Array(20 + fence.byteLength + body.byteLength);
	envelope.set([0x54, 0x53, 0x50, 0x42, 1, 4, kind, 0]);
	const view = new DataView(envelope.buffer);
	view.setUint32(8, fence.byteLength + body.byteLength, true);
	view.setBigUint64(12, 1n, true);
	envelope.set(fence, 20);
	envelope.set(body, 20 + fence.byteLength);
	return envelope;
}

function expectProtocolError(
	action: () => unknown,
	code: TerminalStateProtocolError["code"],
): void {
	try {
		action();
		expect.fail(`terminal state protocol error ${code} was not raised`);
	} catch (error) {
		expect(error).toBeInstanceOf(TerminalStateProtocolError);
		expect((error as TerminalStateProtocolError).code).toBe(code);
	}
}
