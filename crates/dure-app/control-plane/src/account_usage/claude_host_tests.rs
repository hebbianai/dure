use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

/// One exchange with a local server: the request it read, after sending
/// `response`.
async fn serve_raw(listener: tokio::net::TcpListener, response: String) -> String {
    let (mut stream, _) = listener.accept().await.unwrap();
    let mut request = Vec::new();
    let mut buffer = [0_u8; 4096];
    while !request.windows(4).any(|end| end == b"\r\n\r\n") {
        let read = stream.read(&mut buffer).await.unwrap();
        assert!(read > 0);
        request.extend_from_slice(&buffer[..read]);
    }
    stream.write_all(response.as_bytes()).await.unwrap();
    String::from_utf8(request).unwrap()
}

fn sized(status: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// A response that sends its body in `chunks`, one chunk each.
fn chunked(chunks: &[&str]) -> String {
    let mut response =
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_owned();
    for chunk in chunks {
        response.push_str(&format!("{:x}\r\n{chunk}\r\n", chunk.len()));
    }
    response.push_str("0\r\n\r\n");
    response
}

async fn exchange(client: &BackendHttp, response: String) -> (UsageHttpAnswer, String) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(serve_raw(listener, response));
    let answer = client
        .get(
            &format!("http://{address}/"),
            "fixture-token",
            &[("anthropic-beta", "fixture-beta")],
            5,
        )
        .await
        .unwrap();
    let request = tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .expect("the client sent no request")
        .unwrap();
    (answer, request)
}

/// The client reads a body of up to the cap it is given, and says no more
/// than that a larger one is larger, whether the response gives its length
/// or sends chunks. A refusal's or a redirect's body is not read, and a
/// redirect is not followed.
#[tokio::test]
async fn the_client_reads_a_body_up_to_its_cap_and_follows_no_redirect() {
    let client = BackendClaude::client().unwrap();
    let read = |body: &[u8]| UsageHttpBody::Read(body.to_vec());
    for (response, status, body) in [
        (sized("200 OK", "12345"), 200, read(b"12345")),
        (sized("200 OK", "123456"), 200, UsageHttpBody::OverLimit),
        (chunked(&["12345"]), 200, read(b"12345")),
        (chunked(&["123456"]), 200, UsageHttpBody::OverLimit),
        (chunked(&["123", "45"]), 200, read(b"12345")),
        (chunked(&["123", "456"]), 200, UsageHttpBody::OverLimit),
        (sized("429 Too Many Requests", "123456"), 429, read(b"")),
        (
            sized("302 Found\r\nLocation: http://127.0.0.1:9/", "123456"),
            302,
            read(b""),
        ),
    ] {
        let (answer, _) = exchange(&client, response.clone()).await;
        assert_eq!(answer, UsageHttpAnswer { status, body }, "{response}");
    }
}

/// The login goes as the bearer of the `authorization` header, beside the
/// request's own headers, and nowhere else.
#[tokio::test]
async fn the_login_goes_only_as_the_bearer() {
    let client = BackendClaude::client().unwrap();
    let (_, request) = exchange(&client, sized("200 OK", "{}")).await;
    let request = request.to_ascii_lowercase();
    assert!(
        request.contains("authorization: bearer fixture-token\r\n"),
        "{request}"
    );
    assert!(
        request.contains("anthropic-beta: fixture-beta\r\n"),
        "{request}"
    );
    assert_eq!(request.matches("fixture-token").count(), 1, "{request}");
    assert!(request.contains("user-agent: dure/"), "{request}");
}

/// A service that never answers is unreachable once the request's time is
/// up.
#[tokio::test]
async fn a_service_that_never_answers_is_unreachable() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let client = BackendHttp::with_timeout(Duration::from_millis(200));
    let answer = tokio::time::timeout(
        Duration::from_secs(10),
        client.get(&format!("http://{address}/"), "fixture-token", &[], 5),
    )
    .await
    .expect("the request outlived its time");
    assert_eq!(answer, Err(Unreachable));
    drop(listener);
}

/// An account's login is its folder's credential file: none, the file's
/// bytes, or unreadable when something else stands at that path; its stamp
/// moves when the file is written again.
#[tokio::test]
async fn an_accounts_login_is_its_credential_file() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path();
    assert_eq!(BackendClaude::stored_login(folder, true).await, Ok(None));
    let absent = BackendClaude::login_stamp(folder, true).await;
    std::fs::write(folder.join(CLAUDE_CREDENTIAL_FILE), b"{\"first\":1}").unwrap();
    assert_eq!(
        BackendClaude::stored_login(folder, true).await,
        Ok(Some(b"{\"first\":1}".to_vec()))
    );
    let first = BackendClaude::login_stamp(folder, true).await;
    assert_ne!(first, absent);
    std::fs::write(folder.join(CLAUDE_CREDENTIAL_FILE), b"{\"second\":22}").unwrap();
    assert_ne!(BackendClaude::login_stamp(folder, true).await, first);

    let unreadable = tempfile::tempdir().unwrap();
    std::fs::create_dir(unreadable.path().join(CLAUDE_CREDENTIAL_FILE)).unwrap();
    assert_eq!(
        BackendClaude::stored_login(unreadable.path(), false).await,
        Err(LoginStoreError::Unreadable)
    );
}
