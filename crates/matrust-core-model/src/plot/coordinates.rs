//! Exact immutable coordinate views (`crate::matrix::coordinates`, re-exported)
//! and the per-figure geometry ledger, bounded by [`super::MAX_PLOT_SERIES`].
use crate::Result;
pub use crate::matrix::coordinates::*;

/// Logical per-series charges are added even when two objects share a backing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GeometryLedger {
    cost: GeometryCost,
    series: usize,
}
impl GeometryLedger {
    pub fn cost(self) -> GeometryCost {
        self.cost
    }
    pub fn series(self) -> usize {
        self.series
    }
    pub(crate) fn merge(&mut self, other: Self) -> Result<()> {
        let series = self
            .series
            .checked_add(other.series)
            .ok_or("Series count overflow")?;
        if series > super::MAX_PLOT_SERIES {
            return Err("Figure exceeds series storage budget".into());
        }
        let add = |a: usize, b: usize| {
            a.checked_add(b)
                .ok_or_else(|| "Geometry accounting overflow".to_owned())
        };
        let cost = GeometryCost::from_counts(
            add(self.cost.source_units(), other.cost.source_units())?,
            add(
                self.cost.expanded_vertices(),
                other.cost.expanded_vertices(),
            )?,
            add(
                self.cost.compact_rectangles(),
                other.cost.compact_rectangles(),
            )?,
            add(self.cost.general_faces(), other.cost.general_faces())?,
            add(self.cost.retained_bytes(), other.cost.retained_bytes())?,
        )?;
        *self = Self { series, cost };
        Ok(())
    }

    /// Failure leaves the existing ledger unchanged; allocation policy is external.
    pub fn add(&mut self, cost: GeometryCost) -> Result<()> {
        let mut candidate = *self;
        candidate.series = candidate
            .series
            .checked_add(1)
            .ok_or("Series count overflow")?;
        if candidate.series > super::MAX_PLOT_SERIES {
            return Err("Figure exceeds series storage budget".into());
        }
        let sum = |a: usize, b: usize| {
            a.checked_add(b)
                .ok_or_else(|| "Geometry accounting overflow".to_owned())
        };
        candidate.cost = GeometryCost::from_counts(
            sum(self.cost.source_units(), cost.source_units())?,
            sum(self.cost.expanded_vertices(), cost.expanded_vertices())?,
            sum(self.cost.compact_rectangles(), cost.compact_rectangles())?,
            sum(self.cost.general_faces(), cost.general_faces())?,
            sum(self.cost.retained_bytes(), cost.retained_bytes())?,
        )?;
        *self = candidate;
        Ok(())
    }
}
