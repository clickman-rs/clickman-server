use crate::funnel::{Step, duration};
use crate::{Funnel, Occurrence};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Segment {
    pub key: String,
    pub name: String,
    pub rule: Rule,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Rule {
    Event {
        filter: Step,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        confirmed: bool,
        range: String,
    },
    Funnel {
        funnel_key: String,
        at_step: usize,
        #[serde(default)]
        exclude_later: bool,
        #[serde(default = "zero")]
        wait: String,
    },
    InactiveAfter {
        entry: Step,
        absent: Step,
        after: String,
        range: String,
    },
}
fn zero() -> String {
    "0h".into()
}
fn wait(value: &str) -> Result<Duration, String> {
    if value == "0h" {
        Ok(Duration::zero())
    } else {
        duration(value).map_err(|e| e.to_string())
    }
}
impl Segment {
    pub fn parse(value: Value, funnels: &[Funnel]) -> Result<Self, String> {
        let segment: Self = serde_json::from_value(value).map_err(|e| e.to_string())?;
        segment.validate(funnels)?;
        Ok(segment)
    }
    pub fn validate(&self, funnels: &[Funnel]) -> Result<(), String> {
        // Reuse the exact event/filter/key validation accepted by funnels.
        let validate = |steps: Value| {
            Funnel::parse(json!({"key":self.key,"name":self.name,"steps":steps}))
                .map(|_| ())
                .map_err(|e| e.to_string())
        };
        match &self.rule {
            Rule::Event {
                filter,
                confirmed,
                range,
            } => {
                if *confirmed && (filter.events().len() != 1 || !filter.filters.is_empty()) {
                    return Err("Choose one confirmed event without property filters.".into());
                }
                validate(json!([filter, filter]))?;
                duration(range).map_err(|e| e.to_string())?;
            }
            Rule::Funnel {
                funnel_key,
                at_step,
                wait: delay,
                ..
            } => {
                validate(json!([{"event":"segment"},{"event":"segment"}]))?;
                let funnel = funnels
                    .iter()
                    .find(|f| f.key == *funnel_key)
                    .ok_or("Referenced funnel does not exist.")?;
                if *at_step == 0 || *at_step > funnel.steps.len() {
                    return Err("Choose an existing funnel step (1-based).".into());
                }
                wait(delay)?;
            }
            Rule::InactiveAfter {
                entry,
                absent,
                after,
                range,
            } => {
                validate(json!([entry, absent]))?;
                duration(after).map_err(|e| e.to_string())?;
                duration(range).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
    pub fn from(&self, funnels: &[Funnel], now: DateTime<Utc>) -> DateTime<Utc> {
        match &self.rule {
            Rule::Event { range, .. } | Rule::InactiveAfter { range, .. } => {
                now - duration(range).expect("validated range")
            }
            Rule::Funnel { funnel_key, .. } => funnels
                .iter()
                .find(|f| f.key == *funnel_key)
                .expect("validated funnel")
                .from(now),
        }
    }
    pub fn uses_confirmed_events(&self) -> bool {
        matches!(
            self.rule,
            Rule::Event {
                confirmed: true,
                ..
            }
        )
    }
    pub fn event_names(&self, funnels: &[Funnel]) -> Vec<String> {
        match &self.rule {
            Rule::Event { filter, .. } => filter.events().into_iter().map(str::to_owned).collect(),
            Rule::InactiveAfter { entry, absent, .. } => entry
                .events()
                .into_iter()
                .chain(absent.events())
                .map(str::to_owned)
                .collect(),
            Rule::Funnel { funnel_key, .. } => funnels
                .iter()
                .find(|f| f.key == *funnel_key)
                .expect("validated funnel")
                .event_names(),
        }
    }
    pub fn delay_millis(&self) -> i64 {
        match &self.rule {
            Rule::Event { .. } => Duration::zero(),
            Rule::InactiveAfter { after, .. } => duration(after).expect("validated delay"),
            Rule::Funnel { wait: delay, .. } => wait(delay).expect("validated delay"),
        }
        .num_milliseconds()
    }

    /// Changes for a single canonical actor, including inclusive range expiration.
    /// The last value is the earliest time at which the answer may change without input.
    pub fn timeline(
        &self,
        history: &[Occurrence],
        funnels: &[Funnel],
        begin: i64,
        end: i64,
    ) -> (Vec<(i64, Option<i64>)>, Option<i64>) {
        let timestamp = |ms| DateTime::from_timestamp_millis(ms).expect("stored event timestamp");
        let window = end - self.from(funnels, timestamp(end)).timestamp_millis();
        if let Rule::Event { filter, .. } = &self.rule {
            let mut times: Vec<_> = history
                .iter()
                .filter(|o| filter.matches(o))
                .map(|o| o.at)
                .collect();
            times.sort_unstable();
            let mut spans: Vec<(i64, i64)> = Vec::new();
            for at in times {
                let expires = at + window + 1;
                if let Some(last) = spans.last_mut()
                    && at <= last.1
                {
                    last.1 = expires;
                } else {
                    spans.push((at, expires));
                }
            }
            let mut points = vec![(begin, None)];
            let mut next = None;
            for (first, expires) in spans {
                if expires <= begin {
                    continue;
                }
                if first > end {
                    next = Some(next.map_or(first, |v: i64| v.min(first)));
                    break;
                }
                if first <= begin {
                    points[0].1 = Some(first);
                } else {
                    points.push((first, Some(first)));
                }
                if expires <= end {
                    points.push((expires, None));
                } else {
                    next = Some(expires);
                }
            }
            return (points, next);
        }
        let delay = match &self.rule {
            Rule::InactiveAfter { after, .. } => duration(after).expect("validated delay"),
            Rule::Funnel { wait: delay, .. } => wait(delay).expect("validated delay"),
            Rule::Event { .. } => unreachable!(),
        }
        .num_milliseconds();
        let mut boundaries = std::collections::BTreeSet::from([begin]);
        let mut next = None;
        for row in history {
            for at in [row.at, row.at + delay, row.at + window + 1] {
                if at > begin && at <= end {
                    boundaries.insert(at);
                }
                if at > end {
                    next = Some(next.map_or(at, |v: i64| v.min(at)));
                }
            }
        }
        let mut changes = Vec::new();
        let mut record = |at, qualified: Option<i64>| {
            if changes
                .last()
                .is_none_or(|(_, q): &(_, Option<i64>)| q.is_some() != qualified.is_some())
            {
                changes.push((at, qualified));
            }
        };
        match &self.rule {
            Rule::InactiveAfter { entry, absent, .. } => {
                let matching = |step: &Step| {
                    let mut times: Vec<_> = history
                        .iter()
                        .filter(|o| step.matches(o))
                        .map(|o| o.at)
                        .collect();
                    times.sort_unstable();
                    times
                };
                let entries = matching(entry);
                let exits = matching(absent);
                for at in boundaries {
                    let start = entries
                        .get(entries.partition_point(|t| *t < at - window))
                        .copied();
                    let qualified = start
                        .filter(|t| {
                            *t + delay <= at
                                && exits
                                    .get(exits.partition_point(|v| v < t))
                                    .is_none_or(|v| *v > at)
                        })
                        .map(|t| t + delay);
                    record(at, qualified);
                }
            }
            Rule::Funnel {
                funnel_key,
                at_step,
                exclude_later,
                ..
            } => {
                let funnel = funnels
                    .iter()
                    .find(|f| f.key == *funnel_key)
                    .expect("validated funnel");
                let path = funnel.segment_path(history.to_vec());
                for at in boundaries {
                    let steps = path(at - window, at);
                    let qualified = steps
                        .get(at_step - 1)
                        .map(|t| t + delay)
                        .filter(|t| *t <= at && (!*exclude_later || steps.len() == *at_step));
                    record(at, qualified);
                }
            }
            Rule::Event { .. } => unreachable!(),
        }
        (changes, next)
    }

    /// Actor -> time at which the condition became true. Timers are evaluated
    /// on every worker tick, even when no new event arrives.
    pub fn members(
        &self,
        occurrences: impl AsRef<[Occurrence]>,
        funnels: &[Funnel],
        now: DateTime<Utc>,
    ) -> BTreeMap<i64, i64> {
        let first = self.from(funnels, now).timestamp_millis();
        let last = now.timestamp_millis();
        let occurrences = occurrences.as_ref();
        match &self.rule {
            Rule::Event { filter, .. } => {
                let mut members = BTreeMap::new();
                for o in occurrences {
                    if (first..=last).contains(&o.at) && filter.matches(o) {
                        members
                            .entry(o.actor)
                            .and_modify(|t: &mut i64| *t = (*t).min(o.at))
                            .or_insert(o.at);
                    }
                }
                members
            }
            Rule::Funnel {
                funnel_key,
                at_step,
                exclude_later,
                wait: delay,
            } => {
                let funnel = funnels
                    .iter()
                    .find(|f| f.key == *funnel_key)
                    .expect("validated funnel");
                let delay = wait(delay).expect("validated delay").num_milliseconds();
                funnel
                    .paths(
                        occurrences
                            .iter()
                            .filter(|o| {
                                (first..=last).contains(&o.at)
                                    && funnel.steps.iter().any(|step| step.matches(o))
                            })
                            .cloned()
                            .collect(),
                        now,
                    )
                    .into_iter()
                    .filter_map(|path| {
                        if path.len() < *at_step || (*exclude_later && path.len() > *at_step) {
                            return None;
                        }
                        let entered = path[at_step - 1].at + delay;
                        (entered <= last).then_some((path[0].actor, entered))
                    })
                    .collect()
            }
            Rule::InactiveAfter {
                entry,
                absent,
                after,
                ..
            } => {
                let delay = duration(after).expect("validated delay").num_milliseconds();
                let mut actors: BTreeMap<i64, (Option<i64>, Option<i64>)> = BTreeMap::new();
                for o in occurrences {
                    if (first..=last).contains(&o.at) {
                        let state = actors.entry(o.actor).or_default();
                        if entry.matches(o) {
                            state.0 = Some(state.0.map_or(o.at, |at| at.min(o.at)));
                        }
                        if absent.matches(o) {
                            state.1 = Some(state.1.map_or(o.at, |at| at.max(o.at)));
                        }
                    }
                }
                actors
                    .into_iter()
                    .filter_map(|(actor, (entry, absent))| {
                        let at = entry?;
                        let entered = at + delay;
                        if entered > last || absent.is_some_and(|absent| absent >= at) {
                            None
                        } else {
                            Some((actor, entered))
                        }
                    })
                    .collect()
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inactivity_timers_and_funnel_segments_share_report_semantics() {
        let now = Utc::now();
        let f=Funnel::parse(json!({"key":"buy","name":"Buy","steps":[{"event":"view"},{"event":"checkout"},{"event":"buy"}]})).unwrap();
        let row = |actor, name: &str, hours| Occurrence {
            actor,
            event: name.into(),
            at: (now - Duration::hours(hours)).timestamp_millis(),
            fields: BTreeMap::new(),
        };
        let rows = vec![
            row(1, "view", 25),
            row(1, "checkout", 25),
            row(2, "view", 25),
            row(2, "checkout", 25),
            row(2, "buy", 1),
            row(3, "view", 1),
            row(3, "checkout", 1),
        ];
        let segment=Segment::parse(json!({"key":"abandoned","name":"Abandoned","rule":{"kind":"funnel","funnel_key":"buy","at_step":2,"exclude_later":true,"wait":"24h"}}),std::slice::from_ref(&f)).unwrap();
        assert_eq!(
            segment
                .members(rows.clone(), std::slice::from_ref(&f), now)
                .keys()
                .copied()
                .collect::<Vec<_>>(),
            vec![1]
        );
        let inactive=Segment::parse(json!({"key":"inactive","name":"Inactive","rule":{"kind":"inactive_after","entry":{"event":"checkout"},"absent":{"event":"buy"},"after":"24h","range":"7d"}}),&[]).unwrap();
        assert_eq!(
            inactive
                .members(rows, &[], now)
                .keys()
                .copied()
                .collect::<Vec<_>>(),
            vec![1]
        );
    }
}
