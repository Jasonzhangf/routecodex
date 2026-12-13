use table_engine::{decide, find_rule, Mode};

// Resolve the whole declaration before executing any row. Fixtures and oracles
// stay in their original test framework, only the indices cross the boundary.
pub fn indices(ids: &[&str], requested: Option<&str>) -> Result<Vec<usize>, String> {
    let rows: Vec<_> = ids.iter().copied().enumerate().collect();
    let declared = decide(&rows, Mode::All, |_| true, |r| Ok(*r)).map_err(|e| {
        if e == "TABLE_NO_MATCH" {
            "empty case table"
        } else {
            e
        }
    })?;
    for (_, id) in &declared {
        if id.trim().is_empty() {
            return Err("invalid case id".into());
        }
        find_rule(ids, |other| other == id)
            .map_err(|e| format!("duplicate case id: {id} ({e})"))?;
    }
    decide(
        &declared,
        Mode::All,
        |(_, id)| requested.is_none_or(|key| key == *id),
        |(index, _)| Ok(*index),
    )
    .map_err(|error| match (error, requested) {
        ("TABLE_NO_MATCH", Some(id)) => format!("unknown case: {id}"),
        ("TABLE_NO_MATCH", None) => "empty case table".into(),
        _ => error.to_owned(),
    })
}

#[cfg(test)]
pub fn planned_cases<T>(rows: &[T], id: impl Fn(&T) -> &str) -> Vec<&T> {
    let ids: Vec<_> = rows.iter().map(id).collect();
    indices(&ids, None)
        .expect("valid test case table")
        .into_iter()
        .map(|index| &rows[index])
        .collect()
}
