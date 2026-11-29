//! Records built from the checked-in fixtures, shared by the contract tests.

use terminal_state_protocol::{
    TerminalStateRecord, ViewportFrame, ViewportFrameAssembler, ViewportFrameAssembly,
    decode_record, terminal_state_record,
};

pub const VIEWPORT_PART_0: &[u8] =
    include_bytes!("../../fixtures/terminal-viewport-frame-part-0-v1.bin");
pub const VIEWPORT_PART_1: &[u8] =
    include_bytes!("../../fixtures/terminal-viewport-frame-part-1-v1.bin");
/// The frozen record the previous release emitted; current types must decode
/// and re-encode it exactly.
pub const PREVIOUS: &[u8] = include_bytes!("../../compat/previous/terminal-state-v1.bin");

/// The complete viewport frame record the two fixture parts assemble into.
pub fn viewport_frame_record() -> TerminalStateRecord {
    let mut assembler = ViewportFrameAssembler::default();
    assert_eq!(
        assembler.push_downstream(decode_record(VIEWPORT_PART_0).unwrap()),
        ViewportFrameAssembly::Pending
    );
    let ViewportFrameAssembly::Complete(complete) =
        assembler.push_downstream(decode_record(VIEWPORT_PART_1).unwrap())
    else {
        panic!("viewport fixture did not assemble atomically");
    };
    complete.record
}

pub fn frame_mut(record: &mut TerminalStateRecord) -> &mut ViewportFrame {
    let Some(terminal_state_record::Body::ViewportFrame(frame)) = record.body.as_mut() else {
        panic!("record body is not a viewport frame");
    };
    frame
}
