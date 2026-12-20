//! Selected-axes SVG export test that builds its figure through the engine
//! (from the inline test module of src/plot/svg.rs, same module name).
mod selected_export_tests {
    use std::sync::atomic::AtomicBool;

    fn panel<'a>(svg: &'a str, clip: &str) -> &'a str {
        let clip_offset = svg.find(&format!("<clipPath id=\"{clip}\">")).unwrap();
        let begin = svg[..clip_offset].rfind("<svg ").unwrap();
        let end = clip_offset + svg[clip_offset..].find("</svg>").unwrap() + "</svg>".len();
        &svg[begin..end]
    }

    #[test]
    fn selected_tiled_subtree_preserves_exact_source_geometry_data_and_style() {
        let mut engine = crate::Engine::default();
        engine.execute("tiledlayout(1,2);nexttile;plot([1 2],[4 8],'Color',[1 0 0],'LineWidth',2);title('LEFT');nexttile;h=semilogy([1 2],[-2 -4]);title('RIGHT');set(gca,'XLim',[0 3],'YLim',[-10 -1],'XGrid','off','YGrid','on');legend(h,{'RIGHT KEY'},'Interpreter','none');sgtitle('SHARED ONLY');").unwrap();
        let figure = engine.figure.as_ref().unwrap();
        let cancel = AtomicBool::new(false);
        let whole = figure.svg_without_background(&cancel).unwrap();
        let mut axes: Vec<_> = figure.all_axes().collect();
        axes.sort_by_key(|(position, _)| *position);
        assert_eq!(axes.len(), 2);
        for (index, (position, _)) in axes.into_iter().enumerate() {
            let selected = figure
                .svg_axes_without_background(position, &cancel)
                .unwrap();
            let clip = format!("axes{index}");
            assert_eq!(panel(&selected, &clip), panel(&whole, &clip));
            assert_eq!(selected.matches("<svg ").count(), 2);
            assert!(!selected.contains("SHARED ONLY"));
            assert!(!selected.contains(&format!("<clipPath id=\"axes{}\">", 1 - index)));
        }
    }
}
