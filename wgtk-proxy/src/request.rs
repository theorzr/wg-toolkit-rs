//! What the clients ask in a session, by the calls of their entities' methods, and how it is answered: each request is
//! followed to its answer, then to its resource stream if it has one. Which methods those are, and what their
//! codes mean, is what [`GameNames`] says.

use std::collections::HashMap;
use std::time::Instant;
use std::sync::Arc;

use wgtk::script::Value;

use crate::names::GameNames;


/// A request waiting for its answer.
#[derive(Debug)]
struct PendingRequest {
    /// What was asked, `CMD_SYNC_DATA` say.
    label: String,
    /// When it was.
    sent: Instant,
}

/// Follows the requests and the resource streams of a session, describing each step.
///
/// Each `on_*` method takes one decoded entity method call and returns a one-line
/// description if it is a request, or answers one.
#[derive(Debug)]
pub struct Requests {
    /// The names of the game.
    names: Arc<GameNames>,
    /// The requests waiting for their answer, by their kind and their id.
    pending: HashMap<(String, i64), PendingRequest>,
    /// What was asked by the requests that a resource stream may follow, by their id, which is the stream's.
    streams: HashMap<i64, String>,
}

impl Requests {

    /// None yet, in a game of these names.
    pub fn new(names: Arc<GameNames>) -> Self {
        Self {
            names,
            pending: HashMap::new(),
            streams: HashMap::new(),
        }
    }

    /// A base method call sent by the client.
    pub fn on_base_call(&mut self, method: &str, args: &[Value]) -> Option<String> {

        let kind = self.names.request_kind(method)?;
        let id = int_arg(args, 0)?;
        let code = int_arg(args, 1)?;

        let label = self.names.value_name(kind, code)
            .map(str::to_string)
            .unwrap_or_else(|| format!("{code}"));
        let shown_args = show_args(&args[2..]);

        // One of a named id may have no other answer than its stream, if any.
        if let Some(id_name) = self.names.value_name(&format!("{kind}_id"), id) {
            let line = format!("{kind} {label}({shown_args}), as {id_name}");
            self.streams.insert(id, label);
            Some(line)
        } else {
            let line = format!("{kind} #{id} {label}({shown_args})");
            self.pending.insert((kind.to_string(), id), PendingRequest {
                label,
                sent: Instant::now(),
            });
            Some(line)
        }

    }

    /// A client method call sent by the server.
    pub fn on_client_call(&mut self, method: &str, args: &[Value]) -> Option<String> {

        let kind = self.names.answer_kind(method)?;
        let id = int_arg(args, 0)?;

        // One of a named id wasn't waiting for this. One not seen was sent before the proxy started, or on another connection.
        let request = self.pending.remove(&(kind.to_string(), id));
        let elapsed = request.as_ref()
            .map(|request| format!(" after {} ms", request.sent.elapsed().as_millis()))
            .unwrap_or_default();

        let label = request.map(|request| request.label)
            .or_else(|| self.streams.get(&id).cloned())
            .unwrap_or_else(|| "(not seen)".to_string());

        let result_name = int_arg(args, 1)
            .and_then(|result| self.names.value_name(&format!("{kind}_result"), result));
        let shown_args = match result_name {
            Some(result_name) if args.len() > 2 => format!("{result_name}, {}", show_args(&args[2..])),
            Some(result_name) => result_name.to_string(),
            None => show_args(&args[1..]),
        };

        let line = format!("{kind} #{id} {label} answered{elapsed}: {shown_args}");
        self.streams.insert(id, label);
        Some(line)

    }

    /// What a completed resource stream is, if known: one sent without being asked, or the request it answers.
    pub fn on_stream_complete(&mut self, stream_id: u16) -> Option<String> {
        let stream_id = stream_id as i64;
        if let Some(name) = self.names.value_name("stream", stream_id) {
            Some(format!("{name} (#{stream_id})"))
        } else {
            self.streams.remove(&stream_id).map(|label| format!("{label} (#{stream_id})"))
        }
    }

    /// Forget everything outstanding, when the entities it belongs to are reset.
    pub fn clear(&mut self) {
        self.pending.clear();
        self.streams.clear();
    }

}

/// This argument, if it is an integer.
fn int_arg(args: &[Value], index: usize) -> Option<i64> {
    args.get(index).and_then(Value::as_i64)
}

/// These arguments, separated by commas.
fn show_args(args: &[Value]) -> String {
    args.iter().map(|arg| format!("{arg:?}")).collect::<Vec<_>>().join(", ")
}


#[cfg(test)]
mod tests {

    use super::*;

    /// A game with commands and tokens, whose ids may be the same.
    fn requests() -> Requests {
        Requests::new(Arc::new(GameNames::parse("
            request,doCmd*,command
            request,requestToken,token
            answer,onCmdResponse,command
            answer,onTokenReceived,token
            command,100,SYNC
            command_id,200,ROOMS
            command_result,1,STREAM
            token,5,SESSION
            stream,1-99,chat
        ").unwrap()))
    }

    /// A streamed command, end to end: request, answer, then its stream.
    #[test]
    fn streamed_command_is_followed_to_its_stream() {

        let mut requests = requests();

        let sent = requests.on_base_call("doCmdInt3", &[Value::Int16(221), Value::Int16(100), Value::Int64(0), Value::Int64(7)]);
        assert_eq!(sent.as_deref(), Some("command #221 SYNC(0i64, 7i64)"));

        let answered = requests.on_client_call("onCmdResponse", &[Value::Int16(221), Value::Int16(1)]).unwrap();
        assert!(answered.starts_with("command #221 SYNC answered after ") && answered.ends_with(" ms: STREAM"), "{answered}");

        assert_eq!(requests.on_stream_complete(221).as_deref(), Some("SYNC (#221)"));
        // A stream is only claimed once.
        assert_eq!(requests.on_stream_complete(221), None);

    }

    /// A command of a named id keeps its name until its stream, and an unknown code is told by its number.
    #[test]
    fn named_ids() {
        let mut requests = requests();
        let sent = requests.on_base_call("doCmdInt3", &[Value::Int16(200), Value::Int16(520)]);
        assert_eq!(sent.as_deref(), Some("command 520(), as ROOMS"));
        assert!(requests.pending.is_empty());
        let answered = requests.on_client_call("onCmdResponse", &[Value::Int16(200), Value::Int16(1)]);
        assert_eq!(answered.as_deref(), Some("command #200 520 answered: STREAM"));
        assert_eq!(requests.on_stream_complete(200).as_deref(), Some("520 (#200)"));
    }

    /// The ids of a kind aren't those of another, nor those of the streams sent without being asked.
    #[test]
    fn kinds_are_apart() {

        let mut requests = requests();

        let asked = requests.on_base_call("requestToken", &[Value::UInt16(5), Value::UInt8(5)]);
        assert_eq!(asked.as_deref(), Some("token #5 SESSION()"));
        let other = requests.on_client_call("onCmdResponse", &[Value::Int16(5), Value::Int16(1)]);
        assert_eq!(other.as_deref(), Some("command #5 (not seen) answered: STREAM"));

        let received = requests.on_client_call("onTokenReceived", &[Value::UInt16(5), Value::UInt8(5)]).unwrap();
        assert!(received.starts_with("token #5 SESSION answered after "), "{received}");
        assert_eq!(requests.on_stream_complete(5).as_deref(), Some("chat (#5)"));

    }

    /// Without the names of the game, no call is known to be a request.
    #[test]
    fn no_names() {
        let mut requests = Requests::new(Arc::default());
        assert_eq!(requests.on_base_call("doCmdInt3", &[Value::Int16(221), Value::Int16(100)]), None);
        assert_eq!(requests.on_client_call("onCmdResponse", &[Value::Int16(221), Value::Int16(1)]), None);
        assert_eq!(requests.on_stream_complete(221), None);
    }

}
