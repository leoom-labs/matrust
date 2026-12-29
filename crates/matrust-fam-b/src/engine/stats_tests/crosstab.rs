//! Counts of observations by several grouping variables and Pearson's
//! chi-square test that the variables are independent. The statistic and the
//! degrees of freedom of a table with n dimensions are those of SciPy's
//! `chi2_contingency(correction=False)` (tool/refs/stats/crosstab.py).
use super::{Array, Engine, Family, Matrix, Result, Value, blank, cell, mat, poll, val};
use std::collections::HashMap;

/// The groups of one variable in table order, and the group of each
/// observation (`None`: the value is missing).
struct Groups {
    names: Vec<String>,
    of: Vec<Option<usize>>,
}

/// Names in the order in which they first appear; an empty one is missing.
fn named(e: &Engine, names: impl Iterator<Item = String>) -> Result<Groups> {
    let mut index = HashMap::<String, usize>::new();
    let mut groups = Groups {
        names: vec![],
        of: vec![],
    };
    for (i, name) in names.enumerate() {
        poll(e, i)?;
        groups.of.push(if name.is_empty() {
            None
        } else if let Some(&g) = index.get(&name) {
            Some(g)
        } else {
            index.insert(name.clone(), groups.names.len());
            groups.names.push(name);
            Some(groups.names.len() - 1)
        });
    }
    Ok(groups)
}

fn groups(e: &Engine, v: &Value, position: usize) -> Result<Groups> {
    let dims = v.dims();
    let vector = dims.len() == 2 && dims.contains(&1);
    // The rows of a character matrix are its names; everything else is a vector.
    if !vector && !matches!(v, Value::Container(Array::Character(_))) {
        return Err(format!("crosstab: input {position} must be a vector"));
    }
    match v {
        Value::Container(Array::Categorical(c)) => Ok(Groups {
            names: c.categories().to_vec(),
            of: c
                .codes()
                .iter()
                .map(|&code| (code as usize).checked_sub(1))
                .collect(),
        }),
        Value::Container(Array::Str(s)) => named(
            e,
            s.data()
                .iter()
                .map(|s| s.as_ref().map(|s| s.to_string()).unwrap_or_default()),
        ),
        Value::Container(Array::Character(c)) => {
            let (rows, units) = (c.rows(), c.units());
            named(
                e,
                (0..rows).map(|r| {
                    let line = units.iter().skip(r).step_by(rows).copied();
                    let line = line.collect::<Vec<_>>();
                    String::from_utf16_lossy(&line).trim_end().to_owned()
                }),
            )
        }
        Value::Container(Array::Cell(c)) => {
            let mut names = Vec::with_capacity(c.len());
            for i in 0..c.len() {
                poll(e, i)?;
                let Array::Character(name) = c.get_linear(i)?.as_ref() else {
                    return Err(format!(
                        "crosstab: the cells of input {position} must hold character vectors"
                    ));
                };
                names.push(String::from_utf16_lossy(name.units()));
            }
            named(e, names.into_iter())
        }
        _ => {
            let m = mat(v, e).map_err(|_| {
                format!("crosstab: input {position} must be numeric, logical, text or categorical")
            })?;
            let mut levels = m
                .data()
                .iter()
                .copied()
                .filter(|v| !v.is_nan())
                .collect::<Vec<_>>();
            levels.sort_by(f64::total_cmp);
            levels.dedup();
            Ok(Groups {
                of: m
                    .data()
                    .iter()
                    .map(|v| (!v.is_nan()).then(|| levels.partition_point(|level| level < v)))
                    .collect(),
                names: levels
                    .iter()
                    .map(|v| crate::display_format::text_format::shortest_g(*v, 15))
                    .collect(),
            })
        }
    }
}

/// Statistic and p value. A group without any observation says nothing about
/// independence, so it adds neither to the sum nor to the degrees of freedom.
fn chi_square(e: &Engine, table: &[f64], sizes: &[usize]) -> Result<(f64, f64)> {
    let total = table.iter().sum::<f64>();
    if total == 0. {
        return Ok((f64::NAN, f64::NAN));
    }
    let mut sums = sizes.iter().map(|&n| vec![0.; n]).collect::<Vec<_>>();
    let place = |mut cell: usize, k: usize| {
        for &n in &sizes[..k] {
            cell /= n;
        }
        cell % sizes[k]
    };
    for (i, count) in table.iter().enumerate() {
        poll(e, i)?;
        for (k, sums) in sums.iter_mut().enumerate() {
            sums[place(i, k)] += count;
        }
    }
    let mut statistic = 0.;
    for (i, count) in table.iter().enumerate() {
        poll(e, i)?;
        let expected = sums
            .iter()
            .enumerate()
            .fold(total, |x, (k, sums)| x * sums[place(i, k)] / total);
        if expected > 0. {
            statistic += (count - expected).powi(2) / expected;
        }
    }
    let used = sums
        .iter()
        .map(|sums| sums.iter().filter(|n| **n > 0.).count() as f64)
        .collect::<Vec<_>>();
    let df = used.iter().product::<f64>() - used.iter().sum::<f64>() + used.len() as f64 - 1.;
    // One used group per variable but one: the table follows from its margins.
    if df == 0. {
        return Ok((0., 1.));
    }
    Ok((statistic, Family::Chi2.cdf(statistic, &[df], true)))
}

pub(super) fn call(e: &mut Engine, args: &[Value], count: usize) -> Result<Vec<Value>> {
    if args.len() < 2 {
        return Err("crosstab: at least two grouping variables required".into());
    }
    let variables = args
        .iter()
        .enumerate()
        .map(|(k, v)| groups(e, v, k + 1))
        .collect::<Result<Vec<_>>>()?;
    let n = variables[0].of.len();
    if let Some(k) = variables.iter().position(|v| v.of.len() != n) {
        return Err(format!(
            "crosstab: input 1 has {n} observations and input {} has {}",
            k + 1,
            variables[k].of.len()
        ));
    }
    let sizes = variables.iter().map(|v| v.names.len()).collect::<Vec<_>>();
    let cells = sizes
        .iter()
        .try_fold(1usize, |total, &n| total.checked_mul(n))
        .ok_or("crosstab: the table is too large")?;
    e.preflight_elements(cells)?;
    e.charge(cells.saturating_add(n).saturating_mul(sizes.len()))?;
    let mut table = vec![0.; cells];
    'observation: for i in 0..n {
        poll(e, i)?;
        let (mut at, mut stride) = (0, 1);
        for (v, size) in variables.iter().zip(&sizes) {
            let Some(group) = v.of[i] else {
                continue 'observation;
            };
            at += group * stride;
            stride *= size;
        }
        table[at] += 1.;
    }
    let mut out = vec![];
    let (statistic, p) = if count > 1 {
        chi_square(e, &table, &sizes)?
    } else {
        Default::default()
    };
    out.push(Value::Matrix(
        Matrix::from_column_vec(sizes[0], sizes[1..].iter().product(), table)?.with_dims(&sizes)?,
    ));
    out.extend([val(statistic), val(p)]);
    if count > 3 {
        let longest = sizes.iter().copied().max().unwrap_or(0);
        let mut labels = Vec::with_capacity(longest * sizes.len());
        for v in &variables {
            labels.extend(v.names.iter().map(|name| Value::Text(name.clone())));
            labels.extend((v.names.len()..longest).map(|_| blank()));
        }
        out.push(cell(e, longest, sizes.len(), labels)?);
    }
    Ok(out)
}
