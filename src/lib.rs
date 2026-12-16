//! calb: makes a calrs booking page hold exactly a declaration.
//!
//! calrs keeps the booking types, the weekly hours, the booking questions and the host's page
//! profile in its own SQLite database, and its command line sets only a few of them. The
//! declaration (JSON, produced by evaluating the private values file) is applied here in ONE
//! immediate transaction: every difference is listed, a second run changes nothing, and nothing
//! the declaration does not name is removed unless `prune` is asked for (it is only reported).
//!
//! Placeholders written `@NAME@` in the declaration are filled from values handed in at run
//! time; an unfilled one is an error, so a placeholder can never reach a public page.

use anyhow::{anyhow, bail, Context, Result};
use rusqlite::{
    params_from_iter,
    types::{Assign, ValueRef},
    Connection, ToSql, TransactionBehavior,
};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

// ---------------------------------------------------------------- the declaration

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Declaration {
    pub host: Host,
    pub hours: Hours,
    pub common: Common,
    /// A small-print block appended to the description of every type, so the booking page shows it.
    pub fine_print: Option<FinePrint>,
    /// Section title of the types that only exist to offer another length.
    #[serde(default = "default_extra_section")]
    pub extra_length_section: String,
    /// Label of the line that links the other lengths, e.g. "Other lengths".
    #[serde(default = "default_other_lengths_label")]
    pub other_lengths_label: String,
    #[serde(default)]
    pub question_defs: BTreeMap<String, QuestionDef>,
    pub event_types: BTreeMap<String, TypeDecl>,
}

fn default_extra_section() -> String {
    "Other lengths".into()
}
fn default_other_lengths_label() -> String {
    "Other lengths".into()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Host {
    /// The calrs username (it is derived from the sign-in e-mail; calb never creates a user).
    pub username: String,
    pub display_name: String,
    pub title: Option<String>,
    pub bio: Option<String>,
    pub time_zone: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Hours {
    /// `mon` .. `sun` to a list of `["HH:MM", "HH:MM"]` windows.
    pub weekly: BTreeMap<String, Vec<[String; 2]>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Location {
    /// calrs location type: link, webhook_auto, jitsi_auto, phone, in_person, custom, google_meet.
    #[serde(rename = "type")]
    pub kind: String,
    pub value: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Common {
    pub visibility: String,
    pub enabled: bool,
    pub requires_confirmation: bool,
    pub pending_blocks_slot: bool,
    pub pending_expiry_hours: Option<i64>,
    pub min_notice_min: i64,
    pub buffer_before_min: i64,
    pub buffer_after_min: i64,
    pub slot_interval_min: Option<i64>,
    pub booking_horizon_days: Option<i64>,
    pub max_additional_guests: i64,
    pub reminder_minutes: Option<i64>,
    pub notes_mode: String,
    pub calendar_view: String,
    pub location: Location,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FinePrint {
    pub heading: String,
    pub text: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuestionDef {
    pub kind: String,
    pub label: String,
    pub help_text: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TypeDecl {
    pub title: String,
    pub description: Option<String>,
    /// Every length that stays bookable; the first is the default and keeps the slug.
    pub lengths: Vec<i64>,
    /// Slug of the default length; the declaration key when absent.
    pub slug: Option<String>,
    pub position: i64,
    pub visibility: Option<String>,
    pub requires_confirmation: Option<bool>,
    pub pending_expiry_hours: Option<i64>,
    pub buffer_before_min: Option<i64>,
    pub buffer_after_min: Option<i64>,
    pub location: Option<Location>,
    /// `key:required` or `key:optional`, keys from `questionDefs`.
    #[serde(default)]
    pub questions: Vec<String>,
}

// ---------------------------------------------------------------- placeholders

/// Replace every `@NAME@` (NAME = A-Z, 0-9, `_`) by its value. An unknown one is an error unless
/// `allow_unset` (then it stays as written).
pub fn fill_placeholders(
    text: &str,
    values: &BTreeMap<String, String>,
    allow_unset: bool,
) -> Result<String> {
    let mut out = String::with_capacity(text.len());
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'@' {
            let mut j = i + 1;
            while j < b.len()
                && (b[j].is_ascii_uppercase() || b[j].is_ascii_digit() || b[j] == b'_')
            {
                j += 1;
            }
            if j > i + 1 && j < b.len() && b[j] == b'@' {
                let name = &text[i + 1..j];
                match values.get(name) {
                    Some(v) => out.push_str(v),
                    None if allow_unset => out.push_str(&text[i..=j]),
                    None => bail!("the placeholder @{name}@ has no value (pass it with --set-file {name}=PATH or the variable CALB_{name})"),
                }
                i = j + 1;
                continue;
            }
        }
        // copy one full character
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    Ok(out)
}

/// The declaration with every string of the JSON filled.
pub fn load_declaration(
    json: &str,
    values: &BTreeMap<String, String>,
    allow_unset: bool,
) -> Result<Declaration> {
    let mut v: serde_json::Value =
        serde_json::from_str(json).context("the declaration is not JSON")?;
    fn walk(v: &mut serde_json::Value, f: &dyn Fn(&str) -> Result<String>) -> Result<()> {
        match v {
            serde_json::Value::String(s) => *s = f(s)?,
            serde_json::Value::Array(a) => a.iter_mut().try_for_each(|x| walk(x, f))?,
            serde_json::Value::Object(o) => o.values_mut().try_for_each(|x| walk(x, f))?,
            _ => {}
        }
        Ok(())
    }
    walk(&mut v, &|s| fill_placeholders(s, values, allow_unset))?;
    serde_json::from_value(v).context("the declaration has the wrong shape")
}

// ---------------------------------------------------------------- the expanded types

#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    Null,
    Int(i64),
    Text(String),
}

impl Val {
    fn text(s: &Option<String>) -> Val {
        s.clone().map_or(Val::Null, Val::Text)
    }
    fn int(i: Option<i64>) -> Val {
        i.map_or(Val::Null, Val::Int)
    }
    fn show(&self) -> String {
        match self {
            Val::Null => "(none)".into(),
            Val::Int(i) => i.to_string(),
            Val::Text(s) if s.chars().count() > 60 => {
                format!("{:?}...", s.chars().take(60).collect::<String>())
            }
            Val::Text(s) => format!("{s:?}"),
        }
    }
}

impl ToSql for Val {
    fn to_sql(&self, a: Assign<'_>) -> rusqlite::Result<()> {
        match self {
            Val::Null => a.assign_null(),
            Val::Int(i) => a.assign_int(*i),
            Val::Text(s) => s.as_str().to_sql(a),
        }
    }
}

/// One calrs event type as the declaration wants it.
#[derive(Debug, Clone)]
pub struct Want {
    pub slug: String,
    pub columns: Vec<(&'static str, Val)>,
    pub rules: BTreeSet<(i64, String, String)>,
    /// (key, kind, label, help_text, required) in form order.
    pub questions: Vec<(String, String, String, Option<String>, bool)>,
}

const DAYS: [(&str, i64); 7] = [
    ("sun", 0),
    ("mon", 1),
    ("tue", 2),
    ("wed", 3),
    ("thu", 4),
    ("fri", 5),
    ("sat", 6),
];

fn length_slug(base: &str, len: i64) -> String {
    format!("{base}{len}")
}

/// Expand the declaration: one calrs type per entry and per length.
pub fn expand(d: &Declaration) -> Result<Vec<Want>> {
    let mut rules = BTreeSet::new();
    for (name, windows) in &d.hours.weekly {
        let day = DAYS
            .iter()
            .find(|(n, _)| n == name)
            .ok_or_else(|| anyhow!("hours.weekly: unknown day {name:?}"))?
            .1;
        for [s, e] in windows {
            rules.insert((day, s.clone(), e.clone()));
        }
    }
    let mut out = Vec::new();
    let mut entries: Vec<(&String, &TypeDecl)> = d.event_types.iter().collect();
    entries.sort_by_key(|(k, t)| (t.position, (*k).clone()));
    let mut extra_position = 1000;
    for (key, t) in entries {
        if t.lengths.is_empty() {
            bail!("event type {key}: lengths is empty");
        }
        let base = t.slug.clone().unwrap_or_else(|| key.clone());
        let slugs: Vec<String> = t
            .lengths
            .iter()
            .enumerate()
            .map(|(i, l)| {
                if i == 0 {
                    base.clone()
                } else {
                    length_slug(&base, *l)
                }
            })
            .collect();
        let mut questions = Vec::new();
        for q in &t.questions {
            let (qk, mode) = q.split_once(':').ok_or_else(|| {
                anyhow!("event type {key}: question {q:?} is not key:required|optional")
            })?;
            let def = d.question_defs.get(qk).ok_or_else(|| {
                anyhow!("event type {key}: question {qk:?} is not in questionDefs")
            })?;
            let required = match mode {
                "required" => true,
                "optional" => false,
                _ => bail!("event type {key}: question {q:?}: mode must be required or optional"),
            };
            questions.push((
                qk.to_string(),
                def.kind.clone(),
                def.label.clone(),
                def.help_text.clone(),
                required,
            ));
        }
        let loc = t
            .location
            .clone()
            .unwrap_or_else(|| d.common.location.clone());
        for (i, len) in t.lengths.iter().enumerate() {
            let default = i == 0;
            let mut desc = t.description.clone().unwrap_or_default();
            if t.lengths.len() > 1 {
                let links: Vec<String> = t
                    .lengths
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| *j != i)
                    .map(|(j, l)| format!("[{l} minutes](/u/{}/{})", d.host.username, slugs[j]))
                    .collect();
                if !desc.is_empty() {
                    desc.push_str("\n\n");
                }
                desc.push_str(&format!("{}: {}", d.other_lengths_label, links.join(" · ")));
            }
            if let Some(fp) = &d.fine_print {
                if !desc.is_empty() {
                    desc.push_str("\n\n");
                }
                desc.push_str(&format!("**{}:** {}", fp.heading, fp.text));
            }
            let title = if default {
                t.title.clone()
            } else {
                format!("{} ({} min)", t.title, len)
            };
            let position = if default {
                t.position
            } else {
                extra_position += 1;
                extra_position
            };
            let c = &d.common;
            let columns = vec![
                ("title", Val::Text(title)),
                (
                    "description",
                    Val::text(&Some(desc).filter(|s| !s.is_empty())),
                ),
                ("duration_min", Val::Int(*len)),
                ("location_type", Val::Text(loc.kind.clone())),
                ("location_value", Val::text(&loc.value)),
                (
                    "buffer_before",
                    Val::Int(t.buffer_before_min.unwrap_or(c.buffer_before_min)),
                ),
                (
                    "buffer_after",
                    Val::Int(t.buffer_after_min.unwrap_or(c.buffer_after_min)),
                ),
                ("min_notice_min", Val::Int(c.min_notice_min)),
                ("enabled", Val::Int(c.enabled as i64)),
                (
                    "visibility",
                    Val::Text(t.visibility.clone().unwrap_or_else(|| c.visibility.clone())),
                ),
                (
                    "requires_confirmation",
                    Val::Int(t.requires_confirmation.unwrap_or(c.requires_confirmation) as i64),
                ),
                (
                    "pending_blocks_slot",
                    Val::Int(c.pending_blocks_slot as i64),
                ),
                (
                    "pending_expiry_hours",
                    Val::int(t.pending_expiry_hours.or(c.pending_expiry_hours)),
                ),
                ("max_additional_guests", Val::Int(c.max_additional_guests)),
                ("notes_mode", Val::Text(c.notes_mode.clone())),
                (
                    "section",
                    if default {
                        Val::Null
                    } else {
                        Val::Text(d.extra_length_section.clone())
                    },
                ),
                ("page_position", Val::Int(position)),
                ("default_calendar_view", Val::Text(c.calendar_view.clone())),
                ("slot_interval_min", Val::int(c.slot_interval_min)),
                ("booking_horizon_days", Val::int(c.booking_horizon_days)),
                ("reminder_minutes", Val::int(c.reminder_minutes)),
            ];
            out.push(Want {
                slug: slugs[i].clone(),
                columns,
                rules: rules.clone(),
                questions: questions.clone(),
            });
        }
    }
    let mut seen = BTreeSet::new();
    for w in &out {
        if !seen.insert(&w.slug) {
            bail!("two declared types resolve to the slug {:?}", w.slug);
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- applying

#[derive(Debug, Default)]
pub struct Report {
    /// Differences found (and written, unless the run was a check).
    pub changes: Vec<String>,
    /// Things calb saw and did not touch.
    pub notices: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    /// Roll everything back at the end: list the drift only.
    pub check: bool,
    /// Also remove what is not declared inside declared types (questions); never whole types.
    pub prune: bool,
}

fn new_id(tx: &Connection) -> Result<String> {
    Ok(tx.query_row(
        "SELECT lower(hex(randomblob(4)))||'-'||lower(hex(randomblob(2)))||'-4'||substr(lower(hex(randomblob(2))),2)||'-'||substr('89ab',abs(random())%4+1,1)||substr(lower(hex(randomblob(2))),2)||'-'||lower(hex(randomblob(6)))",
        [],
        |r| r.get(0),
    )?)
}

fn val_of(r: ValueRef) -> Val {
    match r {
        ValueRef::Null => Val::Null,
        ValueRef::Integer(i) => Val::Int(i),
        ValueRef::Real(f) => Val::Text(f.to_string()),
        ValueRef::Text(t) => Val::Text(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(_) => Val::Null,
    }
}

fn read_row(
    tx: &Connection,
    table: &str,
    cols: &[&str],
    key_col: &str,
    key: &str,
) -> Result<Option<Vec<Val>>> {
    let sql = format!(
        "SELECT {} FROM {table} WHERE {key_col} = ?",
        cols.join(", ")
    );
    let mut st = tx.prepare(&sql)?;
    let mut rows = st.query([key])?;
    match rows.next()? {
        None => Ok(None),
        Some(r) => Ok(Some(
            (0..cols.len())
                .map(|i| val_of(r.get_ref_unwrap(i)))
                .collect(),
        )),
    }
}

/// Apply the declaration to an open calrs database.
pub fn apply(conn: &mut Connection, d: &Declaration, opts: Options) -> Result<Report> {
    let wants = expand(d)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut rep = Report::default();

    // the host
    let user: Option<(String, Vec<Val>)> = {
        let cols = ["id", "name", "title", "bio", "timezone"];
        read_row(&tx, "users", &cols, "username", &d.host.username)?.map(|r| {
            let id = match &r[0] {
                Val::Text(s) => s.clone(),
                _ => String::new(),
            };
            (id, r)
        })
    };
    let (user_id, cur) = match user {
        Some(x) => x,
        None => {
            let names: Vec<String> = tx
                .prepare("SELECT COALESCE(username, '(none)') FROM users")?
                .query_map([], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?;
            bail!("no calrs user has the username {:?} (users: {}); the host signs in once first, calb never creates a user", d.host.username, names.join(", "));
        }
    };
    let want_host: Vec<(&str, Val)> = vec![
        ("name", Val::Text(d.host.display_name.clone())),
        ("title", Val::text(&d.host.title)),
        ("bio", Val::text(&d.host.bio)),
        ("timezone", Val::Text(d.host.time_zone.clone())),
    ];
    for (i, (col, want)) in want_host.iter().enumerate() {
        let have = &cur[i + 1];
        if have != want {
            rep.changes
                .push(format!("host.{col}: {} -> {}", have.show(), want.show()));
            tx.execute(
                &format!("UPDATE users SET {col} = ?, updated_at = datetime('now') WHERE id = ?"),
                params_from_iter([want as &dyn ToSql, &user_id]),
            )?;
        }
    }
    let account_id: String = tx
        .query_row(
            "SELECT id FROM accounts WHERE user_id = ?",
            [&user_id],
            |r| r.get(0),
        )
        .context("the host has no calrs account")?;

    // the types
    for w in &wants {
        let cols: Vec<&str> = w.columns.iter().map(|(c, _)| *c).collect();
        let existing: Option<(String, Vec<Val>)> = {
            let mut st = tx.prepare(&format!(
                "SELECT id, {} FROM event_types WHERE account_id = ? AND slug = ?",
                cols.join(", ")
            ))?;
            let mut rows = st.query([&account_id, &w.slug])?;
            match rows.next()? {
                None => None,
                Some(r) => Some((
                    r.get(0)?,
                    (0..cols.len())
                        .map(|i| val_of(r.get_ref_unwrap(i + 1)))
                        .collect(),
                )),
            }
        };
        let et_id = match existing {
            None => {
                let id = new_id(&tx)?;
                tx.execute(
                    "INSERT INTO event_types (id, account_id, slug, title, duration_min) VALUES (?, ?, ?, '', 0)",
                    [&id, &account_id, &w.slug],
                )?;
                for (c, v) in &w.columns {
                    tx.execute(
                        &format!("UPDATE event_types SET {c} = ? WHERE id = ?"),
                        params_from_iter([v as &dyn ToSql, &id]),
                    )?;
                }
                rep.changes.push(format!(
                    "type {}: created ({})",
                    w.slug,
                    w.columns
                        .iter()
                        .find(|(c, _)| *c == "title")
                        .map(|(_, v)| v.show())
                        .unwrap_or_default()
                ));
                id
            }
            Some((id, have)) => {
                for ((c, want), have) in w.columns.iter().zip(have.iter()) {
                    if have != want {
                        rep.changes.push(format!(
                            "type {}.{c}: {} -> {}",
                            w.slug,
                            have.show(),
                            want.show()
                        ));
                        tx.execute(
                            &format!("UPDATE event_types SET {c} = ? WHERE id = ?"),
                            params_from_iter([want as &dyn ToSql, &id]),
                        )?;
                    }
                }
                id
            }
        };

        // weekly hours
        let have_rules: BTreeSet<(i64, String, String)> = tx
            .prepare("SELECT day_of_week, start_time, end_time FROM availability_rules WHERE event_type_id = ?")?
            .query_map([&et_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<std::result::Result<_, _>>()?;
        if have_rules != w.rules {
            rep.changes.push(format!(
                "type {}.hours: {} windows -> {} windows",
                w.slug,
                have_rules.len(),
                w.rules.len()
            ));
            tx.execute(
                "DELETE FROM availability_rules WHERE event_type_id = ?",
                [&et_id],
            )?;
            for (day, s, e) in &w.rules {
                let id = new_id(&tx)?;
                tx.execute(
                    "INSERT INTO availability_rules (id, event_type_id, day_of_week, start_time, end_time) VALUES (?, ?, ?, ?, ?)",
                    rusqlite::params![id, et_id, day, s, e],
                )?;
            }
        }

        // booking questions
        let mut have_q: BTreeMap<String, (String, String, String, Option<String>, bool)> =
            BTreeMap::new();
        {
            let mut st = tx.prepare("SELECT id, key, kind, label, help_text, required FROM event_type_questions WHERE event_type_id = ?")?;
            let rows = st.query_map([&et_id], |r| {
                Ok((
                    r.get::<_, String>(1)?,
                    (
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, i64>(5)? != 0,
                    ),
                ))
            })?;
            for r in rows {
                let (k, v) = r?;
                have_q.insert(k, v);
            }
        }
        for (pos, (key, kind, label, help, required)) in w.questions.iter().enumerate() {
            match have_q.remove(key) {
                None => {
                    let id = new_id(&tx)?;
                    tx.execute(
                        "INSERT INTO event_type_questions (id, event_type_id, position, key, kind, label, help_text, required) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                        rusqlite::params![id, et_id, pos as i64, key, kind, label, help, *required as i64],
                    )?;
                    rep.changes
                        .push(format!("type {}.question {key}: created", w.slug));
                }
                Some((id, hk, hl, hh, hr)) => {
                    let pos_have: i64 = tx.query_row(
                        "SELECT position FROM event_type_questions WHERE id = ?",
                        [&id],
                        |r| r.get(0),
                    )?;
                    if &hk != kind
                        || &hl != label
                        || &hh != help
                        || hr != *required
                        || pos_have != pos as i64
                    {
                        rep.changes
                            .push(format!("type {}.question {key}: updated", w.slug));
                        tx.execute(
                            "UPDATE event_type_questions SET position = ?, kind = ?, label = ?, help_text = ?, required = ? WHERE id = ?",
                            rusqlite::params![pos as i64, kind, label, help, *required as i64, id],
                        )?;
                    }
                }
            }
        }
        for (key, (id, ..)) in have_q {
            if opts.prune {
                tx.execute("DELETE FROM event_type_questions WHERE id = ?", [&id])?;
                rep.changes.push(format!(
                    "type {}.question {key}: removed (not declared, --prune)",
                    w.slug
                ));
            } else {
                rep.notices.push(format!(
                    "type {}.question {key}: not declared, left in place (--prune removes it)",
                    w.slug
                ));
            }
        }
    }

    // what the declaration does not name
    let declared: BTreeSet<&str> = wants.iter().map(|w| w.slug.as_str()).collect();
    let all: Vec<String> = tx
        .prepare(
            "SELECT slug FROM event_types WHERE account_id = ? AND team_id IS NULL ORDER BY slug",
        )?
        .query_map([&account_id], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    for slug in all {
        if !declared.contains(slug.as_str()) {
            rep.notices.push(format!(
                "type {slug}: not declared, left in place (calb never removes a whole type)"
            ));
        }
    }

    if opts.check {
        tx.rollback()?;
    } else {
        tx.commit()?;
    }
    Ok(rep)
}
