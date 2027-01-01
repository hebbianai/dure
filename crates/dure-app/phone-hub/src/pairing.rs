//! 책상에서 폰에게 건네는 것.
//!
//! # 왜 `hmux-pair:` 가 아닌가
//!
//! A similar name is not the same thing. `hmux-pair:1` holds an SSH server's
//! address and host key, and `hmux-pair:2` the same sealed in a code: both
//! assume sshd at the other end. Here there is none. The phone reaches the hub
//! over TLS through the relay, and trust starts from the certificate's
//! fingerprint, not a host key.
//!
//! 게다가 `hmux-client::offline_pairing` 의 주석은 `hmux-pair:3` 을 **그 방식의
//! 다음 매개변수 집합**을 위해 이미 예약해 두었다. 거기에 다른 전송을 끼워
//! 넣으면 판 번호가 두 가지를 뜻하게 된다.
//!
//! 그래서 다른 이름공간이다: `dure-hub:1`. 폰은 접두만 보고 어느 길로 갈지
//! 정할 수 있다.
//!
//! # 왜 base64(JSON) 한 덩이인가
//!
//! 지문은 `SHA256:<표준 base64>` 라 `+` 와 `/` 를 담는다. 질의 문자열에 그대로
//! 넣으면 `+` 를 공백으로 읽는 파서가 있고, 그때 폰은 **형식은 맞고 값이 틀린**
//! 지문을 고정한다 — 붙지 않는 것으로 끝나면 다행이고, 파서가 관대하면 아무
//! 기계나 받아들이는 쪽으로 틀어진다. 한 덩이로 감싸면 그 부류가 통째로 사라진다.
//!
//! 나중에 항목이 늘어나는 것도 값싸진다: JSON 에 필드를 더하면 되고, 옛 폰은
//! 모르는 필드를 무시한다.

// QR 이 나르는 문서와 그 검사는 `dure-hub-protocol` 이 소유한다. 이 페이로드는
// **폰이 읽으려고** 존재하므로 쓰는 쪽과 읽는 쪽이 한 정의를 봐야 한다. 여기
// 남는 것은 켜져 있는 허브에서 그 문서를 만드는 일뿐.
pub use dure_hub_protocol::offer::{
    HOST_PAIRING_FIELDS, HostMachine, HostPairing, HubOffer, OfferError, OfferGrant, decode,
    encode, is_fingerprint, is_hub_offer,
};

const RELAY_ONLY_ENDPOINT: &str = "computer.invalid:0";

/// The code of this computer's hub, which registered with `relay`
/// (`(endpoint, server_id)`), for `grant`. A code is drawn only once the hub
/// has registered: a phone reaches the hub nowhere else.
///
/// A phone uses the host only as the TLS server name. Only a one-time
/// code may omit the SSH invitation and its address together.
#[must_use]
pub fn offer_for(
    invitation: Option<(&str, &str)>,
    fingerprint: &str,
    grant: OfferGrant,
    box_label: &str,
    relay: (&str, &str),
) -> HubOffer {
    let (relay_endpoint, server_id) = relay;
    HubOffer {
        // No phone dials it: the hub listens nowhere but at the relay.
        endpoint: invitation.map_or_else(
            || RELAY_ONLY_ENDPOINT.to_owned(),
            |(address, _)| format!("{address}:0"),
        ),
        fingerprint: fingerprint.to_string(),
        grant,
        box_label: box_label.to_string(),
        relay_endpoint: Some(relay_endpoint.to_string()),
        server_id: Some(server_id.to_string()),
        server_key_v1: false,
        direct_pairing_payload: invitation.map(|(_, payload)| payload.to_owned()),
        host: HostPairing::default(),
    }
}

/// The code of a full Host's own hub (#2247), which registered with `relay`:
/// an offer as a computer's, with the `account` the hub runs as, as the
/// computer that shows it checked it, and that computer's own hub, if it has
/// one, by its certificate (`drawn_by`). It invites the phone to no server
/// over SSH: the phone reaches that Host through this hub.
#[must_use]
pub fn offer_for_host(
    address: &str,
    fingerprint: &str,
    grant: OfferGrant,
    label: &str,
    relay: (&str, &str),
    account: HostMachine,
    drawn_by: Option<String>,
) -> HubOffer {
    let (relay_endpoint, server_id) = relay;
    HubOffer {
        // No phone dials it: the hub listens nowhere but at the relay.
        endpoint: format!("{address}:0"),
        fingerprint: fingerprint.to_string(),
        grant,
        box_label: label.to_string(),
        relay_endpoint: Some(relay_endpoint.to_string()),
        server_id: Some(server_id.to_string()),
        server_key_v1: false,
        direct_pairing_payload: None,
        host: HostPairing {
            field_version: Some(HOST_PAIRING_FIELDS),
            machine: Some(account),
            drawn_by,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::{load_or_create_certificate, mint_token};

    fn direct_pairing() -> &'static str {
        "hmux-pair:1?a=192.168.0.7&p=47821&t=dGVzdC10b2tlbi12YWx1ZS1oZXJlLTMyLWJ5dGVz&k=ssh-ed25519&f=abcdEFGH-_1234abcdEFGH-_1234abcdEFGH-_123&e=1800000000000"
    }

    fn offer() -> HubOffer {
        HubOffer {
            endpoint: "192.168.0.7:47823".into(),
            fingerprint: format!("SHA256:{}", "A".repeat(43)),
            grant: OfferGrant::Token("B".repeat(43)),
            box_label: "내 노트북".into(),
            relay_endpoint: Some("relay.example:8787".into()),
            server_id: Some("server-1".into()),
            server_key_v1: false,
            direct_pairing_payload: Some(direct_pairing().into()),
            host: HostPairing::default(),
        }
    }

    /// A Host's code is read as one: it names the account its hub runs as and
    /// the computer that drew it, and invites the phone to no server over SSH.
    #[test]
    fn a_host_s_code_names_its_account_and_no_server_invitation() {
        let account = HostMachine {
            user: "dure_runner".into(),
            host_key_fingerprints: vec![format!("SHA256:{}", "K".repeat(43))],
        };
        let offer = offer_for_host(
            "build.example.test",
            &format!("SHA256:{}", "A".repeat(43)),
            OfferGrant::Secret("S".repeat(43)),
            "Build box",
            ("relay.example:8787", "server-1"),
            account.clone(),
            None,
        );
        let encoded = encode(&offer);
        assert!(encoded.starts_with("dure-hub:5?"));
        let read = decode(&encoded).expect("the phone reads it");
        assert_eq!(read, offer);
        assert_eq!(read.host.machine, Some(account));
        assert_eq!(read.direct_pairing_payload, None);
    }

    #[test]
    fn what_the_laptop_shows_is_what_the_phone_reads() {
        let round_tripped = decode(&encode(&offer())).expect("읽힌다");

        assert_eq!(round_tripped, offer());
    }

    #[test]
    fn a_relay_only_code_names_no_network_interface() {
        let made = offer_for(
            None,
            &offer().fingerprint,
            OfferGrant::Secret("S".repeat(43)),
            "Studio",
            ("relay.example:8787", "server-1"),
        );
        let read = decode(&encode(&made)).expect("the phone reads a relay-only code");
        assert_eq!(read.endpoint, "computer.invalid:0");
        assert!(read.direct_pairing_payload.is_none());
    }

    /// 진짜 인증서의 지문이 통과해야 한다. 손으로 만든 픽스처만 시험하면
    /// `is_fingerprint` 가 실제 값과 어긋나도 알 수 없다.
    #[test]
    fn a_real_certificate_fingerprint_passes_validation() {
        let root = tempfile::tempdir().unwrap();
        let certificate = load_or_create_certificate(root.path()).unwrap();
        let device = mint_token("phone".into(), "폰".into()).unwrap();

        let made = offer_for(
            Some(("192.168.0.7", direct_pairing())),
            &certificate.fingerprint(),
            OfferGrant::Token(device.token.clone()),
            "내 노트북",
            ("relay.example:8787", "server-1"),
        );

        let read = decode(&encode(&made)).expect("진짜 지문이 통과해야 한다");
        assert_eq!(read.fingerprint, certificate.fingerprint());
        assert_eq!(read.grant, OfferGrant::Token(device.token));
        assert_eq!(read.endpoint, "192.168.0.7:0");
        assert_eq!(read.relay_endpoint.as_deref(), Some("relay.example:8787"));
        assert_eq!(read.server_id.as_deref(), Some("server-1"));
    }

    /// 잘못된 QR 을 스캔하는 것은 흔하다. 그때 "형식이 틀렸다" 는 사람을 어디로도
    /// 보내지 않는다.
    #[test]
    fn an_ssh_pairing_code_says_which_flow_it_belongs_to() {
        for ssh in [
            "hmux-pair:1?a=10.0.0.1&p=22&t=x&k=y&f=z&e=1",
            "hmux-pair:2?s=abc&c=def",
        ] {
            let error = decode(ssh).unwrap_err();
            assert_eq!(error, OfferError::SshPairing, "{ssh}");
            assert!(error.to_string().contains("SSH"), "{error}");
        }
    }

    #[test]
    fn something_else_entirely_is_not_an_offer() {
        for other in ["", "hello", "https://example.com"] {
            assert_eq!(
                decode(other).unwrap_err(),
                OfferError::NotAnOffer,
                "{other}"
            );
        }
    }

    /// 아직 오지 않은 판의 QR 을 스캔한 앱은 "이 앱의 코드가 아니다" 가 아니라
    /// "앱이 낡았다" 를 말해야 한다 — 전자는 사용자를 QR 을 다시 만들러 보낸다.
    ///
    /// 이 빌드가 읽는 판(1, 2, 3, 4, 5)이 늘 때마다 여기 숫자도 올라간다. 그게 의도다:
    /// 판을 더하면서 이 시험을 보게 되고, 그때 "옛 앱에게 무엇으로 보이는가" 를
    /// 다시 생각하게 된다.
    #[test]
    fn a_newer_payload_version_says_the_app_is_old_rather_than_the_code_wrong() {
        assert_eq!(
            decode("dure-hub:6?o=abc").unwrap_err(),
            OfferError::NewerVersion
        );
    }

    /// 이 시험이 이 모듈에서 가장 중요하다. 지문 없는 제안을 통과시키면 폰은
    /// 아무것도 고정하지 않은 채 붙고, 그 상태에서는 아무 기계나 이 컴퓨터인
    /// 척할 수 있다.
    #[test]
    fn an_offer_without_a_usable_fingerprint_is_refused() {
        for broken in [
            "",
            "SHA256:",
            // 잘린 지문. 접두만 보면 통과한다.
            "SHA256:AAAA",
            // 접두가 없다.
            &"A".repeat(43),
            // SSH 호스트 키 지문의 다른 표기.
            "MD5:aa:bb:cc",
        ] {
            let mut broken_offer = offer();
            broken_offer.fingerprint = broken.to_string();

            let error = decode(&encode(&broken_offer)).unwrap_err();

            assert!(
                matches!(error, OfferError::Malformed(_)),
                "{broken:?} 가 통과했다"
            );
        }
    }

    #[test]
    fn an_offer_without_a_token_is_refused() {
        let mut broken = offer();
        broken.grant = OfferGrant::Token(String::new());

        assert!(matches!(
            decode(&encode(&broken)).unwrap_err(),
            OfferError::Malformed(_)
        ));
    }

    #[test]
    fn an_address_the_phone_cannot_dial_is_refused() {
        for broken in [
            "",
            "192.168.0.7",
            ":47823",
            "192.168.0.7:",
            "192.168.0.7:칠",
        ] {
            let mut broken_offer = offer();
            broken_offer.endpoint = broken.to_string();

            assert!(
                matches!(
                    decode(&encode(&broken_offer)).unwrap_err(),
                    OfferError::Malformed(_)
                ),
                "{broken:?} 가 통과했다"
            );
        }
    }

    /// IPv6 도 담긴다. `rsplit_once(':')` 를 쓰는 이유가 이것이다 — 앞에서 자르면
    /// `[fe80::1]:47823` 의 첫 콜론에서 갈린다.
    #[test]
    fn an_ipv6_address_survives_the_round_trip() {
        let mut ipv6 = offer();
        ipv6.endpoint = "[fe80::1]:47823".into();

        assert_eq!(decode(&encode(&ipv6)).unwrap().endpoint, "[fe80::1]:47823");
    }

    /// 잘린 QR 은 조용히 반쪽 값이 되는 대신 실패해야 한다.
    #[test]
    fn a_truncated_payload_fails_rather_than_yielding_half_an_offer() {
        let full = encode(&offer());

        for cut in [full.len() / 2, full.len() - 4, full.len() - 1] {
            assert!(
                decode(&full[..cut]).is_err(),
                "{cut} 에서 잘린 것이 통과했다"
            );
        }
    }
}
