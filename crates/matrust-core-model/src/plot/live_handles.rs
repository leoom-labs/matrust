//! [`GraphicsHandle::is_live_in`] for figure snapshots: whether a handle still
//! names an object of this figure (bounded scans, no sample payloads).
use super::Figure;
use crate::graphics_objects::{GraphicsHandle, GraphicsKind, LiveFigure};

impl LiveFigure for Figure {
    fn holds_live(&self, handle: &GraphicsHandle) -> bool {
        let figure = self;
        if handle.kind == GraphicsKind::Root {
            return false;
        }
        if handle.kind == GraphicsKind::Volume {
            return figure.all_axes().take(16).any(|(_, axes)| {
                axes.extras
                    .volumes
                    .iter()
                    .take(crate::plot::MAX_VOLUMES)
                    .any(|volume| handle.object.same_object(&volume.identity))
            });
        }
        if !handle.kind.has_mutable_parent() && !handle.figure.same_object(&figure.identity) {
            return false;
        }
        match handle.kind {
            GraphicsKind::Figure => handle.object.same_object(&figure.identity),
            GraphicsKind::TiledLayout => figure
                .layout
                .as_ref()
                .is_some_and(|l| l.tiled.is_some() && handle.object.same_object(&l.identity)),
            GraphicsKind::Text if handle.axes.is_none() => {
                figure.layout.as_ref().is_some_and(|l| {
                    handle.object.same_object(&l.title_identity)
                        || handle.object.same_object(&l.xlabel_identity)
                        || handle.object.same_object(&l.ylabel_identity)
                })
            }
            GraphicsKind::TextBox => figure
                .textboxes
                .iter()
                .take(64)
                .any(|textbox| handle.object.same_object(&textbox.identity)),
            GraphicsKind::SliceViewer => figure.slice_viewers.iter().take(16).any(|sv| {
                handle.object.same_object(&sv.identity)
                    && figure
                        .all_axes()
                        .take(16)
                        .any(|(_, a)| a.identity.same_object(&sv.axes_identity))
            }),
            GraphicsKind::OrthosliceViewer => figure.orthoslice_viewers.iter().take(16).any(|ov| {
                handle.object.same_object(&ov.identity)
                    && ov.axes_identities.iter().all(|id| {
                        figure
                            .all_axes()
                            .take(16)
                            .any(|(_, a)| a.identity.same_object(id))
                    })
            }),
            GraphicsKind::Annotation => figure
                .annotations
                .iter()
                .take(64)
                .any(|ann| handle.object.same_object(&ann.identity)),
            _ => figure.all_axes().take(16).any(|(_, axes)| {
                if !handle
                    .axes
                    .as_ref()
                    .is_some_and(|id| id.same_object(&axes.identity))
                {
                    return false;
                }
                match handle.kind {
                    GraphicsKind::Axes => handle.object.same_object(&axes.identity),
                    GraphicsKind::Series => axes
                        .series
                        .iter()
                        .take(64)
                        .any(|series| handle.object.same_object(&series.identity)),
                    GraphicsKind::Baseline => axes.observe_baseline(&handle.object).is_ok(),
                    GraphicsKind::Legend => axes
                        .legend_state
                        .as_ref()
                        .is_some_and(|legend| handle.object.same_object(&legend.identity)),
                    GraphicsKind::Text
                    | GraphicsKind::Colorbar
                    | GraphicsKind::Image
                    | GraphicsKind::NumericRuler
                    | GraphicsKind::ConstantLine
                    | GraphicsKind::Rectangle
                    | GraphicsKind::Roi(_) => axes.extras.owns(&handle.object),
                    _ => false,
                }
            }),
        }
    }
}
