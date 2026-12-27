//! The Host's own Enter for a sender whose Enter the program never read, a
//! fresh brief's (#2360) or that of a message left on the line (#4487): one
//! Enter and never the text, written only while the text still waits on that
//! Enter alone.
use super::*;
use std::time::{Duration, Instant};

const IDLE: &[u8] = b"\x1b]7501;state=idle:app=claude-code\x07";
/// Past any wait the Host makes before it claims the brief's Enter.
const LATER: Duration = Duration::from_secs(30);

fn write(
    host: &mut SessionHost,
    scanner: &mut SubmitScanner,
    input: PtyInput<'_>,
    admission: InputAdmission,
    writes: &mut Vec<Vec<u8>>,
) -> InputTransactionOutcome {
    apply_input_transaction(
        host,
        &fence(),
        scanner,
        input,
        ControllerInputEffect::DraftCapable,
        admission,
        |bytes| {
            writes.push(bytes.to_vec());
            PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
        },
    )
    .unwrap()
    .outcome
}

fn writes_the_hosts_enter(
    host: &mut SessionHost,
    scanner: &mut SubmitScanner,
    writes: &mut Vec<Vec<u8>>,
) -> InputTransactionOutcome {
    let enter = crate::resubmit::enter();
    write(
        host,
        scanner,
        PtyInput::Structured(&enter),
        InputAdmission::Resubmit,
        writes,
    )
}

/// The brief reached a provider that reported itself ready before its
/// prompt took keys; the prompt then came up at rest.
fn brief_before_the_prompt() -> (SessionHost, SubmitScanner) {
    let mut host = ready_host(false);
    let mut scanner = SubmitScanner::default();
    let brief = fresh_prompt(b"ship it");
    let mut writes = Vec::new();
    assert_eq!(
        write(
            &mut host,
            &mut scanner,
            PtyInput::Structured(&brief),
            admission(&brief),
            &mut writes,
        ),
        InputTransactionOutcome::Written
    );
    assert_eq!(writes, [b"ship it\r".to_vec()]);
    host.ingest_output(&fence(), IDLE).unwrap();
    (host, scanner)
}

#[test]
fn the_hosts_enter_for_a_brief_is_one_enter_written_once() {
    let (mut host, mut scanner) = brief_before_the_prompt();
    let mut writes = Vec::new();
    assert_eq!(
        writes_the_hosts_enter(&mut host, &mut scanner, &mut writes),
        InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged),
        "nothing is written before the Host claims it"
    );
    assert!(
        host.claim_resubmit(&fence(), Instant::now() + LATER)
            .unwrap()
    );
    assert_eq!(
        writes_the_hosts_enter(&mut host, &mut scanner, &mut writes),
        InputTransactionOutcome::Written
    );
    assert_eq!(writes, [b"\r".to_vec()]);
    assert_eq!(
        writes_the_hosts_enter(&mut host, &mut scanner, &mut writes),
        InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged)
    );
    assert!(
        !host
            .claim_resubmit(&fence(), Instant::now() + 2 * LATER)
            .unwrap()
    );
    assert_eq!(
        writes,
        [b"\r".to_vec()],
        "the brief's Enter is written once"
    );
}

#[test]
fn the_persons_key_after_the_claim_keeps_the_hosts_enter_out() {
    let (mut host, mut scanner) = brief_before_the_prompt();
    assert!(
        host.claim_resubmit(&fence(), Instant::now() + LATER)
            .unwrap()
    );
    let mut writes = Vec::new();
    assert_eq!(
        write(
            &mut host,
            &mut scanner,
            PtyInput::Bytes(b" now"),
            InputAdmission::Ordinary,
            &mut writes,
        ),
        InputTransactionOutcome::Written
    );
    assert_eq!(
        writes_the_hosts_enter(&mut host, &mut scanner, &mut writes),
        InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged)
    );
    assert_eq!(writes, [b" now".to_vec()]);
}
