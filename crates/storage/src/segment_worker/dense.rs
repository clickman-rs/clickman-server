//! For high-volume identities, seek the few observations that witness the rule at
//! each change point. Queries and catch-up pages have fixed memory bounds.
use super::*;
use clickman_analytics::{Funnel, Occurrence, Segment, SegmentRule, Step};
type Tie = (usize, String, String, i64);
pub(super) struct Timeline {
    pub points: Vec<(i64, Option<i64>)>,
    pub through: i64,
    pub due: Option<i64>,
}
fn instant(at: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(at).expect("stored time")
}

struct Reads<'a> {
    tx: &'a DatabaseTransaction,
    p: Uuid,
    ids: Vec<i64>,
    confirmed: bool,
}
impl Reads<'_> {
    async fn time(
        &self,
        events: Vec<String>,
        predicate: Value,
        lo: i64,
        hi: i64,
        last: bool,
    ) -> Result<Option<i64>> {
        if lo > hi {
            return Ok(None);
        }
        let (order, aggregate) = if last {
            ("DESC", "max")
        } else {
            ("ASC", "min")
        };
        // Equality on the actor and event prefix lets the history index stop at the
        // first matching timestamp of each stream, even in a generic prepared plan.
        let query = format!(
            "SELECT {aggregate}(hit.occurred_at) AS occurred_at
             FROM unnest($2::bigint[]) AS actors(id)
             CROSS JOIN unnest($4::text[]) AS names(event)
             CROSS JOIN LATERAL (
               SELECT f.occurred_at FROM clickman_segment_facts f
               WHERE f.project_id=$1 AND f.actor_id=actors.id AND f.confirmed=$3 AND f.event=names.event
                 AND f.occurred_at >= $5 AND f.occurred_at < $6
                 AND ($7::jsonb='[{{}}]' OR clickman_matches_steps(f.fields,$7))
               ORDER BY f.occurred_at {order} LIMIT 1
             ) AS hit"
        );
        let r = self
            .tx
            .query_one_raw(sql(
                &query,
                vec![
                    self.p.into(),
                    self.ids.clone().into(),
                    self.confirmed.into(),
                    events.into(),
                    instant(lo).into(),
                    instant(hi + 1).into(),
                    predicate.into(),
                ],
            ))
            .await?
            .expect("one aggregate result per event seek");
        let at: Option<DateTime<Utc>> = r.try_get("", "occurred_at")?;
        Ok(at.map(|t| t.timestamp_millis()))
    }
    async fn step(&self, step: &Step, lo: i64, hi: i64, last: bool) -> Result<Option<i64>> {
        self.time(
            step.events().into_iter().map(str::to_owned).collect(),
            json!([step.filters]),
            lo,
            hi,
            last,
        )
        .await
    }
    async fn funnel_step(
        &self,
        funnel: &Funnel,
        step: &Step,
        lo: i64,
        hi: i64,
        prior: Option<&(i64, Tie)>,
    ) -> Result<Option<(i64, Tie)>> {
        let names: Vec<_> = step.events().into_iter().map(str::to_owned).collect();
        let mut lo = lo;
        while let Some(at) = self.step(step, lo, hi, false).await? {
            let mut seq = 0i64;
            let mut best = None;
            loop {
                let rows=self.tx.query_all_raw(sql("SELECT seq,event,fields FROM clickman_segment_facts WHERE project_id=$1 AND actor_id=ANY($2) AND confirmed=false AND event=ANY($3) AND occurred_at>=$4 AND occurred_at<$5 AND seq>$6 AND clickman_matches_steps(fields,$7) ORDER BY seq LIMIT 32",vec![self.p.into(),self.ids.clone().into(),names.clone().into(),instant(at).into(),instant(at+1).into(),seq.into(),json!([step.filters]).into()])).await?;
                let count = rows.len();
                for r in rows {
                    seq = r.try_get("", "seq")?;
                    let o = Occurrence {
                        actor: 0,
                        at,
                        event: r.try_get("", "event")?,
                        fields: serde_json::from_value(r.try_get("", "fields")?)
                            .map_err(|e| Error::Invalid(e.to_string()))?,
                    };
                    let (rank, name, fields) = funnel.segment_tie_key(&o);
                    let key = (rank, name, fields, seq);
                    if prior.is_some_and(|(ts, prev)| *ts == at && &key <= prev) {
                        continue;
                    }
                    if best.as_ref().is_none_or(|b| &key < b) {
                        best = Some(key);
                    }
                }
                if count < 32 {
                    break;
                }
            }
            if let Some(key) = best {
                return Ok(Some((at, key)));
            }
            lo = at + 1;
        }
        Ok(None)
    }
}

pub(super) async fn timeline(
    tx: &DatabaseTransaction,
    p: Uuid,
    actor: i64,
    rule: &Segment,
    funnels: &[Funnel],
    begin: i64,
    end: i64,
) -> Result<Timeline> {
    let mut ids = vec![actor];
    for row in tx.query_all_raw(sql("SELECT id FROM clickman_actors WHERE project_id=$1 AND merged_into_id=$2 AND erased_at IS NULL",vec![p.into(),actor.into()])).await?{ids.push(row.try_get("","id")?);}
    let reads = Reads {
        tx,
        p,
        ids,
        confirmed: rule.uses_confirmed_events(),
    };
    let window = end - rule.from(funnels, instant(end)).timestamp_millis();
    let delay = rule.delay_millis();
    let mut at = begin;
    let mut points = Vec::new();
    loop {
        let mut next = None;
        let mut seek_event = true;
        let mut wake = |time: i64| {
            if time > at && next.is_none_or(|n| time < n) {
                next = Some(time);
            }
        };
        let lo = at - window;
        let qualified = match &rule.rule {
            SegmentRule::Event { filter, .. } => {
                let first = reads.step(filter, lo, at, false).await?;
                if let Some(last) = reads.step(filter, lo, at, true).await? {
                    wake(last + window + 1);
                    seek_event = false;
                }
                first
            }
            SegmentRule::InactiveAfter { entry, absent, .. } => {
                let first = reads.step(entry, lo, at, false).await?;
                if let Some(first) = first {
                    wake(first + window + 1);
                    wake(first + delay);
                    let blocked = reads.step(absent, first, at, true).await?.is_some();
                    (first + delay <= at && !blocked).then_some(first + delay)
                } else {
                    None
                }
            }
            SegmentRule::Funnel {
                funnel_key,
                at_step,
                exclude_later,
                ..
            } => {
                let funnel = funnels
                    .iter()
                    .find(|f| f.key == *funnel_key)
                    .expect("validated funnel");
                let mut path = Vec::new();
                let mut hi = at;
                for step in &funnel.steps {
                    let start = path.last().map_or(lo, |(t, _)| *t);
                    let Some(hit) = reads
                        .funnel_step(funnel, step, start, hi, path.last())
                        .await?
                    else {
                        break;
                    };
                    if path.is_empty() {
                        wake(hit.0 + window + 1);
                        hi = at.min(hit.0 + funnel.window_millis());
                    }
                    path.push(hit);
                }
                path.get(at_step - 1).and_then(|(t, _)| {
                    wake(t + delay);
                    (t + delay <= at && (!exclude_later || path.len() == *at_step))
                        .then_some(t + delay)
                })
            }
        };
        // The protocol permits submitted future timestamps. Include them even
        // before they qualify, including facts received during a worker outage.
        if seek_event {
            let row=tx.query_one_raw(sql("SELECT occurred_at FROM clickman_segment_facts WHERE project_id=$1 AND actor_id=ANY($2) AND confirmed=$3 AND event=ANY($4) AND occurred_at>=$5 ORDER BY occurred_at LIMIT 1",vec![p.into(),reads.ids.clone().into(),reads.confirmed.into(),rule.event_names(funnels).into(),instant(at+1).into()])).await?;
            if let Some(row) = row {
                wake(
                    row.try_get::<DateTime<Utc>>("", "occurred_at")?
                        .timestamp_millis(),
                );
            }
        }
        points.push((at, qualified));
        match next {
            Some(t) if t <= end && points.len() < 12 => at = t,
            Some(t) if t <= end => {
                return Ok(Timeline {
                    points,
                    through: at,
                    due: Some(t),
                });
            }
            _ => {
                return Ok(Timeline {
                    points,
                    through: end,
                    due: next,
                });
            }
        }
    }
}
