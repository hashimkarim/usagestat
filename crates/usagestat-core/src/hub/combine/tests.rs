use super::*;
use crate::hub::{Address, LineNote, MergeError, Reading, ReadingRecord, Report, Source, Trust};
use crate::model::ProviderState;
use crate::{MetricLine, ProgressFormat, UsageSnapshot};
use serde_json::Value;

fn at(text: &str) -> DateTime<Utc> {
    format!("2026-12-{text}Z").parse().unwrap()
}

fn now() -> DateTime<Utc> {
    at("19T16:30:00")
}

fn key(user: &str) -> Option<String> {
    crate::hub::account_key("claude", &[user, "org"])
}

/// A Claude reading with one limit and an estimated Today line.
fn reading(instance: &str, account: Option<String>, used: f64, fetched: &str) -> Reading {
    let mut snapshot = UsageSnapshot::error("x", "Claude", "x");
    snapshot.source = None;
    snapshot.state = Some(ProviderState::Ready);
    snapshot.fetched_at = at(fetched);
    snapshot.metrics = vec![
        MetricLine::Progress {
            label: "Weekly".into(),
            used,
            limit: 100.0,
            format: ProgressFormat::Percent,
            resets_at: Some(at("23T08:00:00")),
            period_duration_ms: None,
            detail: None,
            color: None,
        },
        MetricLine::Text {
            label: "Today".into(),
            value: "$1".into(),
            color: None,
            subtitle: None,
        },
    ];
    let record = ReadingRecord {
        lines: vec![
            LineNote::default(),
            LineNote {
                id: None,
                estimated: true,
            },
        ],
        ..Default::default()
    };
    Reading {
        instance: instance.into(),
        provider_id: "claude".into(),
        display_name: "Claude".into(),
        account_key: account,
        status_page_url: Some("http://status.example/".into()),
        usage_dashboard_url: Some("https://claude.ai/settings/usage".into()),
        snapshot: HubSnapshot::new(&snapshot, &record, "claude"),
    }
}

fn failed(instance: &str, account: Option<String>, fetched: &str) -> Reading {
    let mut reading = reading(instance, account, 0.0, fetched);
    let mut snapshot = UsageSnapshot::error("x", "Claude", "timed out");
    snapshot.fetched_at = at(fetched);
    reading.snapshot = HubSnapshot::new(&snapshot, &ReadingRecord::default(), "claude");
    reading
}

fn source(complete: bool, days: &[(&str, f64)]) -> Source {
    Source {
        provider_id: "claude".into(),
        complete,
        daily: days
            .iter()
            .map(|(day, cost)| {
                let mut row = CostRow::empty(format!("2026-12-{day}").parse().unwrap());
                row.total_cost = *cost;
                row.total_tokens = 10;
                row
            })
            .collect(),
    }
}

fn report(sequence: u64, readings: Vec<Reading>, sources: Vec<Source>) -> Report {
    Report {
        schema: "usagestat.hub-report.v1".into(),
        sequence,
        version: "2.6.0".into(),
        is_final: false,
        readings,
        sources,
    }
}

fn machine(id: &str, when: &str, readings: Vec<Reading>, sources: Vec<Source>) -> Machine {
    let mut machine = Machine::new(id, at(when));
    machine
        .merge(report(1, readings, sources), at(when))
        .unwrap();
    machine
}

fn document(machines: &[Machine], now: DateTime<Utc>) -> Value {
    let order = ["claude".to_string()];
    let hub = Hub {
        info: HubInfo {
            id: "hub".into(),
            name: "hub".into(),
            version: "2.6.0".into(),
            addresses: vec![Address {
                url: "https://192.168.1.20:6738".into(),
                trust: Trust::Pin,
            }],
        },
        names: &BTreeMap::new(),
        provider_order: &order,
    };
    serde_json::to_value(snapshot(machines, &hub, now)).unwrap()
}

fn names(document: &Value) -> Vec<&str> {
    document["providers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["displayName"].as_str().unwrap())
        .collect()
}

#[test]
fn one_account_on_two_machines_is_one_entry_with_the_newest_limits_and_added_costs() {
    let document = document(
        &[
            machine(
                "agent-1",
                "19T16:28:00",
                vec![reading("aaaaaaaa", key("a"), 42.0, "19T16:27:00")],
                vec![source(true, &[("18", 1.0), ("19", 2.0)])],
            ),
            machine(
                "hub",
                "19T16:30:00",
                vec![reading("bbbbbbbb", key("a"), 40.0, "19T16:20:00")],
                vec![source(true, &[("19", 3.0)])],
            ),
        ],
        now(),
    );
    let entry = &document["providers"][0];
    assert_eq!(document["providers"].as_array().unwrap().len(), 1);
    assert_eq!(entry["machines"], serde_json::json!(["hub", "agent-1"]));
    assert_eq!(entry["snapshot"]["metrics"][0]["used"], 42.0);
    assert_eq!(
        entry["snapshot"]["metrics"].as_array().unwrap().len(),
        1,
        "one machine's Today line must not sit beside the combined total"
    );
    assert_eq!(entry["statusPageUrl"], Value::Null, "only HTTPS links");
    let costs = &document["costs"]["claude"];
    assert_eq!(costs["daily"][0]["totalCost"], 1.0);
    assert_eq!(costs["daily"][1]["totalCost"], 5.0);
    assert_eq!(costs["totals"]["totalCost"], 6.0);
    assert_eq!(costs["totals"]["costKnown"], true);
    assert!(!document.to_string().contains(&key("a").unwrap()));
}

#[test]
fn different_or_unknown_accounts_stay_apart_with_distinct_names() {
    let mut team = reading("aaaaaaaa", key("b"), 1.0, "19T16:27:00");
    team.snapshot.plan = Some("Team".into());
    let mut max = reading("bbbbbbbb", key("a"), 2.0, "19T16:27:00");
    max.snapshot.plan = Some("Max".into());
    let machines = [
        machine("hub", "19T16:30:00", vec![max, team], vec![]),
        machine(
            "agent-1",
            "19T16:30:00",
            vec![
                reading("cccccccc", None, 3.0, "19T16:27:00"),
                reading("dddddddd", None, 4.0, "19T16:27:00"),
            ],
            vec![],
        ),
    ];
    let document = document(&machines, now());
    assert_eq!(
        names(&document),
        [
            "Claude (Max)",
            "Claude (Team)",
            "Claude · agent-1",
            "Claude · agent-1 #2"
        ]
    );
    assert_eq!(document["providers"][2]["key"], "claude:m-agent-1-cccccccc");
    assert_eq!(
        document["providers"][0]["snapshot"]["metrics"]
            .as_array()
            .unwrap()
            .len(),
        2,
        "without costs the Today line stays"
    );
}

#[test]
fn an_error_hides_good_limits_only_once_they_are_stale() {
    let mut agent = machine(
        "agent-1",
        "19T16:20:00",
        vec![reading("aaaaaaaa", key("a"), 42.0, "19T16:20:00")],
        vec![],
    );
    agent
        .merge(
            report(2, vec![failed("aaaaaaaa", key("a"), "19T16:25:00")], vec![]),
            at("19T16:25:00"),
        )
        .unwrap();
    let shown = |now| document(std::slice::from_ref(&agent), now)["providers"][0].clone();
    assert_eq!(
        shown(at("19T16:39:00"))["snapshot"]["metrics"][0]["used"],
        42.0
    );
    assert_eq!(shown(at("19T16:41:00"))["snapshot"]["source"], "error");

    // The failed reading is for another account, so the old limits are not its own.
    let mut switched = agent.clone();
    switched
        .merge(
            report(3, vec![failed("aaaaaaaa", key("b"), "19T16:26:00")], vec![]),
            at("19T16:26:00"),
        )
        .unwrap();
    let entry = &document(&[switched], at("19T16:30:00"))["providers"][0];
    assert_eq!(entry["snapshot"]["source"], "error");
}

#[test]
fn old_and_repeated_reports_change_nothing() {
    let mut agent = machine(
        "agent-1",
        "19T16:00:00",
        vec![reading("aaaaaaaa", key("a"), 1.0, "19T16:00:00")],
        vec![source(true, &[("19", 1.0)])],
    );
    let kept = agent.clone();
    assert_eq!(
        agent.merge(report(0, vec![], vec![]), now()),
        Err(MergeError::Old)
    );
    assert_eq!(agent, kept);
    agent.merge(report(1, vec![], vec![]), now()).unwrap();
    assert_eq!(agent.readings, kept.readings);
    assert_eq!(agent.last_report_at, now());
}

#[test]
fn a_restarting_machine_keeps_its_history_but_its_costs_are_a_lower_bound() {
    let mut agent = machine(
        "agent-1",
        "19T16:00:00",
        vec![],
        vec![source(true, &[("18", 4.0)])],
    );
    agent
        .merge(report(2, vec![], vec![source(false, &[])]), now())
        .unwrap();
    let document = document(&[agent], now());
    let costs = &document["costs"]["claude"];
    assert_eq!(costs["totals"]["totalCost"], 4.0);
    assert_eq!(costs["totals"]["costKnown"], false);
    assert_eq!(costs["daily"].as_array().unwrap().len(), 30);
}

#[test]
fn a_silent_machine_makes_only_the_days_it_missed_uncertain() {
    let agent = machine(
        "agent-1",
        "17T12:00:00",
        vec![reading("aaaaaaaa", None, 1.0, "17T12:00:00")],
        vec![source(true, &[("16", 1.0), ("17", 1.0)])],
    );
    let known = |document: &Value| -> Vec<(String, bool)> {
        document["costs"]["claude"]["daily"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    row["date"].as_str().unwrap()[8..].to_string(),
                    row["costKnown"].as_bool().unwrap(),
                )
            })
            .collect()
    };
    let silent = document(std::slice::from_ref(&agent), now());
    assert_eq!(
        known(&silent),
        [
            ("16".into(), true),
            ("17".into(), false),
            ("18".into(), false),
            ("19".into(), false)
        ]
    );
    assert_eq!(silent["machines"][0]["stale"], true);
    assert_eq!(silent["providers"].as_array().unwrap().len(), 1);

    let retired = document(&[agent], at("25T12:00:00"));
    assert_eq!(known(&retired), [("16".into(), true), ("17".into(), false)]);
    assert!(retired["providers"].as_array().unwrap().is_empty());
}

#[test]
fn a_final_report_keeps_costs_and_removes_readings() {
    let mut agent = machine(
        "agent-1",
        "18T12:00:00",
        vec![reading("aaaaaaaa", None, 1.0, "18T12:00:00")],
        vec![],
    );
    let mut last = report(
        2,
        vec![reading("aaaaaaaa", None, 1.0, "18T12:00:00")],
        vec![source(true, &[("18", 2.0)])],
    );
    last.is_final = true;
    agent
        .receive(last.clone(), "old", at("18T13:00:00"))
        .unwrap();
    agent.receive(last, "old", at("18T13:00:01")).unwrap();
    assert_eq!(
        agent.receive(report(3, vec![], vec![]), "old", now()),
        Err(MergeError::SignedOff)
    );
    let mut back = agent.clone();
    back.receive(report(3, vec![], vec![]), "new", now())
        .unwrap();
    assert!(!back.is_final);
    back.receive(report(4, vec![], vec![]), "old", now())
        .expect("only the sign-off disables a token here");
    let document = document(&[agent], now());
    assert!(document["providers"].as_array().unwrap().is_empty());
    assert_eq!(document["costs"]["claude"]["totals"]["totalCost"], 2.0);
    assert_eq!(document["costs"]["claude"]["totals"]["costKnown"], true);
}

#[test]
fn a_clock_running_ahead_does_not_win_forever() {
    let agent = machine(
        "agent-1",
        "19T16:00:00",
        vec![reading("aaaaaaaa", key("a"), 1.0, "29T00:00:00")],
        vec![],
    );
    let hub = machine(
        "hub",
        "19T16:30:00",
        vec![reading("bbbbbbbb", key("a"), 2.0, "19T16:29:00")],
        vec![],
    );
    let document = document(&[agent, hub], now());
    assert_eq!(
        document["providers"][0]["snapshot"]["metrics"][0]["used"],
        2.0
    );
}

#[test]
fn machine_order_does_not_matter_and_keys_stay_when_machines_leave() {
    let all = [
        machine(
            "hub",
            "19T16:30:00",
            vec![reading("aaaaaaaa", key("a"), 1.0, "19T16:27:00")],
            vec![source(true, &[("19", 1.0)])],
        ),
        machine(
            "agent-1",
            "19T16:29:00",
            // The same moment as the hub's reading, so only a fixed rule decides.
            vec![
                reading("bbbbbbbb", key("a"), 2.0, "19T16:27:00"),
                reading("cccccccc", key("b"), 3.0, "19T16:27:00"),
            ],
            vec![source(true, &[("18", 2.0)])],
        ),
        machine(
            "agent-2",
            "19T16:28:00",
            vec![reading("dddddddd", None, 4.0, "19T16:27:00")],
            vec![source(false, &[("19", 4.0)])],
        ),
    ];
    let first = document(&all, now());
    for order in [[0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
        assert_eq!(document(&order.map(|i| all[i].clone()), now()), first);
    }
    let keys = |document: &Value| -> Vec<String> {
        let entries = document["providers"].as_array().unwrap();
        let keys = entries.iter().map(|e| e["key"].to_string());
        keys.collect()
    };
    let before = keys(&first);
    let after = keys(&document(&all[1..], now()));
    assert_eq!(before.len(), 3);
    assert!(after.len() == 3 && after.iter().all(|key| before.contains(key)));
}

#[test]
fn malformed_reports_are_refused() {
    let good = report(
        1,
        vec![reading("aaaaaaaa", key("a"), 1.0, "19T16:00:00")],
        vec![source(true, &[("19", 1.0)])],
    );
    let parse = |edit: &dyn Fn(&mut Value)| {
        let mut value = serde_json::to_value(&good).unwrap();
        edit(&mut value);
        Report::parse(value.to_string().as_bytes())
    };
    assert_eq!(parse(&|_| ()).unwrap(), good);
    let edits: [&dyn Fn(&mut Value); 7] = [
        &|v| v["schema"] = "usagestat.hub-report.v2".into(),
        &|v| v["readings"][0]["instance"] = "../../..".into(),
        &|v| v["readings"][0]["accountKey"] = "short".into(),
        &|v| v["readings"][0]["snapshot"]["providerId"] = "codex".into(),
        &|v| v["sources"][0]["daily"][0]["totalCost"] = (-1).into(),
        &|v| {
            let row = v["sources"][0]["daily"][0].clone();
            v["sources"][0]["daily"].as_array_mut().unwrap().push(row);
        },
        &|v| {
            let reading = v["readings"][0].clone();
            v["readings"].as_array_mut().unwrap().push(reading);
        },
    ];
    for (index, edit) in edits.iter().enumerate() {
        assert!(parse(edit).is_err(), "edit {index} was accepted");
    }
}

/// Every field the bar was built against is served with the same JSON type.
#[test]
fn the_document_has_the_shape_of_the_shared_fixture() {
    fn kind(value: &Value) -> &'static str {
        match value {
            Value::Null => "null",
            Value::Bool(_) => "bool",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Array(_) => "array",
            Value::Object(_) => "object",
        }
    }
    fn compare(path: &str, fixture: &Value, served: &Value) {
        if fixture.is_null() || served.is_null() {
            return;
        }
        assert_eq!(kind(fixture), kind(served), "{path}");
        if let (Value::Object(fixture), Value::Object(served)) = (fixture, served) {
            for (name, value) in fixture {
                if matches!(name.as_str(), "plan" | "source" | "periodDurationMs") {
                    continue;
                }
                let found = served
                    .get(name)
                    .unwrap_or_else(|| panic!("{path}.{name} is missing"));
                compare(&format!("{path}.{name}"), value, found);
            }
        }
        if let (Value::Array(fixture), Value::Array(served)) = (fixture, served)
            && let (Some(fixture), Some(served)) = (fixture.first(), served.first())
        {
            compare(&format!("{path}[]"), fixture, served);
        }
    }
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../../specs/remote-hub/fixtures/snapshot.json"
    ))
    .unwrap();
    let served = document(
        &[machine(
            "hub",
            "19T16:30:00",
            vec![reading("bbbbbbbb", key("a"), 2.0, "19T16:29:00")],
            vec![source(true, &[("19", 1.0)])],
        )],
        now(),
    );
    let mut costs = fixture["costs"].clone();
    costs.as_object_mut().unwrap().remove("codex");
    let mut fixture = fixture;
    fixture["costs"] = costs;
    compare("$", &fixture, &served);
}
