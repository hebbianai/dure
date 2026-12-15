use super::*;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpListener;
use std::sync::mpsc;

/// A push service on loopback that gives `answer` to each request, or holds
/// the connection open and says nothing when that is empty. It keeps the
/// requests it read: the request line and headers, then the body.
struct Service {
    url: Url,
    certificate: Vec<u8>,
    requests: mpsc::Receiver<(String, Vec<u8>)>,
}

impl Service {
    fn answering(answer: &'static str) -> Self {
        let minted = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let certificate = minted.cert.der().to_vec();
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![minted.cert.der().clone()],
            rustls::pki_types::PrivateKeyDer::Pkcs8(minted.signing_key.serialize_der().into()),
        )
        .unwrap();
        let config = Arc::new(config);
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (read, requests) = mpsc::channel();
        std::thread::spawn(move || {
            let mut held = Vec::new();
            for socket in listener.incoming() {
                let connection = rustls::ServerConnection::new(Arc::clone(&config)).unwrap();
                let mut tls = BufReader::new(rustls::StreamOwned::new(connection, socket.unwrap()));
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") {
                    // A client that does not trust this service hangs up here.
                    if !matches!(tls.read_line(&mut head), Ok(1..)) {
                        break;
                    }
                }
                let Some(length) = head.lines().find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length: ")
                        .and_then(|length| length.parse().ok())
                }) else {
                    continue;
                };
                let mut body = vec![0; length];
                tls.read_exact(&mut body).unwrap();
                read.send((head, body)).unwrap();
                let _ = tls.get_mut().write_all(answer.as_bytes());
                let _ = tls.get_mut().flush();
                if answer.is_empty() {
                    held.push(tls);
                }
            }
        });
        Self {
            url: Url::parse(&format!("https://localhost:{port}/v1/send")).unwrap(),
            certificate,
            requests,
        }
    }

    /// The client, trusting this service's certificate as a system would the
    /// real service's.
    fn trusted(&self) -> HttpsPush {
        HttpsPush {
            roots: RootCerts::from(vec![
                ureq::tls::Certificate::from_der(&self.certificate).to_owned(),
            ]),
            timeout: TIMEOUT,
        }
    }
}

fn request() -> SignedRequest {
    SignedRequest {
        certificate: "certificate".into(),
        message: "message".into(),
        signature: "signature".into(),
    }
}

#[test]
fn a_signed_request_is_posted_as_json_and_answered_with_its_status() {
    for (answer, status) in [
        ("HTTP/1.1 202 Accepted\r\ncontent-length: 0\r\n\r\n", 202),
        ("HTTP/1.1 410 Gone\r\ncontent-length: 0\r\n\r\n", 410),
    ] {
        let service = Service::answering(answer);
        assert_eq!(
            service.trusted().post(&service.url, &request()),
            Ok(Answer::from(status))
        );
        let (head, body) = service.requests.recv().unwrap();
        assert!(head.starts_with("POST /v1/send HTTP/1.1\r\n"), "{head}");
        let head = head.to_ascii_lowercase();
        assert!(head.contains("\r\ncontent-type: application/json\r\n"));
        assert!(!head.contains("\r\nuser-agent:"), "{head}");
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({
                "certificate": "certificate", "message": "message", "signature": "signature",
            })
        );
    }
}

/// A signed request goes to the service it was signed for and nowhere else.
#[test]
fn a_redirect_is_an_answer_and_is_not_followed() {
    let service = Service::answering(
        "HTTP/1.1 307 Temporary Redirect\r\nlocation: /elsewhere\r\ncontent-length: 0\r\n\r\n",
    );
    assert_eq!(
        service.trusted().post(&service.url, &request()),
        Ok(Answer::from(307))
    );
    service.requests.recv().unwrap();
    assert!(service.requests.try_recv().is_err());
}

/// A service that is too busy says when to try again, and the answer keeps it.
#[test]
fn a_rate_limited_answer_says_when_to_try_again() {
    let service = Service::answering(
        "HTTP/1.1 429 Too Many Requests\r\nretry-after: 42\r\ncontent-length: 0\r\n\r\n",
    );
    assert_eq!(
        service.trusted().post(&service.url, &request()),
        Ok(Answer {
            retry_after: Some(Duration::from_secs(42)),
            ..Answer::from(429)
        })
    );
}

/// What the body says is part of the answer: on v2 a refusal of the bound
/// phone's grant, or the key a challenge went to. A body past a status and a
/// key, or one that is no JSON, says nothing.
#[test]
fn an_answer_keeps_what_its_body_says() {
    let service = Service::answering(
        "HTTP/1.1 202 Accepted\r\ncontent-length: 42\r\n\r\n{\"status\":\"challenge_sent\",\"key\":\"k.00ff\"}",
    );
    assert_eq!(
        service.trusted().post(&service.url, &request()),
        Ok(Answer {
            key: Some("k.00ff".into()),
            ..Answer::saying(202, "challenge_sent")
        })
    );
    let service =
        Service::answering("HTTP/1.1 403 Forbidden\r\ncontent-length: 9\r\n\r\nnot json!");
    assert_eq!(
        service.trusted().post(&service.url, &request()),
        Ok(Answer::from(403))
    );
}

#[test]
fn a_service_the_system_does_not_trust_is_never_sent_a_request() {
    let service = Service::answering("HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n");
    assert_eq!(
        HttpsPush::default().post(&service.url, &request()),
        Err(Unreachable)
    );
    assert!(
        service
            .requests
            .recv_timeout(Duration::from_millis(300))
            .is_err()
    );
}

/// A send holds its slot until the request ends, so one that is accepted and
/// never answered must end on its own.
#[test]
fn a_service_that_never_answers_is_given_up_on() {
    // One reads the whole request, the other never even speaks TLS.
    let silent = Service::answering("");
    let mute = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mute_url = format!("https://localhost:{}/", mute.local_addr().unwrap().port());
    for url in [silent.url.clone(), Url::parse(&mute_url).unwrap()] {
        let client = HttpsPush {
            timeout: Duration::from_millis(400),
            ..silent.trusted()
        };
        let (ended, end) = mpsc::channel();
        std::thread::spawn(move || {
            let started = std::time::Instant::now();
            let answer = client.post(&url, &request());
            let _ = ended.send((answer, started.elapsed()));
        });
        let (answer, took) = end
            .recv_timeout(Duration::from_secs(10))
            .expect("the request never ended");
        assert_eq!(answer, Err(Unreachable));
        assert!(took >= Duration::from_millis(400), "{took:?}: it failed");
    }
    assert!(
        silent.requests.try_recv().is_ok(),
        "the silent service read the request"
    );
}
