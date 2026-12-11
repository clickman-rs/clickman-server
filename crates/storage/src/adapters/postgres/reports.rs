use crate::{Error, Result, sql};
use crate::{
    management::load_funnels,
    reports::{publish, revision},
};
use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use clickman_analytics::{Activity, Occurrence, actives, decode, retention};
use sea_orm::{AccessMode, ConnectionTrait, IsolationLevel, TransactionTrait};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

impl super::PostgresContext<'_> {
    pub async fn refresh_reports(&self, project: Uuid, now: DateTime<Utc>) -> Result<()> {
        let tx = match self.db {
            crate::Connection::Pool(pool) => {
                pool.begin_with_config(
                    Some(IsolationLevel::RepeatableRead),
                    Some(AccessMode::ReadOnly),
                )
                .await?
            }
            crate::Connection::Transaction(outer) => {
                // A savepoint inherits its host transaction's isolation level.
                // Preserve the original snapshot guarantee for transaction-scoped
                // callers. Background workers use the pooled branch above.
                let tx = outer.begin().await?;
                crate::lock_project(&tx, project).await?;
                tx
            }
        };
        let revision = revision(&tx, project).await?;
        let today = now.date_naive();
        let first = today - Duration::days(119);
        let canonical = crate::identity::canonical_ids(&tx, project).await?;
        let rows=tx.query_all_raw(sql("SELECT c.id,c.first_seen_on,d.year,d.days::text AS days FROM clickman_actors a JOIN clickman_actors c ON c.project_id=a.project_id AND c.id=COALESCE(a.merged_into_id,a.id) LEFT JOIN clickman_actor_days d ON d.project_id=a.project_id AND d.actor_id=a.id AND d.year BETWEEN $3 AND $4 WHERE a.project_id=$1 AND a.erased_at IS NULL AND c.erased_at IS NULL AND c.has_events AND c.external_id <> '*' AND (c.first_seen_on >= $2 OR d.actor_id IS NOT NULL)",vec![project.into(),(today-Duration::days(89)).into(),first.year().into(),today.year().into()])).await?;
        let mut activity: BTreeMap<i64, Activity> = BTreeMap::new();
        for row in rows {
            let actor: i64 = row.try_get("", "id")?;
            let first_seen: NaiveDate = row.try_get("", "first_seen_on")?;
            let item = activity.entry(actor).or_insert_with(|| Activity {
                actor,
                first_seen,
                days: BTreeSet::new(),
            });
            if let Some(year) = row.try_get::<Option<i32>>("", "year")? {
                let days: String = row.try_get("", "days")?;
                let january = NaiveDate::from_ymd_opt(year, 1, 1)
                    .ok_or_else(|| Error::Invalid("invalid activity year".into()))?;
                item.days.extend(
                    days.bytes()
                        .enumerate()
                        .filter(|(_, b)| *b == b'1')
                        .map(|(i, _)| january + Duration::days(i as i64))
                        .filter(|d| (first..=today).contains(d)),
                );
            }
        }
        let activity: Vec<_> = activity.into_values().collect();
        let mut reports = serde_json::Map::new();
        reports.insert("actives".into(), actives(&activity, today));
        reports.insert("retention".into(), retention(&activity, today));
        let funnels = load_funnels(&tx, project).await?;
        let from = funnels
            .iter()
            .map(|f| f.from(now).date_naive())
            .min()
            .unwrap_or(today)
            .min(today - Duration::days(29));
        let keys: BTreeMap<i64, String> = tx
            .query_all_raw(sql(
                "SELECT id,key FROM clickman_keys WHERE project_id=$1",
                vec![project.into()],
            ))
            .await?
            .into_iter()
            .map(|r| Ok((r.try_get("", "id")?, r.try_get("", "key")?)))
            .collect::<std::result::Result<_, sea_orm::DbErr>>()?;
        let mut totals: BTreeMap<String, (u64, BTreeSet<i64>)> = BTreeMap::new();
        let mut journeys: Vec<Vec<Occurrence>> = vec![vec![]; funnels.len()];
        let mut matching: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (index, funnel) in funnels.iter().enumerate() {
            for event in funnel.event_names().into_iter().collect::<BTreeSet<_>>() {
                matching.entry(event).or_default().push(index);
            }
        }
        let mut cursor = (from, 0i64, 0i32);
        loop {
            let page=tx.query_all_raw(sql("SELECT c.day,c.event_name_id,c.seq,c.payload,n.name FROM clickman_chunks c JOIN clickman_event_names n ON n.project_id=c.project_id AND n.id=c.event_name_id WHERE c.project_id=$1 AND c.day BETWEEN $2 AND $3 AND (c.day,c.event_name_id,c.seq)>($4,$5,$6) ORDER BY c.day,c.event_name_id,c.seq LIMIT 64",vec![project.into(),from.into(),today.into(),cursor.0.into(),cursor.1.into(),cursor.2.into()])).await?;
            let count = page.len();
            for chunk in page {
                let day: NaiveDate = chunk.try_get("", "day")?;
                let name: String = chunk.try_get("", "name")?;
                cursor = (
                    day,
                    chunk.try_get("", "event_name_id")?,
                    chunk.try_get("", "seq")?,
                );
                let payload: Vec<u8> = chunk.try_get("", "payload")?;
                for row in decode(&payload)? {
                    if day >= today - Duration::days(29) {
                        let tally = totals.entry(name.clone()).or_default();
                        tally.0 += 1;
                        if let Some(actor) = canonical.get(&row.actor) {
                            tally.1.insert(*actor);
                        }
                    }
                    let Some(actor) = canonical.get(&row.actor) else {
                        continue;
                    };
                    for &i in matching.get(&name).into_iter().flatten() {
                        journeys[i].push(Occurrence {
                            at: day
                                .and_hms_opt(0, 0, 0)
                                .unwrap()
                                .and_utc()
                                .timestamp_millis()
                                + row.millisecond,
                            actor: *actor,
                            event: name.clone(),
                            fields: row
                                .fields
                                .iter()
                                .filter_map(|(id, v)| {
                                    keys.get(id).map(|key| (key.clone(), v.clone()))
                                })
                                .collect(),
                        });
                    }
                }
            }
            if count < 64 {
                break;
            }
        }
        let mut totals:Vec<_>=totals.into_iter().map(|(event,(events,actors))|json!({"event":event,"events":events,"actors":actors.len()})).collect();
        totals.sort_by(|a, b| {
            b["events"]
                .as_u64()
                .cmp(&a["events"].as_u64())
                .then(a["event"].as_str().cmp(&b["event"].as_str()))
        });
        reports.insert("events".into(), json!({"events":totals}));
        for (funnel, journey) in funnels.iter().zip(journeys) {
            reports.insert(
                format!("funnel:{}", funnel.key),
                funnel.compute(journey, now),
            );
        }
        tx.commit().await?;
        publish(self.db, project, revision, reports, now).await
    }
}
