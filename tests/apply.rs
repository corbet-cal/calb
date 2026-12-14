use calb::{apply, load_declaration, Options};
use rusqlite::Connection;
use std::collections::BTreeMap;

// A calrs database reduced to the columns calb touches (the real schema is proven by tests/real.sh).
const SCHEMA: &str = "
CREATE TABLE users (id TEXT PRIMARY KEY, username TEXT, name TEXT NOT NULL, title TEXT, bio TEXT, timezone TEXT NOT NULL DEFAULT 'UTC', updated_at TEXT);
CREATE TABLE accounts (id TEXT PRIMARY KEY, user_id TEXT);
CREATE TABLE event_types (id TEXT PRIMARY KEY, account_id TEXT NOT NULL, slug TEXT NOT NULL, title TEXT NOT NULL, description TEXT, duration_min INTEGER NOT NULL,
  location_type TEXT NOT NULL DEFAULT 'link', location_value TEXT, buffer_before INTEGER DEFAULT 0, buffer_after INTEGER DEFAULT 0, min_notice_min INTEGER DEFAULT 60,
  enabled INTEGER NOT NULL DEFAULT 1, visibility TEXT NOT NULL DEFAULT 'public', requires_confirmation INTEGER NOT NULL DEFAULT 0, pending_blocks_slot INTEGER NOT NULL DEFAULT 1,
  pending_expiry_hours INTEGER, max_additional_guests INTEGER NOT NULL DEFAULT 0, notes_mode TEXT NOT NULL DEFAULT 'optional', section TEXT, page_position INTEGER,
  default_calendar_view TEXT NOT NULL DEFAULT 'month', slot_interval_min INTEGER, booking_horizon_days INTEGER, reminder_minutes INTEGER, team_id TEXT, UNIQUE(account_id, slug));
CREATE TABLE availability_rules (id TEXT PRIMARY KEY, event_type_id TEXT NOT NULL, day_of_week INTEGER NOT NULL, start_time TEXT NOT NULL, end_time TEXT NOT NULL);
CREATE TABLE event_type_questions (id TEXT PRIMARY KEY, event_type_id TEXT NOT NULL, position INTEGER NOT NULL, key TEXT NOT NULL, kind TEXT NOT NULL, label TEXT NOT NULL,
  help_text TEXT, required INTEGER NOT NULL DEFAULT 0, UNIQUE (event_type_id, key));
INSERT INTO users (id, username, name) VALUES ('u1', 'host', 'Someone');
INSERT INTO accounts (id, user_id) VALUES ('a1', 'u1');
INSERT INTO event_types (id, account_id, slug, title, duration_min) VALUES ('t0', 'a1', 'meeting', 'Meeting', 30);
";

fn db() -> Connection {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(SCHEMA).unwrap();
    c
}

fn values() -> BTreeMap<String, String> {
    [
        ("RIVERSIDE_STUDIO_URL", "https://studio.example/room"),
        ("FINE_PRINT", "Fine words."),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

fn decl_json() -> String {
    std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/declaration.json"
    ))
    .unwrap()
}

#[test]
fn apply_twice_then_one_change() {
    let mut c = db();
    let d = load_declaration(&decl_json(), &values(), false).unwrap();
    let r1 = apply(&mut c, &d, Options::default()).unwrap();
    assert!(
        r1.changes
            .iter()
            .any(|x| x.contains("type coffee30: created")),
        "{:?}",
        r1.changes
    );
    let n: i64 = c
        .query_row("SELECT count(*) FROM event_types", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        n,
        1 + 11,
        "meeting + coffee x3, consulting, coworking, interview x3, primer x2, private"
    );
    let rules: i64 = c
        .query_row("SELECT count(*) FROM availability_rules", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rules, 11 * 7);
    let r2 = apply(&mut c, &d, Options::default()).unwrap();
    assert!(
        r2.changes.is_empty(),
        "second run must change nothing: {:?}",
        r2.changes
    );
    assert!(r2
        .notices
        .iter()
        .any(|x| x.contains("type meeting: not declared")));

    // change one value: exactly one change
    let mut d2 = d.clone();
    d2.common.min_notice_min = 90;
    let r3 = apply(
        &mut c,
        &d2,
        Options {
            check: true,
            prune: false,
        },
    )
    .unwrap();
    assert_eq!(
        r3.changes.len(),
        11,
        "check lists the drift of every type: {:?}",
        r3.changes
    );
    // a check rolled back: the database is unchanged
    let r4 = apply(&mut c, &d, Options::default()).unwrap();
    assert!(r4.changes.is_empty());
    let mut d3 = d.clone();
    d3.event_types.get_mut("coworking").unwrap().title = "Coworking Hour".into();
    let r5 = apply(&mut c, &d3, Options::default()).unwrap();
    assert_eq!(
        r5.changes,
        vec!["type coworking.title: \"Coworking\" -> \"Coworking Hour\"".to_string()]
    );
}

#[test]
fn lengths_become_linked_types() {
    let mut c = db();
    let d = load_declaration(&decl_json(), &values(), false).unwrap();
    apply(&mut c, &d, Options::default()).unwrap();
    let (title, desc, section, dur): (String, String, Option<String>, i64) = c
        .query_row("SELECT title, description, section, duration_min FROM event_types WHERE slug = 'coffee30'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap();
    assert_eq!(title, "Coffee Chat (30 min)");
    assert_eq!(dur, 30);
    assert_eq!(section.as_deref(), Some("Other lengths"));
    assert!(
        desc.contains("[15 minutes](/u/host/coffee)")
            && desc.contains("[45 minutes](/u/host/coffee45)"),
        "{desc}"
    );
    assert!(desc.ends_with("**Small print:** Fine words."), "{desc}");
    let default_section: Option<String> = c
        .query_row(
            "SELECT section FROM event_types WHERE slug = 'coffee'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(default_section, None);
}

#[test]
fn placeholder_unfilled_is_an_error() {
    let e = load_declaration(&decl_json(), &BTreeMap::new(), false)
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("@FINE_PRINT@") || e.contains("@RIVERSIDE_STUDIO_URL@"),
        "{e}"
    );
    assert!(load_declaration(&decl_json(), &BTreeMap::new(), true).is_ok());
}

#[test]
fn unknown_user_is_named_not_created() {
    let mut c = db();
    let mut d = load_declaration(&decl_json(), &values(), false).unwrap();
    d.host.username = "nobody".into();
    let e = apply(&mut c, &d, Options::default())
        .unwrap_err()
        .to_string();
    assert!(e.contains("host"), "{e}");
}

#[test]
fn undeclared_question_is_reported_and_pruned_on_request() {
    let mut c = db();
    let d = load_declaration(&decl_json(), &values(), false).unwrap();
    apply(&mut c, &d, Options::default()).unwrap();
    c.execute("INSERT INTO event_type_questions (id, event_type_id, position, key, kind, label) SELECT 'q9', id, 9, 'extra', 'short_text', 'Extra' FROM event_types WHERE slug = 'coffee'", []).unwrap();
    let r = apply(&mut c, &d, Options::default()).unwrap();
    assert!(
        r.changes.is_empty() && r.notices.iter().any(|n| n.contains("question extra")),
        "{r:?}"
    );
    let r = apply(
        &mut c,
        &d,
        Options {
            check: false,
            prune: true,
        },
    )
    .unwrap();
    assert_eq!(r.changes.len(), 1);
    let n: i64 = c
        .query_row(
            "SELECT count(*) FROM event_type_questions WHERE key = 'extra'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 0);
}
