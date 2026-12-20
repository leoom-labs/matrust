//! Continuous chart modes change only at accepted major steps. The solver owns
//! all integrated values, including the restart after a transition reset.
use super::model::{ChartModel, ChartUpdate, DataScope, DataUpdateMethod};
use super::runtime::ChartRuntime;
use crate::blocksim::block::R;
use crate::blocksim::blocks::s5_chart::{ChartEngine, ResolvedData};
use crate::engine::Value;
use crate::syntax::{Expr, Token};

struct Variable {
    name: String,
    derivative: String,
    initial: f64,
    value: f64,
}

#[derive(Default)]
pub(crate) struct Continuous {
    variables: Vec<Variable>,
    surfaces: Vec<(Expr, Expr)>,
    pub locate: bool,
}

fn collect(expr: &Expr, out: &mut Vec<(Expr, Expr)>) {
    if let Expr::Not(inner) = expr {
        collect(inner, out);
    } else if let Expr::Binary(op, left, right) = expr {
        match op {
            Token::And | Token::Or | Token::ShortAnd | Token::ShortOr => {
                collect(left, out);
                collect(right, out);
            }
            Token::Less | Token::LessEqual | Token::Greater | Token::GreaterEqual => {
                out.push((*left.clone(), *right.clone()))
            }
            _ => {}
        }
    }
}

fn scalar(engine: &mut ChartEngine, expr: &Expr) -> R<f64> {
    match engine.eval_expr(expr)? {
        Value::Matrix(m) if m.data().len() == 1 => Ok(m.data()[0]),
        _ => Err("continuous Stateflow guard requires real scalar operands".into()),
    }
}

impl Continuous {
    pub fn compile(chart: &ChartModel, runtime: &ChartRuntime, locals: &[ResolvedData]) -> R<Self> {
        let mut result = Self::default();
        for d in chart
            .data
            .iter()
            .filter(|d| d.update_method == DataUpdateMethod::Continuous)
        {
            if d.scope != DataScope::Local || chart.chart_update != ChartUpdate::Continuous {
                return Err(
                    "continuous chart variables must be local to a continuous chart".into(),
                );
            }
            let var = locals
                .iter()
                .find(|v| v.id == d.id)
                .ok_or("missing chart local")?;
            let [initial] = var.initial.data.as_slice() else {
                return Err("only scalar continuous chart locals are supported".into());
            };
            let derivative = format!("{}_dot", d.name);
            if chart.data.iter().any(|other| other.name == derivative) {
                return Err(format!("chart data conflicts with derivative {derivative}"));
            }
            result.variables.push(Variable {
                name: d.name.clone(),
                derivative,
                initial: *initial,
                value: *initial,
            });
        }
        if chart.chart_update == ChartUpdate::Continuous {
            for tr in runtime.transitions() {
                if tr.source.is_some()
                    && !chart.functions.iter().any(|f| Some(f.id) == tr.parent_id)
                    && let Some(cond) = &tr.condition
                {
                    collect(cond, &mut result.surfaces);
                }
            }
        }
        Ok(result)
    }
    pub fn len(&self) -> usize {
        self.variables.len()
    }
    pub fn n_zc(&self) -> usize {
        if self.locate { self.surfaces.len() } else { 0 }
    }
    pub fn init(&mut self, xc: &mut [f64]) {
        for (x, v) in xc.iter_mut().zip(&mut self.variables) {
            *x = v.initial;
            v.value = v.initial;
        }
    }
    pub fn load(&self, engine: &mut ChartEngine, xc: &[f64]) -> R<()> {
        for (v, x) in self.variables.iter().zip(xc) {
            engine.set_scalar(&v.name, *x)?;
        }
        Ok(())
    }
    pub fn evaluate_mode(&self, runtime: &ChartRuntime, engine: &mut ChartEngine) -> R<()> {
        for v in &self.variables {
            // A new mode must never inherit the preceding mode's derivative.
            engine.set_scalar(&v.derivative, f64::NAN)?;
        }
        runtime.evaluate_mode(engine)?;
        for v in &self.variables {
            if !engine.get_scalar(&v.derivative)?.is_finite() {
                return Err(format!(
                    "continuous chart mode must assign a finite {}",
                    v.derivative
                ));
            }
        }
        Ok(())
    }
    pub fn save(&mut self, engine: &ChartEngine) -> R<()> {
        for v in &mut self.variables {
            v.value = engine.get_scalar(&v.name)?;
        }
        Ok(())
    }
    pub fn reset(&self, slots: &mut [f64]) {
        for (x, v) in slots.iter_mut().zip(&self.variables) {
            *x = v.value;
        }
    }
    pub fn derivatives(&self, engine: &ChartEngine, dx: &mut [f64]) -> R<()> {
        for (out, v) in dx.iter_mut().zip(&self.variables) {
            *out = engine.get_scalar(&v.derivative)?;
        }
        Ok(())
    }
    pub fn crossings(&self, engine: &mut ChartEngine, z: &mut [f64]) -> R<()> {
        for (out, (a, b)) in z.iter_mut().zip(&self.surfaces) {
            *out = scalar(engine, a)? - scalar(engine, b)?;
        }
        Ok(())
    }
}
