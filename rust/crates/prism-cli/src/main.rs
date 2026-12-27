use prism_core::{
    sync::{
        Change, Edit, HybridClock, Member, OrderedListError, OrderedListStore, OrderedLists, Stamp,
    },
    RefusalRun,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::io::{self, BufRead, Write};

fn main() {
    if let Err(error) = run(io::stdin().lock(), io::stdout().lock()) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

fn run(input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    let mut engine = Engine::default();
    writeln!(output, "Prism Rust engine console (type help for commands)")?;

    for line in input.lines() {
        let line = line?;
        match execute(&mut engine, &line) {
            Ok(Command::Quit) => break,
            Ok(Command::Output(message)) => writeln!(output, "{message}")?,
            Err(error) => writeln!(output, "error: {error}")?,
        }
    }
    Ok(())
}

#[derive(Default)]
struct Engine {
    playback: RefusalRun,
    store: MemoryStore,
}

struct MemoryStore {
    rows: BTreeMap<(String, String), Change>,
    sequence: i64,
    clock: HybridClock,
}

impl Default for MemoryStore {
    fn default() -> Self {
        Self {
            rows: BTreeMap::new(),
            sequence: 0,
            clock: HybridClock::new("cli"),
        }
    }
}

impl OrderedListStore for MemoryStore {
    type Error = Infallible;

    fn get(&self, kind: &str, id: &str) -> Result<Option<Change>, Self::Error> {
        Ok(self.rows.get(&(kind.to_owned(), id.to_owned())).cloned())
    }

    fn scan(&self, kind: &str, prefix: &str) -> Result<Vec<Change>, Self::Error> {
        Ok(self
            .rows
            .iter()
            .filter(|((row_kind, id), _)| row_kind == kind && id.starts_with(prefix))
            .map(|(_, change)| change.clone())
            .collect())
    }

    fn write(&mut self, edits: Vec<Edit>) -> Result<Vec<Change>, Self::Error> {
        let mut changes = Vec::with_capacity(edits.len());
        for edit in edits {
            self.sequence += 1;
            let after = self
                .rows
                .get(&(edit.kind.clone(), edit.id.clone()))
                .map(|change| change.stamp.clone())
                .into_iter()
                .chain(edit.after)
                .max();
            let change = Change {
                seq: self.sequence,
                kind: edit.kind,
                id: edit.id,
                stamp: self.clock.tick_after(after.as_ref()),
                value: edit.value,
            };
            self.rows
                .insert((change.kind.clone(), change.id.clone()), change.clone());
            changes.push(change);
        }
        Ok(changes)
    }
}

enum Command {
    Output(String),
    Quit,
}

fn execute(engine: &mut Engine, line: &str) -> Result<Command, String> {
    let line = line.trim();
    let (name, args) = line
        .split_once(char::is_whitespace)
        .map_or((line, ""), |(name, args)| (name, args.trim()));
    match name {
        "" => Ok(Command::Output(String::new())),
        "quit" => Ok(Command::Quit),
        "help" => Ok(Command::Output(
            "Commands: refused, heard, status, clock [tick|receive WALL COUNTER DEVICE], playlist LIST, add LIST MEMBER JSON, remove LIST MEMBER, reorder LIST MEMBER..., help, quit".to_owned(),
        )),
        "refused" if args.is_empty() => {
            let stopped = engine.playback.refused();
            Ok(Command::Output(format!(
                "in_a_row={} holds_autoplay={} stopped={stopped}",
                engine.playback.in_a_row(),
                engine.playback.holds_autoplay()
            )))
        }
        "heard" if args.is_empty() => {
            let autoplay_was_held = engine.playback.over();
            Ok(Command::Output(format!(
                "in_a_row={} holds_autoplay={} autoplay_was_held={autoplay_was_held}",
                engine.playback.in_a_row(),
                engine.playback.holds_autoplay()
            )))
        }
        "status" if args.is_empty() => Ok(Command::Output(format!(
            "in_a_row={} holds_autoplay={}",
            engine.playback.in_a_row(),
            engine.playback.holds_autoplay()
        ))),
        "clock" if args.is_empty() => Ok(Command::Output(format!(
            "last={}",
            engine.store.clock.last()
        ))),
        "clock" if args == "tick" => Ok(Command::Output(format!(
            "stamp={}",
            engine.store.clock.tick()
        ))),
        "clock" if args.starts_with("receive ") => {
            let fields = args["receive ".len()..].split_whitespace().collect::<Vec<_>>();
            if fields.len() != 3 {
                return Err("usage: clock receive WALL COUNTER DEVICE".to_owned());
            }
            let wall = fields[0]
                .parse::<i64>()
                .map_err(|error| format!("invalid wall time: {error}"))?;
            let counter = fields[1]
                .parse::<i32>()
                .map_err(|error| format!("invalid counter: {error}"))?;
            let remote = Stamp {
                wall,
                counter,
                device: fields[2].to_owned(),
            };
            engine.store.clock.receive(&remote);
            Ok(Command::Output(format!(
                "last={}",
                engine.store.clock.last()
            )))
        }
        "playlist" => {
            let list_id = required_single_arg(args, "playlist LIST")?;
            validate_list_id(list_id)?;
            let members = OrderedLists::members(&engine.store, "playlist-song", list_id)
                .map_err(infallible_error)?;
            let json_members = members
                .into_iter()
                .map(|member| {
                    let value = serde_json::from_str::<Value>(&member.value)
                        .unwrap_or(Value::String(member.value));
                    json!({ "id": member.id, "value": value })
                })
                .collect::<Vec<_>>();
            Ok(Command::Output(
                serde_json::to_string(&json_members).expect("JSON value serialization cannot fail"),
            ))
        }
        "add" => {
            let (list_id, member_id, value) = parse_add(args)?;
            validate_list_id(list_id)?;
            let value = serde_json::from_str::<Value>(value)
                .map_err(|error| format!("value must be valid JSON: {error}"))?
                .to_string();
            let mut members = OrderedLists::members(&engine.store, "playlist-song", list_id)
                .map_err(infallible_error)?;
            if let Some(existing) = members.iter_mut().find(|member| member.id == member_id) {
                existing.value = value;
            } else {
                members.push(Member::new(member_id, value));
            }
            OrderedLists::set(&mut engine.store, "playlist-song", list_id, &members)
                .map_err(ordered_list_error)?;
            Ok(Command::Output(format!("saved {} songs", members.len())))
        }
        "remove" => {
            let (list_id, member_id) = parse_two_args(args, "remove LIST MEMBER")?;
            validate_list_id(list_id)?;
            let mut members = OrderedLists::members(&engine.store, "playlist-song", list_id)
                .map_err(infallible_error)?;
            let before = members.len();
            members.retain(|member| member.id != member_id);
            if members.len() == before {
                return Err(format!("song {member_id} is not in playlist {list_id}"));
            }
            OrderedLists::set(&mut engine.store, "playlist-song", list_id, &members)
                .map_err(ordered_list_error)?;
            Ok(Command::Output(format!("saved {} songs", members.len())))
        }
        "reorder" => {
            let (list_id, member_ids) = parse_reorder(args)?;
            validate_list_id(list_id)?;
            let current = OrderedLists::members(&engine.store, "playlist-song", list_id)
                .map_err(infallible_error)?;
            if member_ids.len() != current.len() {
                return Err("reorder needs every playlist member exactly once".to_owned());
            }
            let mut ordered = Vec::with_capacity(current.len());
            for id in member_ids {
                let Some(index) = current.iter().position(|member| member.id == id) else {
                    return Err(format!("song {id} is not in playlist {list_id}"));
                };
                ordered.push(current[index].clone());
            }
            if ordered.iter().map(|member| &member.id).collect::<std::collections::HashSet<_>>().len()
                != current.len()
            {
                return Err("reorder needs every playlist member exactly once".to_owned());
            }
            OrderedLists::set(&mut engine.store, "playlist-song", list_id, &ordered)
                .map_err(ordered_list_error)?;
            Ok(Command::Output(format!("saved {} songs", ordered.len())))
        }
        _ => Err(format!("unknown command or invalid arguments: {line}; type help")),
    }
}

fn infallible_error(error: Infallible) -> String {
    match error {}
}

fn ordered_list_error(error: OrderedListError<Infallible>) -> String {
    match error {
        OrderedListError::InvalidListId => "list id cannot contain '/'".to_owned(),
        OrderedListError::Store(error) => match error {},
    }
}

fn required_single_arg<'a>(args: &'a str, usage: &str) -> Result<&'a str, String> {
    if args.is_empty() || args.chars().any(char::is_whitespace) {
        Err(format!("usage: {usage}"))
    } else {
        Ok(args)
    }
}

fn validate_list_id(list_id: &str) -> Result<(), String> {
    OrderedLists::entry_id(list_id, "")
        .map(|_| ())
        .map_err(str::to_owned)
}

fn parse_add(args: &str) -> Result<(&str, &str, &str), String> {
    let (list_id, rest) = args
        .split_once(char::is_whitespace)
        .ok_or_else(|| "usage: add LIST MEMBER JSON".to_owned())?;
    let rest = rest.trim_start();
    let (member_id, value) = rest
        .split_once(char::is_whitespace)
        .ok_or_else(|| "usage: add LIST MEMBER JSON".to_owned())?;
    let value = value.trim();
    if list_id.is_empty() || member_id.is_empty() || value.is_empty() {
        return Err("usage: add LIST MEMBER JSON".to_owned());
    }
    Ok((list_id, member_id, value))
}

fn parse_two_args<'a>(args: &'a str, usage: &str) -> Result<(&'a str, &'a str), String> {
    let (first, second) = args
        .split_once(char::is_whitespace)
        .ok_or_else(|| format!("usage: {usage}"))?;
    let second = second.trim();
    if first.is_empty() || second.is_empty() || second.chars().any(char::is_whitespace) {
        return Err(format!("usage: {usage}"));
    }
    Ok((first, second))
}

fn parse_reorder(args: &str) -> Result<(&str, Vec<&str>), String> {
    let (list_id, members) = args
        .split_once(char::is_whitespace)
        .ok_or_else(|| "usage: reorder LIST MEMBER...".to_owned())?;
    let members = members.split_whitespace().collect::<Vec<_>>();
    if list_id.is_empty() || members.is_empty() {
        return Err("usage: reorder LIST MEMBER...".to_owned());
    }
    Ok((list_id, members))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_reports_autoplay_hold_and_reset() {
        let commands = "refused\nrefused\nrefused\nstatus\nheard\nstatus\nquit\n";
        let mut output = Vec::new();
        run(commands.as_bytes(), &mut output).unwrap();
        let output = String::from_utf8(output).unwrap();

        assert!(output.contains("in_a_row=3 holds_autoplay=true"));
        assert!(output.contains("in_a_row=0 holds_autoplay=false autoplay_was_held=true"));
    }

    #[test]
    fn console_runs_playlist_add_list_reorder_and_remove() {
        let commands = concat!(
            "add road-trip first {\"title\":\"First\"}\n",
            "add road-trip second {\"title\":\"Second\"}\n",
            "reorder road-trip second first\n",
            "playlist road-trip\n",
            "remove road-trip second\n",
            "playlist road-trip\n",
            "quit\n"
        );
        let mut output = Vec::new();
        run(commands.as_bytes(), &mut output).unwrap();
        let output = String::from_utf8(output).unwrap();

        assert!(output.contains(
            r#"[{"id":"second","value":{"title":"Second"}},{"id":"first","value":{"title":"First"}}]"#
        ));
        assert!(output.contains(r#"[{"id":"first","value":{"title":"First"}}]"#));
    }

    #[test]
    fn console_rejects_an_incomplete_reorder() {
        let commands = concat!(
            "add road-trip first {\"title\":\"First\"}\n",
            "add road-trip second {\"title\":\"Second\"}\n",
            "reorder road-trip first\n",
            "quit\n"
        );
        let mut output = Vec::new();
        run(commands.as_bytes(), &mut output).unwrap();
        let output = String::from_utf8(output).unwrap();
        assert!(output.contains("error: reorder needs every playlist member exactly once"));
    }

    #[test]
    fn console_exercises_hybrid_clock_and_remote_skew_limit() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let near = now + 1_000;
        let far = now + 3 * 60 * 60 * 1_000;
        let commands = format!(
            "clock receive {near} 0 remote\nclock\nclock receive {far} 0 fast\nclock\nquit\n"
        );
        let mut output = Vec::new();
        run(commands.as_bytes(), &mut output).unwrap();
        let output = String::from_utf8(output).unwrap();

        assert_eq!(output.matches(&format!("last={near}.0@cli")).count(), 4);
    }
}
