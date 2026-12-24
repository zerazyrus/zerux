//! The messages of Effect RPC with JSON serialization, as the UI's `effect/rpc` sends and reads
//! them (`RpcMessage.FromClientEncoded` / `FromServerEncoded`).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Request ids arrive as numbers or strings; replies carry them back unchanged.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(untagged)]
pub enum RequestId {
    Number(u64),
    Text(String),
}

#[derive(Debug, Deserialize)]
#[serde(tag = "_tag")]
pub enum FromClient {
    Request(Request),
    /// The client has read a stream chunk of this request.
    Ack {
        #[serde(rename = "requestId")]
        request_id: RequestId,
    },
    Interrupt {
        #[serde(rename = "requestId")]
        request_id: RequestId,
    },
    Ping,
    /// The client sends nothing more.
    Eof,
}

#[derive(Debug, Deserialize)]
pub struct Request {
    pub id: RequestId,
    pub tag: String,
    #[serde(default)]
    pub payload: Value,
    /// Nothing is sent back for it, not even its exit.
    #[serde(default, rename = "isNotification")]
    pub is_notification: bool,
    /// Answered with a void success once it starts; nothing after that.
    #[serde(default)]
    pub discard: bool,
}

/// The messages of one text frame: a single message, or a batch as an array.
pub fn parse_frame(text: &str) -> serde_json::Result<Vec<FromClient>> {
    let value: Value = serde_json::from_str(text)?;
    match value {
        Value::Array(list) => list.into_iter().map(serde_json::from_value).collect(),
        one => Ok(vec![serde_json::from_value(one)?]),
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "_tag")]
pub enum FromServer<'a> {
    /// Elements of a stream, in order.
    Chunk {
        #[serde(rename = "requestId")]
        request_id: &'a RequestId,
        values: &'a [Value],
    },
    /// The end of a call.
    Exit {
        #[serde(rename = "requestId")]
        request_id: &'a RequestId,
        exit: Exit,
    },
    /// A failure that is not tied to one request.
    Defect { defect: Value },
    Pong,
}

impl FromServer<'_> {
    pub fn to_text(&self) -> String {
        serde_json::to_string(self).expect("server messages are plain JSON")
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "_tag")]
pub enum Exit {
    Success { value: Value },
    Failure { cause: Vec<Cause> },
}

#[derive(Debug, Serialize)]
#[serde(tag = "_tag")]
pub enum Cause {
    /// An expected error, encoded with the method's error schema.
    Fail { error: Value },
    /// A defect: the UI reports it as an unexpected error.
    Die { defect: Value },
    Interrupt {
        #[serde(rename = "fiberId")]
        fiber_id: Option<u64>,
    },
}

impl Exit {
    pub fn fail(error: Value) -> Exit {
        Exit::Failure { cause: vec![Cause::Fail { error }] }
    }

    pub fn die(message: impl Into<String>) -> Exit {
        Exit::Failure { cause: vec![Cause::Die { defect: Value::String(message.into()) }] }
    }

    pub fn interrupted() -> Exit {
        Exit::Failure { cause: vec![Cause::Interrupt { fiber_id: None }] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_client_messages_as_the_ui_sends_them() {
        let text = r#"{"_tag":"Request","id":"7","tag":"server.getConfig","payload":{},"headers":[],"traceId":"t","spanId":"s","sampled":true}"#;
        let [FromClient::Request(request)] = &parse_frame(text).unwrap()[..] else { panic!() };
        assert_eq!((&request.id, request.tag.as_str()), (&RequestId::Text("7".into()), "server.getConfig"));
        assert!(!request.is_notification && !request.discard);

        let batch = r#"[{"_tag":"Ack","requestId":3},{"_tag":"Interrupt","requestId":4,"interruptors":[]},{"_tag":"Ping"},{"_tag":"Eof"}]"#;
        let parsed = parse_frame(batch).unwrap();
        assert!(matches!(&parsed[..], [
            FromClient::Ack { request_id: RequestId::Number(3) },
            FromClient::Interrupt { request_id: RequestId::Number(4) },
            FromClient::Ping,
            FromClient::Eof,
        ]));
        assert!(parse_frame(r#"{"_tag":"Request","id":1,"tag":"x","isNotification":true,"discard":true}"#).is_ok());
        assert!(parse_frame(r#"{"_tag":"Bogus"}"#).is_err());
    }

    #[test]
    fn writes_server_messages_in_the_encoded_form() {
        let id = RequestId::Number(2);
        let chunk = FromServer::Chunk { request_id: &id, values: &[json!(1)] }.to_text();
        assert_eq!(chunk, r#"{"_tag":"Chunk","requestId":2,"values":[1]}"#);
        let id = RequestId::Text("9".into());
        let die = FromServer::Exit { request_id: &id, exit: Exit::die("boom") }.to_text();
        assert_eq!(die, r#"{"_tag":"Exit","requestId":"9","exit":{"_tag":"Failure","cause":[{"_tag":"Die","defect":"boom"}]}}"#);
        let stop = FromServer::Exit { request_id: &id, exit: Exit::interrupted() }.to_text();
        assert!(stop.ends_with(r#""cause":[{"_tag":"Interrupt","fiberId":null}]}}"#));
        assert_eq!(FromServer::Pong.to_text(), r#"{"_tag":"Pong"}"#);
    }
}
