use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Stamp {
    pub wall: i64,
    pub counter: i32,
    pub device: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub seq: i64,
    pub kind: String,
    pub id: String,
    pub stamp: Stamp,
    pub value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub kind: String,
    pub id: String,
    pub value: Option<String>,
    pub after: Option<Stamp>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub id: String,
    pub value: String,
}

impl Member {
    pub fn new(id: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            value: value.into(),
        }
    }
}

/// The part of the sync store needed by ordered playlist membership.
///
/// Implementations own transactionality and conflict stamping. `write` must
/// apply all edits or return an error without changing the store.
pub trait OrderedListStore {
    type Error;

    fn get(&self, kind: &str, id: &str) -> Result<Option<Change>, Self::Error>;
    fn scan(&self, kind: &str, id_prefix: &str) -> Result<Vec<Change>, Self::Error>;
    fn write(&mut self, edits: Vec<Edit>) -> Result<Vec<Change>, Self::Error>;

    fn value(&self, kind: &str, id: &str) -> Result<Option<String>, Self::Error> {
        Ok(self.get(kind, id)?.and_then(|change| change.value))
    }

    fn put(
        &mut self,
        kind: &str,
        id: &str,
        value: String,
        after: Option<Stamp>,
    ) -> Result<Change, Self::Error> {
        let mut changes = self.write(vec![Edit {
            kind: kind.to_owned(),
            id: id.to_owned(),
            value: Some(value),
            after,
        }])?;
        Ok(changes.remove(0))
    }
}

pub struct OrderedLists;

impl OrderedLists {
    pub fn order_kind(entry_kind: &str) -> String {
        format!("{entry_kind}#order")
    }

    pub fn value_kind(entry_kind: &str) -> String {
        format!("{entry_kind}#value")
    }

    pub fn entry_id(list_id: &str, member_id: &str) -> Result<String, &'static str> {
        if list_id.contains('/') {
            return Err("a list id cannot contain '/'");
        }
        Ok(format!("{list_id}/{member_id}"))
    }

    pub fn list_of(entry_id: &str) -> &str {
        entry_id.split_once('/').map_or(entry_id, |(list, _)| list)
    }

    pub fn member_of(entry_id: &str) -> &str {
        entry_id.split_once('/').map_or("", |(_, member)| member)
    }

    pub fn members<S: OrderedListStore>(
        store: &S,
        entry_kind: &str,
        list_id: &str,
    ) -> Result<Vec<Member>, S::Error> {
        let entries = store.scan(entry_kind, &format!("{list_id}/"))?;
        let values = store.scan(&Self::value_kind(entry_kind), &format!("{list_id}/"))?;
        let order = store.get(&Self::order_kind(entry_kind), list_id)?;
        Ok(Self::resolve(&entries, &values, order.as_ref()))
    }

    pub fn set<S: OrderedListStore>(
        store: &mut S,
        entry_kind: &str,
        list_id: &str,
        wanted: &[Member],
    ) -> Result<Vec<Change>, S::Error> {
        Self::set_with(store, entry_kind, list_id, wanted, canonical_same)
    }

    pub fn set_with<S, F>(
        store: &mut S,
        entry_kind: &str,
        list_id: &str,
        wanted: &[Member],
        same: F,
    ) -> Result<Vec<Change>, S::Error>
    where
        S: OrderedListStore,
        F: Fn(&str, &str) -> bool,
    {
        let wanted = distinct_members(wanted);
        let entries = store
            .scan(entry_kind, &format!("{list_id}/"))?
            .into_iter()
            .map(|change| (Self::member_of(&change.id).to_owned(), change))
            .collect::<HashMap<_, _>>();
        let values = store
            .scan(&Self::value_kind(entry_kind), &format!("{list_id}/"))?
            .into_iter()
            .map(|change| (Self::member_of(&change.id).to_owned(), change))
            .collect::<HashMap<_, _>>();
        let order = store.get(&Self::order_kind(entry_kind), list_id)?;
        let mut edits = Vec::new();
        let mut ids = HashSet::new();

        for member in &wanted {
            ids.insert(member.id.as_str());
            let entry_id = Self::entry_id(list_id, &member.id)
                .expect("list id was already used for existing entries");
            if entries
                .get(&member.id)
                .is_none_or(|entry| entry.value.is_none())
            {
                edits.push(Edit {
                    kind: entry_kind.to_owned(),
                    id: entry_id.clone(),
                    value: Some(PRESENT.to_owned()),
                    after: order.as_ref().map(|change| change.stamp.clone()),
                });
            }
            let current_value = values
                .get(&member.id)
                .and_then(|change| change.value.as_deref());
            if current_value.is_none_or(|current| !same(current, &member.value)) {
                edits.push(Edit {
                    kind: Self::value_kind(entry_kind),
                    id: entry_id,
                    value: Some(member.value.clone()),
                    after: None,
                });
            }
        }

        for (id, entry) in &entries {
            if entry.value.is_some()
                && !ids.contains(id.as_str())
                && values.get(id).is_some_and(|value| value.value.is_some())
            {
                let entry_id = Self::entry_id(list_id, id)
                    .expect("list id was already used for existing entries");
                edits.push(Edit {
                    kind: entry_kind.to_owned(),
                    id: entry_id.clone(),
                    value: None,
                    after: None,
                });
                edits.push(Edit {
                    kind: Self::value_kind(entry_kind),
                    id: entry_id,
                    value: None,
                    after: None,
                });
            }
        }

        let mut out = store.write(edits)?;
        let now = Self::members(store, entry_kind, list_id)?
            .into_iter()
            .map(|member| member.id)
            .collect::<Vec<_>>();
        let target = wanted
            .iter()
            .map(|member| member.id.clone())
            .collect::<Vec<_>>();
        if now != target {
            out.push(Self::put_order(store, entry_kind, list_id, &target)?);
        }
        Ok(out)
    }

    pub fn rebase<S: OrderedListStore>(
        store: &mut S,
        entry_kind: &str,
        list_id: &str,
        base: &[Member],
        app: &[Member],
    ) -> Result<Vec<Change>, S::Error> {
        Self::rebase_with(store, entry_kind, list_id, base, app, canonical_same)
    }

    pub fn rebase_with<S, F>(
        store: &mut S,
        entry_kind: &str,
        list_id: &str,
        base: &[Member],
        app: &[Member],
        same: F,
    ) -> Result<Vec<Change>, S::Error>
    where
        S: OrderedListStore,
        F: Fn(&str, &str) -> bool,
    {
        let before = base
            .iter()
            .map(|member| (member.id.as_str(), member))
            .collect::<HashMap<_, _>>();
        let now = distinct_members(app);
        let now_ids = now
            .iter()
            .map(|member| member.id.as_str())
            .collect::<HashSet<_>>();
        let order = store.get(&Self::order_kind(entry_kind), list_id)?;
        let mut edits = Vec::new();

        for member in &now {
            let entry_id = Self::entry_id(list_id, &member.id)
                .expect("list id was already used for existing entries");
            match before.get(member.id.as_str()) {
                None => {
                    if store.value(entry_kind, &entry_id)?.is_none() {
                        edits.push(Edit {
                            kind: entry_kind.to_owned(),
                            id: entry_id.clone(),
                            value: Some(PRESENT.to_owned()),
                            after: order.as_ref().map(|change| change.stamp.clone()),
                        });
                    }
                    let value_kind = Self::value_kind(entry_kind);
                    let value = store.value(&value_kind, &entry_id)?;
                    if value.is_none_or(|value| !same(&value, &member.value)) {
                        edits.push(Edit {
                            kind: value_kind,
                            id: entry_id,
                            value: Some(member.value.clone()),
                            after: None,
                        });
                    }
                }
                Some(base_member) if !same(&base_member.value, &member.value) => {
                    edits.push(Edit {
                        kind: Self::value_kind(entry_kind),
                        id: entry_id,
                        value: Some(member.value.clone()),
                        after: None,
                    });
                }
                Some(_) => {}
            }
        }

        for member in base {
            if !now_ids.contains(member.id.as_str()) {
                let entry_id = Self::entry_id(list_id, &member.id)
                    .expect("list id was already used for existing entries");
                if store.value(entry_kind, &entry_id)?.is_some() {
                    edits.push(Edit {
                        kind: entry_kind.to_owned(),
                        id: entry_id.clone(),
                        value: None,
                        after: None,
                    });
                }
                let value_kind = Self::value_kind(entry_kind);
                if store.value(&value_kind, &entry_id)?.is_some() {
                    edits.push(Edit {
                        kind: value_kind,
                        id: entry_id,
                        value: None,
                        after: None,
                    });
                }
            }
        }

        let mut out = store.write(edits)?;
        let common = before
            .keys()
            .filter(|id| now_ids.contains(**id))
            .copied()
            .collect::<HashSet<_>>();
        let before_common = base
            .iter()
            .filter(|member| common.contains(member.id.as_str()))
            .map(|member| member.id.as_str())
            .collect::<Vec<_>>();
        let now_common = now
            .iter()
            .filter(|member| common.contains(member.id.as_str()))
            .map(|member| member.id.as_str())
            .collect::<Vec<_>>();
        if before_common != now_common {
            let order = now
                .iter()
                .map(|member| member.id.clone())
                .collect::<Vec<_>>();
            out.push(Self::put_order(store, entry_kind, list_id, &order)?);
        }
        Ok(out)
    }

    pub fn resolve(entries: &[Change], values: &[Change], order: Option<&Change>) -> Vec<Member> {
        struct Live {
            id: String,
            value: String,
            added: Stamp,
        }

        let value_of = values
            .iter()
            .map(|change| (Self::member_of(&change.id), change.value.as_deref()))
            .collect::<HashMap<_, _>>();
        let mut live = HashMap::new();
        for change in entries {
            if change.value.is_none() {
                continue;
            }
            let id = Self::member_of(&change.id);
            if let Some(Some(value)) = value_of.get(id) {
                live.insert(
                    id.to_owned(),
                    Live {
                        id: id.to_owned(),
                        value: (*value).to_owned(),
                        added: change.stamp.clone(),
                    },
                );
            }
        }

        let mut out = Vec::with_capacity(live.len());
        let mut placed = HashSet::new();
        if let Some(order) = order.filter(|change| change.value.is_some()) {
            let order_stamp = &order.stamp;
            if let Some(ids) = order.value.as_deref().and_then(decode_ids) {
                for id in ids {
                    if let Some(member) = live.get(&id) {
                        if member.added < *order_stamp && placed.insert(id) {
                            out.push(Member::new(member.id.clone(), member.value.clone()));
                        }
                    }
                }
            }
        }

        let mut remaining = live
            .into_values()
            .filter(|member| !placed.contains(member.id.as_str()))
            .collect::<Vec<_>>();
        remaining.sort_by(|left, right| left.added.cmp(&right.added).then(left.id.cmp(&right.id)));
        out.extend(
            remaining
                .into_iter()
                .map(|member| Member::new(member.id, member.value)),
        );
        out
    }

    fn put_order<S: OrderedListStore>(
        store: &mut S,
        entry_kind: &str,
        list_id: &str,
        order: &[String],
    ) -> Result<Change, S::Error> {
        let mut latest = store
            .scan(entry_kind, &format!("{list_id}/"))?
            .into_iter()
            .map(|change| change.stamp)
            .max();
        if let Some(order) = store.get(&Self::order_kind(entry_kind), list_id)? {
            if latest.as_ref().is_none_or(|stamp| order.stamp > *stamp) {
                latest = Some(order.stamp);
            }
        }
        store.put(
            &Self::order_kind(entry_kind),
            list_id,
            serde_json::to_string(order).expect("string array serialization cannot fail"),
            latest,
        )
    }
}

pub const PRESENT: &str = "1";

fn distinct_members(members: &[Member]) -> Vec<Member> {
    let mut seen = HashSet::new();
    members
        .iter()
        .filter(|member| seen.insert(member.id.as_str()))
        .cloned()
        .collect()
}

fn decode_ids(value: &str) -> Option<Vec<String>> {
    serde_json::from_str(value).ok()
}

/// Compares JSON values by meaning, matching the Kotlin sync canonicalizer:
/// object keys are sorted, null object fields are omitted, and numeric scale
/// does not affect equality. Non-JSON values compare as their original text.
pub fn canonical_same(left: &str, right: &str) -> bool {
    if left == right {
        return true;
    }
    match (
        serde_json::from_str::<Value>(left),
        serde_json::from_str::<Value>(right),
    ) {
        (Ok(left), Ok(right)) => canonical_json(&left) == canonical_json(&right),
        _ => false,
    }
}

fn canonical_json(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => canonical_number(&value.to_string()),
        Value::String(value) => {
            serde_json::to_string(value).expect("string serialization cannot fail")
        }
        Value::Array(values) => format!(
            "[{}]",
            values
                .iter()
                .map(canonical_json)
                .collect::<Vec<_>>()
                .join(",")
        ),
        Value::Object(values) => {
            let sorted = values.iter().collect::<BTreeMap<_, _>>();
            format!(
                "{{{}}}",
                sorted
                    .into_iter()
                    .filter(|(_, value)| !value.is_null())
                    .map(|(key, value)| format!(
                        "{}:{}",
                        serde_json::to_string(key).expect("key serialization cannot fail"),
                        canonical_json(value)
                    ))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
    }
}

fn canonical_number(number: &str) -> String {
    let (mantissa, exponent) = number
        .find(['e', 'E'])
        .map(|index| (&number[..index], number[index + 1..].parse::<i64>().ok()))
        .unwrap_or((number, Some(0)));
    let Some(exponent) = exponent else {
        return number.to_owned();
    };
    let (negative, unsigned) = mantissa
        .strip_prefix('-')
        .map_or((false, mantissa), |value| (true, value));
    let (integer, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    let mut digits = format!("{integer}{fraction}");
    let leading_zeros = digits.bytes().take_while(|byte| *byte == b'0').count();
    digits.drain(..leading_zeros);
    if digits.is_empty() {
        return "0".to_owned();
    }
    let mut scale = exponent - fraction.len() as i64;
    let original_len = digits.len();
    while digits.ends_with('0') {
        digits.pop();
    }
    scale += (original_len - digits.len()) as i64;
    if negative {
        format!("-{digits}e{scale}")
    } else {
        format!("{digits}e{scale}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::convert::Infallible;

    #[derive(Clone, Default)]
    struct MemoryStore {
        rows: BTreeMap<(String, String), Change>,
        next_wall: i64,
        seq: i64,
        device: String,
    }

    impl MemoryStore {
        fn seed(&mut self, kind: &str, id: &str, stamp: i64, value: Option<&str>) {
            self.rows.insert(
                (kind.to_owned(), id.to_owned()),
                Change {
                    seq: stamp,
                    kind: kind.to_owned(),
                    id: id.to_owned(),
                    stamp: Stamp {
                        wall: stamp,
                        counter: 0,
                        device: "seed".to_owned(),
                    },
                    value: value.map(str::to_owned),
                },
            );
            self.next_wall = self.next_wall.max(stamp);
        }

        fn live_members(&self, entry_kind: &str, list_id: &str) -> Vec<Member> {
            OrderedLists::members(self, entry_kind, list_id).unwrap()
        }

        fn merge_from(&mut self, other: &Self) {
            for (key, incoming) in &other.rows {
                if self
                    .rows
                    .get(key)
                    .is_none_or(|current| incoming.stamp > current.stamp)
                {
                    self.rows.insert(key.clone(), incoming.clone());
                }
            }
            self.next_wall = self.next_wall.max(other.next_wall);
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
            let mut changes = Vec::new();
            for edit in edits {
                self.seq += 1;
                let current = self
                    .rows
                    .get(&(edit.kind.clone(), edit.id.clone()))
                    .map(|change| change.stamp.clone());
                let after = current.into_iter().chain(edit.after).max();
                self.next_wall = self.next_wall.max(after.map_or(0, |stamp| stamp.wall)) + 1;
                let change = Change {
                    seq: self.seq,
                    kind: edit.kind,
                    id: edit.id,
                    stamp: Stamp {
                        wall: self.next_wall,
                        counter: 0,
                        device: if self.device.is_empty() {
                            "local".to_owned()
                        } else {
                            self.device.clone()
                        },
                    },
                    value: edit.value,
                };
                self.rows
                    .insert((change.kind.clone(), change.id.clone()), change.clone());
                changes.push(change);
            }
            Ok(changes)
        }
    }

    #[test]
    fn resolve_orders_older_members_first_and_appends_new_members() {
        let mut store = MemoryStore::default();
        store.seed("songs", "P/a", 1, Some(PRESENT));
        store.seed("songs", "P/b", 2, Some(PRESENT));
        store.seed("songs", "P/c", 4, Some(PRESENT));
        store.seed("songs#value", "P/a", 1, Some("A"));
        store.seed("songs#value", "P/b", 2, Some("B"));
        store.seed("songs#value", "P/c", 4, Some("C"));
        store.seed("songs#order", "P", 3, Some(r#"["b","a","missing","b"]"#));

        assert_eq!(
            store.live_members("songs", "P"),
            vec![
                Member::new("b", "B"),
                Member::new("a", "A"),
                Member::new("c", "C")
            ]
        );
    }

    #[test]
    fn missing_values_and_tombstoned_members_are_excluded() {
        let mut store = MemoryStore::default();
        store.seed("songs", "P/live", 1, Some(PRESENT));
        store.seed("songs", "P/no-value", 2, Some(PRESENT));
        store.seed("songs", "P/deleted", 3, None);
        store.seed("songs#value", "P/live", 1, Some("ok"));
        store.seed("songs#value", "P/deleted", 1, Some("gone"));

        assert_eq!(
            store.live_members("songs", "P"),
            vec![Member::new("live", "ok")]
        );
    }

    #[test]
    fn set_adds_removes_and_reorders_without_rewriting_identical_lists() {
        let mut store = MemoryStore::default();
        let initial = vec![Member::new("a", r#"{"title":"A"}"#), Member::new("b", "B")];
        assert!(!OrderedLists::set(&mut store, "songs", "P", &initial)
            .unwrap()
            .is_empty());
        assert_eq!(store.live_members("songs", "P"), initial);
        assert!(OrderedLists::set(&mut store, "songs", "P", &initial)
            .unwrap()
            .is_empty());

        let reordered = vec![initial[1].clone(), initial[0].clone()];
        OrderedLists::set(&mut store, "songs", "P", &reordered).unwrap();
        assert_eq!(store.live_members("songs", "P"), reordered);

        let only_a = vec![initial[0].clone()];
        OrderedLists::set(&mut store, "songs", "P", &only_a).unwrap();
        assert_eq!(store.live_members("songs", "P"), only_a);
        assert_eq!(store.value("songs", "P/b").unwrap(), None);
        assert_eq!(store.value("songs#value", "P/b").unwrap(), None);
    }

    #[test]
    fn rebase_keeps_unedited_incoming_members_and_applies_local_removal() {
        let mut store = MemoryStore::default();
        store.seed("songs", "P/a", 1, Some(PRESENT));
        store.seed("songs#value", "P/a", 1, Some("A"));
        store.seed("songs", "P/b", 2, Some(PRESENT));
        store.seed("songs#value", "P/b", 2, Some("B"));
        let base = vec![Member::new("a", "A"), Member::new("b", "B")];
        store.seed("songs", "P/incoming", 3, Some(PRESENT));
        store.seed("songs#value", "P/incoming", 3, Some("I"));

        let app = vec![Member::new("b", "B")];
        OrderedLists::rebase(&mut store, "songs", "P", &base, &app).unwrap();
        assert_eq!(
            store.live_members("songs", "P"),
            vec![Member::new("b", "B"), Member::new("incoming", "I")]
        );
    }

    #[test]
    fn concurrent_reorder_and_append_converge_with_new_member_at_end() {
        let mut initial = MemoryStore::default();
        let base = vec![
            Member::new("a", "A"),
            Member::new("b", "B"),
            Member::new("c", "C"),
        ];
        OrderedLists::set(&mut initial, "songs", "P", &base).unwrap();

        let mut phone = initial.clone();
        phone.device = "phone".to_owned();
        let mut pc = initial;
        pc.device = "pc".to_owned();

        let reordered = vec![base[2].clone(), base[1].clone(), base[0].clone()];
        OrderedLists::set(&mut phone, "songs", "P", &reordered).unwrap();
        let mut appended = base.clone();
        appended.push(Member::new("new", "N"));
        OrderedLists::set(&mut pc, "songs", "P", &appended).unwrap();

        phone.merge_from(&pc);
        pc.merge_from(&phone);
        let expected = vec![
            Member::new("c", "C"),
            Member::new("b", "B"),
            Member::new("a", "A"),
            Member::new("new", "N"),
        ];
        assert_eq!(phone.live_members("songs", "P"), expected);
        assert_eq!(pc.live_members("songs", "P"), expected);
    }

    #[test]
    fn canonical_values_ignore_object_order_null_fields_and_numeric_scale() {
        assert!(canonical_same(
            r#"{"b":2.0,"a":null,"c":[1.000]}"#,
            r#"{"c":[1],"b":2}"#
        ));
        assert!(!canonical_same("raw one", "raw two"));
        assert!(!canonical_same(r#"{"a":1}"#, r#"{"a":2}"#));
    }

    #[test]
    fn canonical_numbers_normalize_fractional_and_exponent_forms() {
        assert_eq!(canonical_number("0.0100"), "1e-2");
        assert_eq!(canonical_number("1e-2"), "1e-2");
        assert_eq!(canonical_number("1000.0"), "1e3");
        assert_eq!(canonical_number("10e2"), "1e3");
        assert_eq!(canonical_number("-0.0"), "0");
    }

    #[test]
    fn entry_ids_reject_slashes_in_list_ids_and_keep_member_suffix() {
        assert_eq!(
            OrderedLists::entry_id("list", "member/variant").unwrap(),
            "list/member/variant"
        );
        assert!(OrderedLists::entry_id("list/invalid", "member").is_err());
        assert_eq!(OrderedLists::list_of("list/member/variant"), "list");
        assert_eq!(
            OrderedLists::member_of("list/member/variant"),
            "member/variant"
        );
    }
}
