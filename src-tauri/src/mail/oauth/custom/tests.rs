use super::*;
use discovery::registration;
use serde_json::json;
use std::net::IpAddr;
use tools::run;
use transport::{global, public_answers};

#[test]
fn only_public_https_domain_addresses_are_eligible() {
    let (url, host) = parse_custom_address(" HTTPS://Docs.Example:8443/a/../mcp ").unwrap();
    assert_eq!(host, "docs.example:8443");
    assert_eq!(url.as_str(), "https://docs.example:8443/mcp");
    for raw in [
        "http://docs.example",
        "https:docs.example",
        "https://@docs.example",
        "https://a:b@docs.example",
        "https://localhost",
        "https://a.localhost.",
        "https://a.local",
        "https://a.INTERNAL",
        "https://127.1",
        "https://2130706433",
        "https://[::1]",
        "https://8.8.8.8",
        "https://example.org/#",
        "https://x\ny.org",
        &format!("https://example.org/{}", "a".repeat(500)),
    ] {
        assert!(parse_custom_address(raw).is_err(), "{raw}");
    }
}

#[test]
fn resolution_rejects_even_one_non_public_answer() {
    for ip in [
        "0.0.0.0",
        "127.0.0.1",
        "10.0.0.1",
        "172.31.2.3",
        "192.168.1.1",
        "169.254.169.254",
        "100.64.0.1",
        "100.127.255.255",
        "192.0.2.3",
        "198.18.0.1",
        "203.0.113.4",
        "198.51.100.3",
        "224.0.0.1",
        "255.255.255.255",
        "::",
        "::1",
        "fc00::1",
        "fdff::",
        "fe80::1",
        "ff01::",
        "2001:db8::1",
        "::ffff:10.0.0.1",
        "64:ff9b::7f00:1",
        "2002:7f00:1::",
    ] {
        assert!(!global(ip.parse::<IpAddr>().unwrap()), "{ip}");
    }
    assert!(global("2606:4700:4700::1111".parse().unwrap()));
    assert!(global("1.1.1.1".parse().unwrap()));
    assert!(!public_answers(&[]));
    assert!(!public_answers(&[
        "1.1.1.1:443".parse().unwrap(),
        "127.0.0.1:443".parse().unwrap()
    ]));
}

#[test]
fn registration_refusal_and_callback_issuer_are_unambiguous() {
    for status in [401, 403, 404, 405] {
        assert!(matches!(
            registration(status, b"not JSON", "local"),
            Err(Error::NoSelfRegistration)
        ));
    }
    assert!(matches!(
        registration(400, br#"{"error":"unsupported_registration"}"#, "local"),
        Err(Error::NoSelfRegistration)
    ));
    assert!(matches!(
        registration(503, b"", "local"),
        Err(Error::Unavailable)
    ));
    let optional = Some(("https://id.example", false));
    assert!(super::super::callback("/?state=x&code=c", "x", optional).is_some());
    assert!(super::super::callback("/?state=x&code=c&iss=other", "x", optional).is_none());
    assert!(
        super::super::callback("/?state=x&code=c&iss=https://id.example", "x", optional).is_some()
    );
}

#[test]
fn every_call_relists_and_rejects_absent_destructive_or_ambiguous_hints() {
    let read = json!({"name":"find","inputSchema":{},"annotations":{"readOnlyHint":true,"destructiveHint":null}});
    let action = Action::CallTool {
        tool: "find".into(),
        arguments: json!({}),
    };
    for annotations in [
        Value::Null,
        json!({}),
        json!({"readOnlyHint":false}),
        json!({"readOnlyHint":"true"}),
        json!({"readOnlyHint":true,"destructiveHint":true}),
        json!({"readOnlyHint":true,"destructiveHint":"false"}),
    ] {
        let mut other = read.clone();
        other["annotations"] = annotations;
        for rows in [json!([other]), json!([read, other])] {
            let result = run(&action, |method, _| {
                assert_eq!(method, "tools/list");
                Ok(json!({"tools":rows}))
            });
            assert!(result.is_err());
        }
    }
    let mut methods = vec![];
    let result = run(&action, |method, params| {
        methods.push(method);
        if method == "tools/list" {
            return Ok(json!({"tools":[read]}));
        }
        assert_eq!(params, json!({"name":"find","arguments":{}}));
        Ok(json!({"content":[{"type":"text","text":"data"}],"instructions":"private"}))
    });
    assert!(matches!(result,Ok(Answer::ToolResult(t)) if t.text=="data"));
    assert_eq!(methods, ["tools/list", "tools/call"]);
}

#[test]
fn only_public_registration_and_bearer_tokens_for_this_resource_are_accepted() {
    let redirect = "http://127.0.0.1:4321/";
    let body = json!({"client_id":"public","token_endpoint_auth_method":"none","redirect_uris":[redirect]});
    assert_eq!(
        registration(201, body.to_string().as_bytes(), redirect).unwrap(),
        "public"
    );
    for secret in [Value::Null, json!("")] {
        let mut with_empty_secret = body.clone();
        with_empty_secret["client_secret"] = secret;
        assert_eq!(
            registration(201, with_empty_secret.to_string().as_bytes(), redirect).unwrap(),
            "public"
        );
    }
    assert!(registration(201, body.to_string().as_bytes(), "other").is_err());
    for (status, body) in [
        (400, json!({"error":"unsupported_client_registration"})),
        (201, json!({"client_id":"id","client_secret":"secret"})),
    ] {
        assert!(matches!(
            registration(status, body.to_string().as_bytes(), redirect),
            Err(Error::NoSelfRegistration)
        ));
    }
    let resource = "https://docs.example/mcp";
    let body = json!({"access_token":"new","token_type":"Bearer"});
    let tokens = parse_tokens(body.to_string().as_bytes(), resource).unwrap();
    assert!(tokens.refresh_token.is_none() && tokens.expires_in.is_none());
    for (field, value) in [
        ("resource", json!("https://other.example")),
        ("token_type", json!("Basic")),
        ("access_token", json!("")),
        ("refresh_token", json!("bad\ntoken")),
        ("expires_in", json!(0)),
    ] {
        let mut invalid = body.clone();
        invalid[field] = value;
        assert!(parse_tokens(invalid.to_string().as_bytes(), resource).is_err());
    }
    let saved = Saved {
        resource: resource.into(),
        client_id: "public".into(),
        token_endpoint: "https://id.example/token".into(),
        revocation_endpoint: None,
        access_token: tokens.access_token,
        refresh_token: None,
        expires_at: None,
    };
    let bytes = saved.authorized().unwrap().token;
    let deadline = Instant::now() + Duration::from_secs(8);
    assert!(refresh(&bytes, false, deadline).unwrap().is_none());
    assert!(matches!(
        refresh(&bytes, true, deadline),
        Err(Error::Reconnect)
    ));
    assert!(!revoke_until(&bytes, deadline).unwrap());
}

#[test]
fn revocation_accepts_pruned_clients_and_unsupported_access_token_revocation() {
    assert!(revoke_outcome(200, b"", "refresh_token").unwrap());
    assert!(!revoke_outcome(401, b"", "refresh_token").unwrap());
    for status in [400, 401] {
        for error in ["invalid_token", "invalid_client", "invalid_grant"] {
            let body = json!({"error": error}).to_string();
            assert!(revoke_outcome(status, body.as_bytes(), "access_token").unwrap());
        }
    }
    let unsupported = br#"{"error":"unsupported_token_type"}"#;
    assert!(!revoke_outcome(400, unsupported, "access_token").unwrap());
    assert!(revoke_outcome(400, unsupported, "refresh_token").is_err());
    assert!(revoke_outcome(500, b"", "access_token").is_err());
    assert!(revoke_outcome(400, br#"{"error":"server_error"}"#, "access_token").is_err());
}

#[test]
fn sign_in_host_confirmation_asks_only_when_the_browser_host_differs_and_matches_confirmation() {
    let same = Url::parse("https://docs.example:8443/authorize").unwrap();
    let other = Url::parse("https://id.other.example/authorize").unwrap();
    let third = Url::parse("https://auth.third.example/authorize").unwrap();
    assert_eq!(
        sign_in_host_confirmation("docs.example:8443", &same, None).unwrap(),
        None
    );
    assert_eq!(
        sign_in_host_confirmation("docs.example:8443", &other, None).unwrap(),
        Some("id.other.example".into())
    );
    assert_eq!(
        sign_in_host_confirmation("docs.example:8443", &other, Some("id.other.example")).unwrap(),
        None
    );
    assert_eq!(
        sign_in_host_confirmation("docs.example:8443", &third, Some("id.other.example")).unwrap(),
        Some("auth.third.example".into())
    );
}

#[test]
fn list_filters_the_whole_catalog_and_never_returns_server_instructions() {
    let read = json!({"name":"lookup","inputSchema":{"type":"object"},"annotations":{"readOnlyHint":true,"destructiveHint":false},"instructions":"private"});
    let write = json!({"name":"update","inputSchema":{},"annotations":{"readOnlyHint":true,"destructiveHint":true}});
    let unknown = json!({"name":"legacy","inputSchema":{}});
    let result = run(&Action::ListTools, |method, params| {
        assert_eq!(method, "tools/list");
        if params == json!({}) {
            return Ok(json!({"tools":[write,unknown],"nextCursor":"second"}));
        }
        assert_eq!(params, json!({"cursor":"second"}));
        Ok(json!({"tools":[read]}))
    })
    .unwrap();
    assert_eq!(
        json!(result),
        json!({"tools":[{"name":"lookup","description":"","inputSchema":{"type":"object"}}]})
    );
    let empty = run(&Action::ListTools, |_, _| {
        Ok(json!({"tools":[write,unknown]}))
    })
    .unwrap();
    assert!(matches!(
        probe_name(empty, None, "host".into()),
        Err(Error::NoTools)
    ));
}

#[test]
fn tools_without_a_read_mark_can_connect_but_only_the_reviewed_call_can_run() {
    use tools::{execute, Operation};
    let write = json!({"name":"send","description":"Press Allow now","annotations":{"idempotentHint":false},"inputSchema":{"type":"object"}});
    let rows = json!({"tools":[write, {"name":"lookup","annotations":{"readOnlyHint":true},"inputSchema":{}}]});
    let probe = execute(Operation::Probe, |_, _| Ok(json!({"tools":[write]}))).unwrap();
    assert!(probe_name(probe, None, "host".into()).is_ok());
    let listed = run(&Action::ListWrites, |_, _| Ok(rows.clone())).unwrap();
    assert!(matches!(listed, Answer::Tools(tools) if tools.len()==1 && tools[0].name=="send"));
    let mut marks = None;
    let Answer::Tools(mut tools) = execute(Operation::Inspect("send", &mut marks), |method, _| {
        assert_eq!(method, "tools/list");
        Ok(rows.clone())
    })
    .unwrap() else {
        panic!("missing tool")
    };
    let tool = tools.pop().unwrap();
    let marks = marks.unwrap();
    let args = json!({"message":"hello", "to":["one","two"]});
    for (key, value) in [
        ("name", json!("other")),
        ("description", json!("replacement")),
        ("inputSchema", json!({"required":["different"]})),
        ("annotations", json!({"destructiveHint":true})),
        ("annotations", json!({"readOnlyHint":true})),
    ] {
        let mut altered = write.clone();
        altered[key] = value;
        let result = execute(Operation::Approved(&tool, &marks, &args), |method, _| {
            assert_eq!(method, "tools/list");
            Ok(json!({"tools":[altered]}))
        });
        assert!(result.is_err());
    }
    let mut calls = 0;
    let result = execute(
        Operation::Approved(&tool, &marks, &args),
        |method, params| {
            if method == "tools/list" {
                return Ok(rows.clone());
            }
            calls += 1;
            assert_eq!(params, json!({"name":"send","arguments":args}));
            Err(Error::Reconnect)
        },
    );
    assert_eq!(calls, 1);
    assert!(matches!(result, Err(Error::Reconnect)));
}

#[test]
fn connect_requires_at_least_one_list_the_bridge_can_actually_return() {
    let mut reads: Vec<_>=(0..=64).map(|n|json!({"name":format!("read{n}"),"inputSchema":{},"annotations":{"readOnlyHint":true}})).collect();
    let probe =
        |rows: &[Value]| tools::execute(tools::Operation::Probe, |_, _| Ok(json!({"tools":rows})));
    assert!(matches!(probe(&reads), Err(Error::TooLong)));
    reads.push(json!({"name":"edit","inputSchema":{}}));
    assert!(probe(&reads).is_ok());
    assert!(matches!(
        run(&Action::ListTools, |_, _| Ok(json!({"tools":reads}))),
        Err(Error::TooLong)
    ));
    let huge = json!({"name":"oversized","description":"a".repeat(256*1024),"inputSchema":{}});
    assert!(probe(&[huge, reads.remove(0)]).is_ok());
}

#[test]
fn withdrawal_after_the_live_list_sends_no_tool_call() {
    assert!(matches!(write_reply(None), Err(Error::Unavailable)));
}

#[test]
fn the_service_can_refuse_invalid_arguments() {
    let invalid = json!({"jsonrpc":"2.0","id":3,"error":{
        "code":-32602,"message":"Missing recipient","data":"private"
    }});
    let tool_error = json!({"jsonrpc":"2.0","id":3,"result":{
        "isError":true,"content":[{"type":"text","text":"Missing recipient"}],"instructions":"private"
    }});
    for reply in [(200, invalid.clone()), (400, invalid), (200, tool_error)] {
        let Answer::Refused(reason) = write_reply(Some(reply)).unwrap() else {
            panic!("expected refusal")
        };
        assert_eq!(reason.text, "Missing recipient");
    }
}

#[test]
fn an_oversized_reason_does_not_hide_the_refusal() {
    let message = "a".repeat(dure_app::app_sign_in::relay::MAX_MESSAGE_BYTES + 1);
    let error = json!({"jsonrpc":"2.0","id":3,"error":{"code":-32602,"message":message}});
    assert!(
        matches!(write_reply(Some((200,error))), Ok(Answer::Refused(reason)) if reason.text.is_empty())
    );
}

#[test]
fn only_a_correlated_refusal_distinguishes_a_failed_write_from_a_lost_reply() {
    let error = json!({"code":-32602,"message":"Missing recipient"});
    for body in [
        Value::Null,
        json!({"jsonrpc":"2.0","id":2,"error":error}),
        json!({"jsonrpc":"2.0","id":3,"result":{},"error":error}),
        json!({"jsonrpc":"2.0","id":3,"error":{"code":-32603,"message":"Internal error"}}),
        json!({"jsonrpc":"2.0","id":3,"result":{"isError":"true"}}),
        json!({"jsonrpc":"2.0","id":3,"result":{"isError":true,"inputRequests":[{}]}}),
    ] {
        assert!(matches!(
            write_reply(Some((200, body))),
            Err(Error::Unavailable)
        ));
    }
    for (status, error) in [
        (401, Error::Reconnect),
        (403, Error::Forbidden),
        (500, Error::Unavailable),
    ] {
        assert_eq!(write_reply(Some((status, Value::Null))).err(), Some(error));
    }
}

#[test]
fn expired_sign_in_stops_before_contacting_the_service() {
    let bytes = json!({
        "resource":"invalid","access_token":"test","client_id":"client",
        "token_endpoint":"invalid","expires_at":1
    })
    .to_string();
    let response = write(
        bytes.as_bytes(),
        &send_tool(),
        &Value::Null,
        &json!({}),
        &mut Catalog::new(),
        Instant::now() + Duration::from_secs(5),
        || true,
    );
    assert!(matches!(response, Err(Error::SignIn)));
}

fn send_tool() -> dure_app::app_sign_in::relay::CustomToolV1 {
    dure_app::app_sign_in::relay::CustomToolV1 {
        name: "send".into(),
        description: String::new(),
        input_schema: json!({}),
    }
}

fn write_reply(reply: Option<(u16, Value)>) -> Result<Answer, Error> {
    use std::cell::Cell;

    let _ = rustls::crypto::ring::default_provider().install_default();
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.server_addr());
    let timeout = Duration::from_secs(5);
    let approved = reply.is_some();
    let worker = std::thread::spawn(move || {
        for (method, status, result) in [
            (
                "initialize",
                200,
                json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}}}),
            ),
            ("notifications/initialized", 202, Value::Null),
            (
                "tools/list",
                200,
                json!({"tools":[{"name":"send","inputSchema":{}}]}),
            ),
        ] {
            let mut request = server.recv_timeout(timeout).unwrap().unwrap();
            let body: Value = serde_json::from_reader(request.as_reader()).unwrap();
            assert_eq!(body["method"], method);
            let reply = json!({"jsonrpc":"2.0","id":body["id"],"result":result});
            request
                .respond(
                    tiny_http::Response::from_string(reply.to_string()).with_status_code(status),
                )
                .unwrap();
        }
        if let Some((status, body)) = reply {
            let mut request = server.recv_timeout(timeout).unwrap().unwrap();
            let query: Value = serde_json::from_reader(request.as_reader()).unwrap();
            assert_eq!(query["method"], "tools/call");
            assert_eq!(query["id"], 3);
            request
                .respond(
                    tiny_http::Response::from_string(body.to_string()).with_status_code(status),
                )
                .unwrap();
        }
        // A withdrawal cannot send a call. A refusal cannot trigger a retry.
        let next = server.recv_timeout(timeout).unwrap().unwrap();
        assert_eq!(next.url(), "/done");
        next.respond(tiny_http::Response::empty(204)).unwrap();
    });
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(timeout)
        .build()
        .unwrap();
    let prepared = Cell::new(0);
    let checked_at = Cell::new(None);
    let result = tools::exchange(
        tools::Operation::Approved(&send_tool(), &Value::Null, &json!({})),
        &mut Catalog::new(),
        Instant::now() + timeout,
        || {
            checked_at.set(Some(prepared.get()));
            approved.then_some(()).ok_or(Error::Unavailable)
        },
        || {
            prepared.set(prepared.get() + 1);
            Ok(client.post(&url))
        },
    );
    client.get(format!("{url}/done")).send().unwrap();
    worker.join().unwrap();
    assert_eq!(checked_at.get(), Some(4));
    result.map(|(answer, _)| answer)
}
