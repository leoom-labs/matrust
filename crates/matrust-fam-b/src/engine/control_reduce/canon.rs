//! `canon`: modal and companion state-space forms.
//!
//! Modal: the real and imaginary parts of the eigenvectors are the new basis,
//! so A is block diagonal with [p] for a real pole and [re im; -im re] for a
//! pair (Kailath, "Linear Systems", 1980, sec. 1.2). Companion: the basis is
//! b, A b, A^2 b, ... for the first input, so the last column of A holds the
//! characteristic polynomial (Kailath, sec. 2.3).
use super::{
    Engine, Execution, MrdSys, Result, Value, mrd_admit, mrd_encode, mrd_load, mrd_mat, mrd_scale,
    mrd_text, mrd_values,
};
use crate::Complex64 as C;
use nalgebra::DMatrix;

/// Largest condition of the eigenvector matrix; above it poles are as good as
/// repeated and have no basis of eigenvectors.
const MODAL_CONDITION: f64 = 1e8;
const COMPANION_CONDITION: f64 = 1e15;

/// `canon(sys,'modal')`, `canon(sys,'companion')`: the model and T with
/// xc = T x.
pub(super) fn canon(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Vec<Value>> {
    if args.is_empty() || args.len() > 2 {
        return Err("canon requires (sys), (sys,'modal') or (sys,'companion')".into());
    }
    let form = match args.get(1) {
        None => "modal".to_owned(),
        Some(v) => mrd_text(v).unwrap_or_default().to_ascii_lowercase(),
    };
    if !matches!(form.as_str(), "modal" | "companion") {
        return Err("canon: the form must be 'modal' or 'companion'".into());
    }
    let (lti, s) = mrd_load(e, "canon", &args[0], out)?;
    let n = s.a.nrows();
    mrd_admit(e, n, 8)?;
    if n == 0 {
        return Ok(vec![
            mrd_encode(e, &lti, &s)?,
            Value::Matrix(mrd_mat(&s.a)?),
        ]);
    }
    let (scaled, scale) = mrd_scale(e, &s)?;
    let (new, mut t) = if form == "modal" {
        modal(e, &scaled, out)?
    } else {
        companion(e, &scaled, out)?
    };
    // From the scaled states to those of the model.
    for (i, f) in scale.iter().enumerate() {
        t.column_mut(i).scale_mut(f.recip());
    }
    e.check_cancel()?;
    Ok(vec![
        mrd_encode(e, &lti, &new)?,
        Value::Matrix(mrd_mat(&t)?),
    ])
}

/// The inverse of `basis`, whose columns have length 1, unless its condition
/// is above `limit`.
fn inverse(basis: &DMatrix<f64>, limit: f64) -> Option<DMatrix<f64>> {
    let inverse = basis.clone().try_inverse()?;
    let condition = basis.norm() * inverse.norm();
    (condition <= limit).then_some(inverse)
}

fn modal(e: &mut Engine, s: &MrdSys, out: &mut Execution) -> Result<(MrdSys, DMatrix<f64>)> {
    let n = s.a.nrows();
    let r = e.eigx_outputs("eig", &[Value::Matrix(mrd_mat(&s.a)?)], 2, out)?;
    let (vectors, values) = (mrd_values(&r[0])?, mrd_values(&r[1])?);
    let mut a = DMatrix::zeros(n, n);
    let mut basis = DMatrix::<f64>::zeros(n, n);
    let mut blocks = Vec::new();
    let mut i = 0;
    while i < n {
        let pole = values[i * n + i];
        let pair = pole.im != 0. && i + 1 < n;
        let vector = &vectors[i * n..(i + 1) * n];
        for (k, v) in vector.iter().enumerate() {
            basis[(k, i)] = v.re;
            if pair {
                basis[(k, i + 1)] = v.im;
            }
        }
        a[(i, i)] = pole.re;
        if pair {
            a[(i + 1, i + 1)] = pole.re;
            a[(i, i + 1)] = pole.im;
            a[(i + 1, i)] = -pole.im;
        }
        blocks.push((i, 1 + usize::from(pair)));
        i += 1 + usize::from(pair);
    }
    let mut t = inverse(&basis, MODAL_CONDITION).ok_or(
        "canon: poles that are equal, or nearly so, have no modal form with blocks of one or \
         two states; use canon(sys,'companion')",
    )?;
    let (mut b, mut c) = (&t * &s.b, &s.c * &basis);
    // The length of an eigenvector is free: input and output share the gain.
    for (first, size) in blocks {
        let (input, output) = (b.rows(first, size).norm(), c.columns(first, size).norm());
        if input > 0. && output > 0. {
            let f = (output / input).sqrt();
            b.rows_mut(first, size).scale_mut(f);
            t.rows_mut(first, size).scale_mut(f);
            c.columns_mut(first, size).scale_mut(f.recip());
        }
    }
    let d = s.d.clone();
    Ok((
        MrdSys {
            a,
            b,
            c,
            d,
            ts: s.ts,
        },
        t,
    ))
}

fn companion(e: &mut Engine, s: &MrdSys, out: &mut Execution) -> Result<(MrdSys, DMatrix<f64>)> {
    let n = s.a.nrows();
    let message = "canon: the companion form needs a model that its first input controls fully \
                   and whose states are not close to dependent; use canon(sys,'modal')";
    if s.b.ncols() == 0 {
        return Err(message.into());
    }
    // b, A b, A^2 b, ... with length 1 each, and their real lengths.
    let mut basis = DMatrix::zeros(n, n);
    let mut lengths = Vec::with_capacity(n);
    let mut column = s.b.column(0).into_owned();
    let mut length = 1.;
    for j in 0..n {
        let norm = column.norm();
        length *= norm;
        if !(norm > 0. && length > 0. && length.is_finite()) {
            return Err(message.into());
        }
        column /= norm;
        basis.set_column(j, &column);
        lengths.push(length);
        column = &s.a * column;
    }
    let mut t = inverse(&basis, COMPANION_CONDITION).ok_or(message)?;
    for (j, length) in lengths.iter().enumerate() {
        t.row_mut(j).scale_mut(length.recip());
        basis.column_mut(j).scale_mut(*length);
    }
    let r = e.eigx_outputs("eig", &[Value::Matrix(mrd_mat(&s.a)?)], 1, out)?;
    let mut polynomial = vec![C::new(1., 0.)];
    for pole in mrd_values(&r[0])? {
        polynomial.push(C::new(0., 0.));
        for k in (1..polynomial.len()).rev() {
            let before = polynomial[k - 1];
            polynomial[k] -= pole * before;
        }
    }
    let mut a = DMatrix::zeros(n, n);
    for i in 0..n {
        if i > 0 {
            a[(i, i - 1)] = 1.;
        }
        a[(i, n - 1)] = -polynomial[n - i].re;
    }
    let mut b = &t * &s.b;
    b.column_mut(0).fill(0.);
    b[(0, 0)] = 1.;
    let c = &s.c * &basis;
    let d = s.d.clone();
    Ok((
        MrdSys {
            a,
            b,
            c,
            d,
            ts: s.ts,
        },
        t,
    ))
}
