//! Each matching event makes an actor present through event time + range, inclusive.
//! Merge overlapping intervals in PostgreSQL. A busy actor with a million opens can
//! contribute one interval to a rebuild, regardless of the size of its JSON payloads.
use super::dense::Timeline;
use super::*;
use clickman_analytics::Step;

pub(super) async fn intervals(
    tx: &DatabaseTransaction,
    p: Uuid,
    targets: &[(i64, i64)],
    confirmed: bool,
    step: &Step,
    from: DateTime<Utc>,
    window: i64,
) -> Result<BTreeMap<i64, Vec<(i64, i64)>>> {
    if targets.is_empty() {
        return Ok(BTreeMap::new());
    }
    let events: Vec<String> = step.events().into_iter().map(str::to_owned).collect();
    let (actors, begins): (Vec<i64>, Vec<i64>) = targets.iter().copied().unzip();
    let query="WITH targets AS (SELECT * FROM unnest($2::bigint[],$8::bigint[]) t(actor,since)),
        family AS (
        SELECT actor AS id,actor,since FROM targets
        UNION ALL SELECT a.id,t.actor,t.since FROM targets t JOIN clickman_actors a ON a.project_id=$1 AND a.merged_into_id=t.actor AND a.erased_at IS NULL
      ), matches AS (
        SELECT family.actor, floor(extract(epoch FROM f.occurred_at)*1000)::bigint AS at
        FROM family JOIN clickman_segment_facts f ON f.project_id=$1 AND f.actor_id=family.id
        AND f.confirmed=$3 AND f.event=ANY($4) AND f.occurred_at>=$5 AND f.occurred_at>=to_timestamp((family.since-$7::bigint)/1000.0)
        WHERE $6='[{}]'::jsonb OR clickman_matches_steps(f.fields,$6)
      ), gaps AS (
        SELECT actor,at,CASE WHEN at>lag(at) OVER(PARTITION BY actor ORDER BY at)+$7::bigint+1 THEN 1 ELSE 0 END AS gap FROM matches
      ), islands AS (
        SELECT actor,at,sum(gap) OVER(PARTITION BY actor ORDER BY at) AS group_id FROM gaps
      ), intervals AS (
        SELECT actor,min(at) AS first,max(at)+$7+1 AS until FROM islands GROUP BY actor,group_id
      ), numbered AS (
        SELECT *,row_number() OVER(PARTITION BY actor ORDER BY first) AS ordinal FROM intervals JOIN targets USING(actor) WHERE until>since
      ) SELECT actor,first,until FROM numbered WHERE ordinal<=33 ORDER BY actor,first";
    let rows = tx
        .query_all_raw(sql(
            query,
            vec![
                p.into(),
                actors.into(),
                confirmed.into(),
                events.into(),
                from.into(),
                json!([step.filters]).into(),
                window.into(),
                begins.into(),
            ],
        ))
        .await?;
    let mut result: BTreeMap<i64, Vec<(i64, i64)>> = BTreeMap::new();
    for r in rows {
        result
            .entry(r.try_get("", "actor")?)
            .or_default()
            .push((r.try_get("", "first")?, r.try_get("", "until")?));
    }
    Ok(result)
}
pub(super) fn timeline(intervals: &[(i64, i64)], begin: i64, end: i64) -> Timeline {
    let mut points = vec![(begin, None)];
    let mut next = None;
    for (index, &(first, until)) in intervals.iter().enumerate() {
        if until <= begin {
            continue;
        }
        if first > end {
            next = Some(first);
            break;
        }
        if index == 32 && first > begin {
            return Timeline {
                points,
                through: first - 1,
                due: Some(first),
            };
        }
        if first <= begin {
            points[0].1 = Some(first);
        } else {
            points.push((first, Some(first)));
        }
        if until > end {
            next = Some(until);
            break;
        } else {
            points.push((until, None));
        }
    }
    Timeline {
        points,
        through: end,
        due: next,
    }
}
