use super::{Table, time::*};
use crate::error::Result;
use jiff::civil::Date;
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct CalRow {
    pub days: [bool; 7], // monday = 0
    pub start: Date,
    pub end: Date,
}

#[derive(Clone, Debug, Default)]
pub struct Calendar {
    pub rows: HashMap<String, CalRow>,
    pub dates: HashMap<String, Vec<(Date, i32)>>,
}

impl Calendar {
    pub fn load(cal: Option<&Table>, cd: Option<&Table>) -> Result<Calendar> {
        let mut c = Calendar::default();
        if let Some(t) = cal {
            let sid = t.must_col("service_id")?;
            let days: Vec<usize> = [
                "monday",
                "tuesday",
                "wednesday",
                "thursday",
                "friday",
                "saturday",
                "sunday",
            ]
            .iter()
            .map(|d| t.must_col(d))
            .collect::<Result<_>>()?;
            let (s, e) = (t.must_col("start_date")?, t.must_col("end_date")?);
            for r in &t.rows {
                let mut d = [false; 7];
                for (i, ci) in days.iter().enumerate() {
                    d[i] = r[*ci] == "1";
                }
                c.rows.insert(
                    r[sid].clone(),
                    CalRow {
                        days: d,
                        start: parse_date(&r[s])?,
                        end: parse_date(&r[e])?,
                    },
                );
            }
        }
        if let Some(t) = cd {
            let (sid, d, ty) = (
                t.must_col("service_id")?,
                t.must_col("date")?,
                t.must_col("exception_type")?,
            );
            for r in &t.rows {
                c.dates
                    .entry(r[sid].clone())
                    .or_default()
                    .push((parse_date(&r[d])?, r[ty].parse().unwrap_or(0)));
            }
        }
        Ok(c)
    }

    pub fn active(&self, sid: &str, d: Date) -> bool {
        let mut on = self.rows.get(sid).is_some_and(|r| {
            d >= r.start && d <= r.end && r.days[d.weekday().to_monday_zero_offset() as usize]
        });
        if let Some(v) = self.dates.get(sid) {
            for (dd, ty) in v {
                if *dd == d {
                    on = *ty == 1;
                }
            }
        }
        on
    }
}
