use super::*;
use serde_json::json;

#[test]
fn request_round_trips_in_a_single_line() {
    let request = Request { id: json!(7), method: "initialize".into(), params: Some(json!({"language": "en\nUS"})) };
    let encoded = encode_request(&request);
    assert!(encoded.ends_with('\n'));
    assert_eq!(encoded.lines().count(), 1);
    assert_eq!(decode_message(&encoded).unwrap(), Message::Request(request));
}

#[test]
fn notification_round_trips_without_an_id() {
    let note = Notification { method: "shutdown".into(), params: None };
    let encoded = encode_notification(&note);
    assert_eq!(decode_message(&encoded).unwrap(), Message::Notification(note));
    assert!(!encoded.contains("\"id\""));
}

#[test]
fn decodes_success_and_error_responses() {
    let response = Response { id: json!("request"), result: Ok(Value::Null) };
    assert_eq!(decode_message(&encode_response(&response)).unwrap(), Message::Response(response));
    let response = Response { id: json!(7), result: Err(RpcError { code: -32601, message: "Method not found".into(), data: None }) };
    assert_eq!(decode_message(&encode_response(&response)).unwrap(), Message::Response(response));
}

#[test]
fn rejects_invalid_frames_and_ambiguous_messages() {
    for line in [
        r#"{"jsonrpc":"1.0","method":"shutdown"}"#,
        r#"{"jsonrpc":"2.0","method":"notify","params":4}"#,
        r#"{"jsonrpc":"2.0","method":"notify","id":true}"#,
        r#"{"jsonrpc":"2.0","method":"notify","result":{}}"#,
        r#"{"jsonrpc":"2.0","id":3}"#,
        r#"{"jsonrpc":"2.0","id":3,"result":{},"error":{"code":1,"message":"bad"}}"#,
        "{\n\"jsonrpc\":\"2.0\",\"method\":\"shutdown\"}",
        "[]",
    ] {
        assert!(decode_message(line).is_err(), "{line}");
    }
}

#[test]
fn notification_serialization_borrows_large_params_and_preserves_one_line() {
    let params = json!({"text": "Я\n\"".repeat(16384)});
    let original = params["text"].as_str().unwrap();
    let mut copied = 0;
    for _ in 0..1000 {
        let call = method("pane/output", Some(&params));
        let nested = call.params.unwrap()["text"].as_str().unwrap();
        if nested.as_ptr() != original.as_ptr() { copied += nested.len(); }
    }
    assert_eq!(copied, 0);
    let note = Notification { method: "pane/output".into(), params: Some(params) };
    let encoded = encode_notification(&note);
    assert_eq!(encoded.lines().count(), 1);
    assert_eq!(decode_message(&encoded).unwrap(), Message::Notification(note));
    let request = Request { id: Value::Null, method: "empty".into(), params: None };
    assert_eq!(decode_message(&encode_request(&request)).unwrap(), Message::Request(request));
}
