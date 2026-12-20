//! Every machine's record, as the one document a bar shows.
use super::report::Reading;
use super::{COST_PROVIDERS, CostRow, HubInfo, HubSnapshot, Machine};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

pub const SNAPSHOT_SCHEMA: &str = "usagestat.hub.v1";
const STALE: Duration = Duration::minutes(20);
const RETIRED: Duration = Duration::days(7);
const PERIOD_DAYS: i64 = 30;

/// What the hub itself contributes besides its machine record.
pub struct Hub<'a> {
    /// Its ID is that of its own machine record, if it collects usage.
    pub info: HubInfo,
    /// What the hub calls each other machine, by ID.
    pub names: &'a BTreeMap<String, String>,
    /// Base provider IDs in the order set on the hub.
    pub provider_order: &'a [String],
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Document {
    schema: &'static str,
    generated_at: DateTime<Utc>,
    hub: HubInfo,
    machines: Vec<MachineInfo>,
    providers: Vec<Entry>,
    costs: BTreeMap<String, Costs>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct MachineInfo {
    id: String,
    name: String,
    last_report_at: DateTime<Utc>,
    stale: bool,
    hub: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    key: String,
    provider_id: String,
    display_name: String,
    machines: Vec<String>,
    stale: bool,
    status_page_url: Option<String>,
    usage_dashboard_url: Option<String>,
    snapshot: HubSnapshot,
}

/// The shape `usagestat --json cost` prints, plus the machines included.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Costs {
    provider: String,
    currency: &'static str,
    period: String,
    period_days: i64,
    time_zone: &'static str,
    machines: Vec<String>,
    daily: Vec<Day>,
    totals: Totals,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Day {
    #[serde(flatten)]
    row: CostRow,
    model_breakdowns: [(); 0],
    requests: Option<u64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Totals {
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    cache_creation_tokens: u64,
    reasoning_output_tokens: u64,
    total_tokens: u64,
    total_cost: f64,
    tokens_known: bool,
    cost_known: bool,
}

impl From<CostRow> for Totals {
    fn from(row: CostRow) -> Self {
        Self {
            input_tokens: row.input_tokens,
            output_tokens: row.output_tokens,
            cache_read_tokens: row.cache_read_tokens,
            cache_creation_tokens: row.cache_creation_tokens,
            reasoning_output_tokens: row.reasoning_output_tokens,
            total_tokens: row.total_tokens,
            total_cost: row.total_cost,
            tokens_known: row.tokens_known,
            cost_known: row.cost_known,
        }
    }
}

pub fn snapshot(machines: &[Machine], hub: &Hub, now: DateTime<Utc>) -> Document {
    let mut machines: Vec<&Machine> = machines
        .iter()
        // Nothing is left to show once its last costs leave the period.
        .filter(|machine| now - machine.last_report_at < Duration::days(PERIOD_DAYS))
        .collect();
    machines.sort_by_key(|machine| {
        (
            machine.id != hub.info.id,
            machine_name(machine, hub),
            machine.id.clone(),
        )
    });

    let costs: BTreeMap<String, Costs> = COST_PROVIDERS
        .iter()
        .filter_map(|id| Some((id.to_string(), costs(id, &machines, now)?)))
        .collect();
    Document {
        schema: SNAPSHOT_SCHEMA,
        generated_at: now,
        hub: hub.info.clone(),
        machines: machines
            .iter()
            .map(|machine| MachineInfo {
                id: machine.id.clone(),
                name: machine_name(machine, hub),
                last_report_at: machine.last_report_at,
                stale: now - machine.last_report_at > STALE,
                hub: machine.id == hub.info.id,
            })
            .collect(),
        providers: entries(&machines, hub, &costs, now),
        costs,
    }
}

fn machine_name(machine: &Machine, hub: &Hub) -> String {
    if machine.id == hub.info.id {
        hub.info.name.clone()
    } else {
        hub.names.get(&machine.id).unwrap_or(&machine.id).clone()
    }
}

struct Group<'a> {
    /// In machine order: the hub first.
    members: Vec<(&'a Machine, &'a Reading)>,
    candidates: Vec<(&'a Machine, &'a Reading)>,
    hub_position: usize,
}

fn entries(
    machines: &[&Machine],
    hub: &Hub,
    costs: &BTreeMap<String, Costs>,
    now: DateTime<Utc>,
) -> Vec<Entry> {
    let mut groups: BTreeMap<String, Group> = BTreeMap::new();
    for machine in machines {
        if now - machine.last_report_at >= RETIRED {
            continue;
        }
        for (position, kept) in machine.readings.iter().enumerate() {
            let reading = &kept.newest;
            let key = match &reading.account_key {
                Some(account) => format!("{}:a-{}", reading.provider_id, &account[..12]),
                None => format!(
                    "{}:m-{}-{}",
                    reading.provider_id, machine.id, reading.instance
                ),
            };
            let group = groups.entry(key).or_insert_with(|| Group {
                members: Vec::new(),
                candidates: Vec::new(),
                hub_position: usize::MAX,
            });
            if machine.id == hub.info.id {
                group.hub_position = group.hub_position.min(position);
            }
            group.members.push((machine, reading));
            group.candidates.push((machine, reading));
            group
                .candidates
                .extend(kept.usable.iter().map(|usable| (*machine, usable)));
        }
    }

    let mut order = Vec::new();
    let mut result = Vec::new();
    for (key, group) in groups {
        let (_, reading) = choose(&group.candidates, now);
        let (machine, named) = group.members[0];
        let stale = now - reading.snapshot.fetched_at > STALE;
        let provider = hub
            .provider_order
            .iter()
            .position(|id| *id == reading.provider_id)
            .unwrap_or(usize::MAX);
        let mut ids: Vec<String> = group.members.iter().map(|(m, _)| m.id.clone()).collect();
        ids.dedup();
        order.push((
            key.clone(),
            (provider, group.hub_position),
            machine_name(machine, hub),
        ));
        result.push(Entry {
            key,
            provider_id: reading.provider_id.clone(),
            display_name: named.display_name.clone(),
            machines: ids,
            stale,
            status_page_url: super::https_url(reading.status_page_url.as_deref()),
            usage_dashboard_url: super::https_url(reading.usage_dashboard_url.as_deref()),
            snapshot: reading
                .snapshot
                .clone()
                .served(now, costs.contains_key(&reading.provider_id)),
        });
    }
    distinguish(&mut result, |entry| {
        entry.snapshot.plan.as_ref().map(|plan| format!("({plan})"))
    });
    let places: BTreeMap<_, _> = order.into_iter().map(|(k, p, m)| (k, (p, m))).collect();
    distinguish(&mut result, |entry| {
        Some(format!("· {}", places[&entry.key].1))
    });
    // Entries are in key order here, so the numbers stay put.
    let mut used = BTreeSet::new();
    for entry in &mut result {
        let name = entry.display_name.clone();
        let mut count = 1;
        while !used.insert(entry.display_name.clone()) {
            count += 1;
            entry.display_name = format!("{name} #{count}");
        }
        entry.snapshot.display_name = entry.display_name.clone();
        entry.snapshot.status_page_url = entry.status_page_url.clone();
    }
    result.sort_by(|a, b| {
        (places[&a.key].0, &a.display_name, &a.key).cmp(&(
            places[&b.key].0,
            &b.display_name,
            &b.key,
        ))
    });
    result
}

/// The newest reading that still has limits. Once that is stale, a newer error
/// says more.
fn choose<'a>(
    candidates: &[(&'a Machine, &'a Reading)],
    now: DateTime<Utc>,
) -> (&'a Machine, &'a Reading) {
    let age = |(machine, reading): &&(&'a Machine, &'a Reading)| {
        (
            reading.snapshot.fetched_at,
            std::cmp::Reverse((machine.id.clone(), reading.instance.clone())),
        )
    };
    let newest = *candidates
        .iter()
        .max_by_key(age)
        .expect("a group has a reading");
    let usable = candidates
        .iter()
        .filter(|(_, reading)| reading.snapshot.usable(now))
        .max_by_key(age);
    match usable {
        Some((_, reading))
            if now - reading.snapshot.fetched_at > STALE
                && newest.1.snapshot.fetched_at > reading.snapshot.fetched_at
                && newest.1.snapshot.failed() =>
        {
            newest
        }
        Some(usable) => *usable,
        None => newest,
    }
}

/// Add a suffix to entries that share a name.
fn distinguish(entries: &mut [Entry], suffix: impl Fn(&Entry) -> Option<String>) {
    let mut names: BTreeMap<String, usize> = BTreeMap::new();
    for entry in entries.iter() {
        *names.entry(entry.display_name.clone()).or_default() += 1;
    }
    for entry in entries {
        if names[&entry.display_name] > 1
            && let Some(suffix) = suffix(entry)
        {
            entry.display_name = format!("{} {suffix}", entry.display_name);
        }
    }
}

fn costs(provider: &str, machines: &[&Machine], now: DateTime<Utc>) -> Option<Costs> {
    let today = now.date_naive();
    let first = today - Duration::days(PERIOD_DAYS - 1);
    let mut days: BTreeMap<NaiveDate, CostRow> = BTreeMap::new();
    let mut included = Vec::new();
    for machine in machines {
        let Some(source) = machine
            .sources
            .iter()
            .find(|source| source.provider_id == provider)
        else {
            continue;
        };
        for row in &source.daily {
            if (first..=today).contains(&row.date) {
                days.entry(row.date)
                    .or_insert_with(|| CostRow::empty(row.date))
                    .add(row);
            }
        }
        let silent = now - machine.last_report_at;
        let last = machine.last_report_at.date_naive();
        let unknown_from = if !source.complete {
            Some(first)
        } else if silent > STALE && !machine.is_final {
            Some(last.max(first))
        } else {
            None
        };
        // One that signed off or retired says nothing about later days.
        let until = if machine.is_final || silent >= RETIRED {
            last
        } else {
            today
        };
        if let Some(mut date) = unknown_from {
            while date <= until {
                let row = days.entry(date).or_insert_with(|| CostRow::empty(date));
                row.cost_known = false;
                row.tokens_known = false;
                date += Duration::days(1);
            }
        }
        included.push(machine.id.clone());
    }
    if days.is_empty() {
        return None;
    }
    let mut totals = CostRow::empty(today);
    for row in days.values() {
        totals.add(row);
    }
    Some(Costs {
        provider: provider.to_string(),
        currency: "USD",
        period: PERIOD_DAYS.to_string(),
        period_days: PERIOD_DAYS,
        time_zone: "UTC",
        machines: included,
        daily: days
            .into_values()
            .map(|row| Day {
                row,
                model_breakdowns: [],
                requests: None,
            })
            .collect(),
        totals: totals.into(),
    })
}

#[cfg(test)]
mod tests;
