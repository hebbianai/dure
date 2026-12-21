#![cfg(feature = "external-proof")]

use sha2::{Digest, Sha256};
use terminal_core_ghostty::{Core, Format};

#[test]
fn formatting_preserves_history_styles_modes_and_fresh_mutations() {
    let mut core = Core::new(40, 6, 256).unwrap();
    let phases: [&[u8]; 5] = [
        b"",
        "old history\r\n\x1b[31mred 한e\u{301}👩‍💻\x1b[0m\r\n\x1b]8;;https://example.invalid\x1b\\link\x1b]8;;\x1b\\\r\n3\r\n4\r\n5\r\n6\r\n7".as_bytes(),
        b"\x1b[?1049h\x1b[?1h\x1b[?2004h\x1b[?25l\x1b[2;3Halternate",
        b"\x1b[?1049l\r\nlatest mutation",
        b"\x1b[2J\x1b[Hfresh",
    ];
    // Captured from the formatter for the pinned Ghostty revision: the plain
    // text of the screen (`link\n3\n4\n5\n6\n7` in the second phase), and
    // the styled transcript with the terminal's state.
    let expected = [
        [
            (
                0,
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            ),
            (
                41,
                "a9c8971fd1d5eb6888d4a860d7e4b284d288b5e33bf460b55cbaa9414937dcab",
            ),
        ],
        [
            (
                14,
                "981e283076e2f7723ff4792623538156d224b4f2871820c98c020f734dd72396",
            ),
            (
                113,
                "d9b3da2a31d3b1b8668dec1b48b62a8292b0e726c3e728b2eff9a08766ab8130",
            ),
        ],
        [
            (
                12,
                "350a686df6d9ff09b282c6db69567d757dcb9cd37bcd1d1b184dcf00878cdf30",
            ),
            (
                82,
                "f7248dc0feb720e534a79ef9244c8dde346876ed975b7aba048e933b0d16aa96",
            ),
        ],
        [
            (
                25,
                "855f0a9d0793601ed86d6f9e73b4631c670139ed50039594b4399ee4c48f1b14",
            ),
            (
                150,
                "3899470572356dc219c594eee388c0c81d1dbf73beb343ae90879b73876bde2f",
            ),
        ],
        [
            (
                5,
                "d098ab5e44b9aabb755f76d806598f43573c662b35e4a2eab1e312ec9ad195e2",
            ),
            (
                124,
                "9fb0fdccec9f8354f294d51ae290140c28975e88b63745612d1ed713d32a6f3a",
            ),
        ],
    ];
    let mut actual = Vec::new();
    for input in phases {
        core.write(input).unwrap();
        actual.push([Format::PlainActive, Format::StyledVt].map(|format| {
            let first = core.format(format).unwrap();
            assert_eq!(first, core.format(format).unwrap(), "{format:?}");
            (first.len(), format!("{:x}", Sha256::digest(&first)))
        }));
    }
    // The whole table, so one run shows every phase that changed.
    let expected = expected
        .map(|phase| phase.map(|(length, digest)| (length, digest.to_owned())))
        .to_vec();
    assert_eq!(actual, expected);
}
