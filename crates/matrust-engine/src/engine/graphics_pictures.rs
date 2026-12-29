//! Pictures that one command draws on several axes, such as the magnitude and
//! phase of `bode`. The next command of this kind takes the place of the whole
//! picture, not only of the axes that were drawn last.
use super::{Engine, Execution, Result, Value};
use crate::{
    Matrix, ObjectIdentity,
    plot::{Figure, Position},
};

/// More pictures than anybody keeps open; the oldest is forgotten first.
const KEPT: usize = 64;

#[derive(Clone)]
struct Picture {
    axes: Vec<ObjectIdentity>,
    /// The subplot cell the picture stands in; none for a whole figure.
    host: Option<Position>,
    /// `subplot` has picked one of the axes: each can be drawn anew alone.
    split: bool,
}
#[derive(Clone, Default)]
struct Pictures(Vec<Picture>);

impl Engine {
    /// Makes room for a new picture: when the current axes belong to an older
    /// one, that goes away as a whole. `hold on` keeps it as a whole.
    pub fn replace_picture(&mut self, out: &mut Execution) -> Result<()> {
        let Some(found) = self.current_picture() else {
            return Ok(());
        };
        if let Some(figure) = self.figure.as_mut().filter(|f| f.hold) {
            for axes in figure.all_axes_mut() {
                if found.axes.iter().any(|a| a.same_object(&axes.identity)) {
                    axes.hold = true;
                    axes.extras.replace_children = false;
                }
            }
            return Ok(());
        }
        let first = &found.axes[0];
        self.ext_or_default::<Pictures>()
            .0
            .retain(|p| !p.axes[0].same_object(first));
        match found.host {
            Some(cell) => {
                self.call("subplot", subplot_arguments(cell, 1, 1, 1)?, out)?;
            }
            None => {
                self.call("clf", vec![], out)?;
            }
        }
        Ok(())
    }
    fn current_picture(&mut self) -> Option<Picture> {
        let current = self.figure.as_ref()?.axes.identity.clone();
        (self.ext_or_default::<Pictures>().0.iter())
            .find(|p| !p.split && p.axes.iter().any(|a| a.same_object(&current)))
            .cloned()
    }
    /// The place of the picture that `hold on` keeps: the next one is drawn
    /// into the same axes.
    pub fn held_picture(&mut self) -> Option<Option<Position>> {
        let held = self.figure.as_ref().is_some_and(|f| f.hold);
        held.then(|| self.current_picture())
            .flatten()
            .map(|p| p.host)
    }
    /// Remembers the axes that one command has just drawn as one picture.
    pub fn keep_picture(&mut self, axes: Vec<ObjectIdentity>, host: Option<Position>) {
        if axes.is_empty() {
            return;
        }
        let live: Vec<_> = (self.figures())
            .flat_map(|(_, f)| f.all_axes().map(|(_, a)| a.identity.clone()))
            .collect();
        let pictures = &mut self.ext_or_default::<Pictures>().0;
        pictures.retain(|p| (p.axes.iter()).any(|a| live.iter().any(|l| l.same_object(a))));
        if pictures.len() >= KEPT {
            pictures.remove(0);
        }
        pictures.push(Picture {
            axes,
            host,
            split: false,
        });
    }
    /// `subplot` picks single axes of the current figure: its pictures fall
    /// into their parts, and each part can be drawn anew alone.
    pub(super) fn split_pictures(&mut self) {
        let Some(figure) = &self.figure else { return };
        let parts: Vec<_> = figure.all_axes().map(|(_, a)| a.identity.clone()).collect();
        for picture in &mut self.ext_or_default::<Pictures>().0 {
            picture.split |= (picture.axes.iter()).any(|a| parts.iter().any(|p| p.same_object(a)));
        }
    }
    /// A plot into one part of a picture without `hold on` shows something
    /// else there: `figure`'s current axes no longer share the limits of the
    /// other parts.
    pub(super) fn leave_picture(&mut self, figure: &mut Figure) -> Result<()> {
        if figure.hold {
            return Ok(());
        }
        let current = figure.axes.identity.clone();
        let part = (self.ext_or_default::<Pictures>().0.iter())
            .any(|p| p.axes.iter().any(|a| a.same_object(&current)));
        if part {
            let current = [current];
            figure.set_linked_axes(&current, false, false);
            super::graphics::set_engine_linked_axes(self, &current, false, false)?;
        }
        Ok(())
    }
}

/// The arguments of `subplot` for panel `index` (from 1, row by row) of a grid
/// of `rows` by `columns` inside `cell`, on the grid of the cell refined as
/// often.
pub fn subplot_arguments(
    cell: Position,
    rows: usize,
    columns: usize,
    index: usize,
) -> Result<Vec<Value>> {
    let scalar = |v: usize| Value::Matrix(Matrix::scalar(v as f64));
    let (i, j) = ((index - 1) / columns, (index - 1) % columns);
    let (h, w) = (
        usize::from(cell.bottom - cell.top),
        usize::from(cell.right - cell.left),
    );
    let all_columns = usize::from(cell.columns) * columns;
    let top = usize::from(cell.top) * rows + i * h;
    let left = usize::from(cell.left) * columns + j * w;
    let cells: Vec<f64> = (top..top + h)
        .flat_map(|r| (left..left + w).map(move |c| (r * all_columns + c + 1) as f64))
        .collect();
    Ok(vec![
        scalar(usize::from(cell.rows) * rows),
        scalar(all_columns),
        Value::Matrix(Matrix::from_column_vec(1, cells.len(), cells)?),
    ])
}
