//! What the proxy is told of a game, to name what its clients ask: the proxy knows none by itself.

use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::path::Path;
use std::fs;

use wgtk::program::ProgramResult;


/// The names of a game, read from a file of comma-separated lines, those starting with a `#` left out:
///
/// ```text
///   request,doCmd*,command            a base method asking something, and what: a command. A * ends the start of several
///   answer,onCmdResponse,command      a client method answering one
///   command,100,CMD_SYNC_DATA         a command, by its code
///   command_id,202,NO_RESPONSE        an id that isn't a command's own
///   command_result,1,RES_STREAM       how a command went
///   stream,1-99,chat                  a resource stream sent without being asked, or several
///   entity,vehicle,Vehicle            the type of the vehicle that a player has as it enters a space
/// ```
///
/// A request has its id then its code as its first arguments, and an answer the id then how it went. There may be
/// any kinds of requests, each naming its codes, its ids and its results: `token`, `token_id`, `token_result`.
/// The first line having a value names it.
#[derive(Debug, Default)]
pub struct GameNames {
    /// The base methods asking something, each with the kind of its requests.
    requests: Vec<(String, String)>,
    /// The client methods answering, each with the kind of the requests.
    answers: Vec<(String, String)>,
    /// The entity type of the vehicle that a player has as it enters a space.
    vehicle_type: Option<String>,
    /// The values named, by what they are of.
    values: HashMap<String, Vec<(RangeInclusive<i64>, String)>>,
}

impl GameNames {

    /// Read them from this file.
    pub fn read(path: &Path) -> ProgramResult<Self> {
        let text = fs::read_to_string(path)
            .map_err(|e| format!("Failed to read the names at {}: {e}", path.display()))?;
        Self::parse(&text)
            .map_err(|e| format!("Failed to read the names at {}: {e}", path.display()))
    }

    /// Read them from the text of a file.
    pub fn parse(text: &str) -> Result<Self, String> {

        let mut names = Self::default();
        for (index, line) in text.lines().enumerate() {

            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }

            let [kind, value, name] = line.split(',').map(str::trim).collect::<Vec<_>>()[..] else {
                return Err(format!("expected 3 values on line {}, got: {line}", index + 1));
            };

            match (kind, value) {
                ("request", method) => {
                    names.requests.push((method.to_string(), name.to_string()));
                }
                ("answer", method) => {
                    names.answers.push((method.to_string(), name.to_string()));
                }
                ("entity", "vehicle") => {
                    names.vehicle_type = Some(name.to_string());
                }
                _ => {
                    let value = parse_range(value)
                        .ok_or_else(|| format!("expected a number, or two such as 1-99, on line {}, got: {value}", index + 1))?;
                    names.values.entry(kind.to_string()).or_default().push((value, name.to_string()));
                }
            }

        }

        Ok(names)

    }

    /// The kind of the requests made by this base method, if it makes any.
    pub fn request_kind(&self, method: &str) -> Option<&str> {
        kind_of(&self.requests, method)
    }

    /// The kind of the requests answered by this client method, if it answers any.
    pub fn answer_kind(&self, method: &str) -> Option<&str> {
        kind_of(&self.answers, method)
    }

    /// The name of this value of this kind, if it has one.
    pub fn value_name(&self, kind: &str, value: i64) -> Option<&str> {
        self.values.get(kind)?.iter()
            .find(|(named, _)| named.contains(&value))
            .map(|(_, name)| name.as_str())
    }

    /// The entity type of the vehicle that a player has as it enters a space, if the game has some.
    pub fn vehicle_type(&self) -> Option<&str> {
        self.vehicle_type.as_deref()
    }

}

/// The kind that the first of these methods being this one has, those ending with a `*` being all that start so.
fn kind_of<'a>(methods: &'a [(String, String)], method: &str) -> Option<&'a str> {
    methods.iter()
        .find(|(named, _)| match named.strip_suffix('*') {
            Some(start) => method.starts_with(start),
            None => method == named,
        })
        .map(|(_, kind)| kind.as_str())
}

/// Read a number, or two around a `-` for all those from one to the other.
fn parse_range(text: &str) -> Option<RangeInclusive<i64>> {
    if let Ok(value) = text.parse() {
        return Some(value..=value);
    }
    let (first, last) = text.split_once('-')?;
    Some(first.parse().ok()?..=last.parse().ok()?)
}


#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn values() {
        let names = GameNames::parse("# A comment\n\nstream,50,chat start\nstream,1-99,chat\nresult,-1,FAILURE\n").unwrap();
        assert_eq!(names.value_name("stream", 50), Some("chat start"));
        assert_eq!(names.value_name("stream", 99), Some("chat"));
        assert_eq!(names.value_name("stream", 100), None);
        assert_eq!(names.value_name("result", -1), Some("FAILURE"));
        assert_eq!(names.value_name("other", 1), None);
    }

    #[test]
    fn methods() {
        let names = GameNames::parse("request,ask*,question\nrequest,order,order\nentity,vehicle,Ship\n").unwrap();
        assert_eq!(names.request_kind("askTwice"), Some("question"));
        assert_eq!(names.request_kind("order"), Some("order"));
        assert_eq!(names.request_kind("orderTwice"), None);
        assert_eq!(names.answer_kind("order"), None);
        assert_eq!(names.vehicle_type(), Some("Ship"));
    }

    #[test]
    fn mistakes() {
        assert!(GameNames::parse("stream,1").unwrap_err().contains("line 1"));
        assert!(GameNames::parse("\nstream,one,chat").unwrap_err().contains("line 2"));
    }

}
