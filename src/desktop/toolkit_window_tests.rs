use super::*;
use egui::{Event, Pos2, Rect, Vec2};

fn frame(
    ctx: &egui::Context,
    tools: &mut Toolkits,
    size: Vec2,
    events: Vec<Event>,
) -> egui::FullOutput {
    crate::headless::run(
        ctx,
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            events,
            ..Default::default()
        },
        |root| {
            let ctx = &root.ctx().clone();
            tools.ui(ctx, false);
        },
    )
}

#[test]
fn toolkit_tabs_fill_compact_viewports_and_close_without_edits() {
    for tool in [Tool::BlockDiagram, Tool::Designer] {
        let ctx = egui::Context::default();
        let mut tools = Toolkits::default();
        tools.open_tool(tool);
        assert_eq!(tools.selected_tool(), Some(tool));
        assert_eq!(tools.tabs().collect::<Vec<_>>(), [tool]);
        for size in [
            Vec2::new(1440., 900.),
            Vec2::new(960., 650.),
            Vec2::new(640., 480.),
        ] {
            for _ in 0..5 {
                frame(&ctx, &mut tools, size, vec![]);
            }
            let rect = match tool {
                Tool::Designer => tools.designer_region(),
                Tool::BlockDiagram => tools.bd_region(),
                Tool::App(_) => unreachable!("only the two built-in tools are tested here"),
            }
            .unwrap();
            assert!(
                Rect::from_min_size(Pos2::ZERO, size).contains_rect(rect),
                "Tab {tool:?} out of {size:?}: {rect:?}"
            );
            // Docked content fills the host: no floating window remains.
            assert!(rect.width() > size.x - 40. && rect.height() > size.y - 40.);
            for id in ["Filter Designer", "block_simulation"] {
                assert!(ctx.memory(|m| m.area_rect(egui::Id::new(id))).is_none());
            }
        }
        tools.close_tool(tool);
        assert!(!tools.bd.open && !tools.designer_open);
        assert_eq!(tools.selected_tool(), None);
        frame(&ctx, &mut tools, Vec2::new(640., 480.), vec![]);
        assert!(tools.designer_region().is_none() && tools.bd_region().is_none());
    }
}

#[test]
fn tool_tabs_open_in_order_select_and_fall_back_on_close() {
    let mut tools = Toolkits::default();
    assert_eq!(tools.tabs().next(), None);
    tools.open_tool(Tool::BlockDiagram);
    tools.open_tool(Tool::Designer);
    // Opening order, like editor tabs; the newest tab is selected.
    assert_eq!(
        tools.tabs().collect::<Vec<_>>(),
        [Tool::BlockDiagram, Tool::Designer]
    );
    assert_eq!(tools.selected_tool(), Some(Tool::Designer));
    // Reopening an open tool only selects it.
    tools.open_tool(Tool::BlockDiagram);
    assert_eq!(
        tools.tabs().collect::<Vec<_>>(),
        [Tool::BlockDiagram, Tool::Designer]
    );
    assert_eq!(tools.selected_tool(), Some(Tool::BlockDiagram));
    tools.deselect_tool();
    assert_eq!(tools.selected_tool(), None);
    assert!(tools.bd.open && tools.designer_open);
    tools.select_tool(Tool::BlockDiagram);
    tools.close_tool(Tool::BlockDiagram);
    assert_eq!(tools.selected_tool(), Some(Tool::Designer));
    tools.open_tool(Tool::BlockDiagram);
    assert_eq!(
        tools.tabs().collect::<Vec<_>>(),
        [Tool::Designer, Tool::BlockDiagram]
    );
    tools.close_tool(Tool::Designer);
    assert_eq!(tools.selected_tool(), Some(Tool::BlockDiagram));
    tools.close_tool(Tool::BlockDiagram);
    assert_eq!((tools.selected_tool(), tools.tabs().next()), (None, None));
    assert_eq!(tools.tab_label(Tool::BlockDiagram), "Block Diagram");
    assert_eq!(tools.tab_label(Tool::Designer), "Filter Designer");
    tools.select_tool(Tool::Designer);
    assert_eq!(
        tools.selected_tool(),
        None,
        "closed tools cannot be selected"
    );
}
