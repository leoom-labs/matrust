//! Faults 40, 109 and 112: a saved figure opened again without its images,
//! second y-axis, directions, aspect ratios and font sizes, and nobody said so.
use matrust::{Engine, files, plot::Figure};
use std::{path::Path, sync::atomic::AtomicBool};

fn engine(folder: &Path) -> Engine {
    let mut engine = Engine::default();
    engine.set_file_directory(folder).unwrap();
    engine
}
fn run(engine: &mut Engine, source: &str) -> String {
    engine
        .execute(source)
        .unwrap_or_else(|error| panic!("{source}: {error}"))
        .output
        .join("\n")
}
fn figure(engine: &Engine) -> &Figure {
    engine.figure.as_ref().expect("a figure")
}

/// (commands, expression that `disp` can print)
const LOOKS: &[(&str, &str)] = &[
    (
        "imagesc(magic(4));colorbar;",
        "get(findobj(gca,'Type','image'),'CData')",
    ),
    (
        "image(uint8(magic(4)*10));",
        "class(get(findobj(gca,'Type','image'),'CData'))",
    ),
    (
        "imshow(uint8(cat(3,magic(4),magic(4)',eye(4))*12));",
        "get(gca,'YDir')",
    ),
    (
        "imagesc([2 6],[1 9],[1 2.5;NaN 4]);axis xy;",
        "get(findobj(gca,'Type','image'),'XData')",
    ),
    ("imagesc(int16([-300 5;7 900]));caxis([0 40]);", "caxis()"),
    (
        "imagesc(ones(3)*pi);hold on;plot([1 3],[1 3],'w');",
        "numel(get(gca,'Children'))",
    ),
    (
        "plot(1:3);set(gca,'XDir','reverse','YDir','reverse');",
        "get(gca,'XDir')",
    ),
    (
        "surf(peaks(8));set(gca,'ZDir','reverse');",
        "get(gca,'ZDir')",
    ),
    ("plot(1:3);daspect([2 1 1]);", "daspect()"),
    ("surf(peaks(8));pbaspect([2 1 1]);", "pbaspect()"),
    (
        "surf(peaks(8));set(gca,'Projection','perspective');",
        "get(gca,'Projection')",
    ),
    ("plot(1:3);set(gca,'FontSize',20);", "get(gca,'FontSize')"),
    (
        "plot(1:3);set(gca,'Units','pixels');",
        "get(gca,'Position')",
    ),
    (
        "h=plot(1:3);set(h,'Tag','run','HandleVisibility','off');",
        "get(findall(gca,'Type','line'),'Tag')",
    ),
    (
        "plot(1:9,'-o','MarkerIndices',[1 5 9]);",
        "get(findobj(gca,'Type','line'),'MarkerIndices')",
    ),
    ("dendrogram(linkage([1;2;5;9]));", "get(gca,'XTickLabel')"),
    ("pie([1 2 3]);", "numel(get(gca,'Children'))"),
    ("polarplot(linspace(0,6,50),linspace(0,1,50));", "1"),
    ("heatmap([1 2;3 4]);", "1"),
    (
        "plot([1 2],[1 3]);ylabel('Left');yyaxis right;plot([1 2],[100 300]);ylabel('Right');ylim([0 400]);",
        "ylim()",
    ),
    (
        "yyaxis right;plot([1 2],[100 300]);yyaxis left;plot([1 2],[1 3]);",
        "ylim()",
    ),
    (
        "imshow(zeros(40));drawrectangle('Position',[5 6 20 10],'Label','Rust','Color','r');",
        "numel(findobj(gca,'Type','images.roi.Rectangle'))",
    ),
    (
        "imshow(zeros(40));drawpolygon('Position',[5 6;20 10;12 30]);drawcircle('Center',[20 20],'Radius',7);",
        "1",
    ),
];

fn saved_and_opened(figure: &Figure, path: &Path) -> Figure {
    files::save_figure(path, figure).unwrap();
    files::load_figure(path).unwrap()
}

#[test]
fn a_native_file_brings_back_the_same_picture() {
    let folder = tempfile::tempdir().unwrap();
    for (index, (source, value)) in LOOKS.iter().enumerate() {
        let mut e = engine(folder.path());
        run(&mut e, source);
        let before = run(&mut e, &format!("disp({value});"));
        let picture = figure(&e).svg();
        let path = folder.path().join(format!("look{index}.mrfig"));
        let opened = saved_and_opened(figure(&e), &path);
        assert!(opened.svg() == picture, "{source}: another picture");
        // The opened figure is written as the same bytes again.
        let bytes = std::fs::read(&path).unwrap();
        saved_and_opened(&opened, &path);
        assert!(
            std::fs::read(&path).unwrap() == bytes,
            "{source}: other bytes"
        );
        run(&mut e, &format!("close all;openfig('look{index}.mrfig');"));
        assert_eq!(run(&mut e, &format!("disp({value});")), before, "{source}");
    }
}

#[test]
fn panels_of_a_subplot_keep_their_own_look() {
    let folder = tempfile::tempdir().unwrap();
    for (index, (source, _)) in LOOKS.iter().enumerate() {
        // Charts that need the whole figure say so themselves.
        let mut e = engine(folder.path());
        let command = format!(
            "subplot(1,2,1);{source}subplot(1,2,2);imagesc(magic(3));axis image;title('Second');"
        );
        if e.execute(&command).is_err() {
            assert!(
                source.contains("heatmap") || source.contains("polar"),
                "{source}"
            );
            continue;
        }
        let path = folder.path().join(format!("panel{index}.mrfig"));
        let opened = saved_and_opened(figure(&e), &path);
        assert!(
            opened.svg() == figure(&e).svg(),
            "{source}: another picture"
        );
    }
}

#[test]
fn a_damaged_image_record_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let mut e = engine(folder.path());
    run(&mut e, "imagesc(magic(9));");
    let path = folder.path().join("image.mrfig");
    files::save_figure(&path, figure(&e)).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    for length in [bytes.len() - 1, bytes.len() / 2, 20] {
        assert!(
            files::decode_native_figure(&bytes[..length]).is_err(),
            "{length}"
        );
    }
    let text = br#""rows":9"#;
    let at = bytes.windows(text.len()).position(|w| w == text).unwrap();
    let mut wrong = bytes.clone();
    wrong[at + text.len() - 1] = b'8';
    assert!(files::decode_native_figure(&wrong).is_err());
}

#[test]
fn a_fig_file_keeps_directions_aspect_fonts_and_texts() {
    let folder = tempfile::tempdir().unwrap();
    for (index, (source, value)) in [
        ("plot(1:3);set(gca,'XDir','reverse');", "get(gca,'XDir')"),
        ("plot(1:3);axis ij;", "get(gca,'YDir')"),
        (
            "plot3(1:3,1:3,1:3);set(gca,'ZDir','reverse');",
            "get(gca,'ZDir')",
        ),
        ("plot(1:3);daspect([2 1 1]);", "daspect()"),
        ("plot(1:3);pbaspect([2 1 1]);", "pbaspect()"),
        (
            "plot3(1:3,1:3,1:3);set(gca,'Projection','perspective');",
            "get(gca,'Projection')",
        ),
        ("plot(1:3);set(gca,'FontSize',20);", "get(gca,'FontSize')"),
        ("plot(1:3);set(gca,'TickDir','out');", "get(gca,'TickDir')"),
        ("plot(1:3);set(gca,'LineWidth',2);", "get(gca,'LineWidth')"),
        ("plot(1:3);set(gca,'Tag','left');", "get(gca,'Tag')"),
        ("plot(1:3);axis off;", "get(gca,'Visible')"),
        (
            "plot(1:3);title('T','FontSize',20);",
            "get(get(gca,'Title'),'FontSize')",
        ),
        (
            "plot(1:3);xlabel('X','FontWeight','bold');",
            "get(get(gca,'XLabel'),'FontWeight')",
        ),
        (
            "plot(1:3);text(2,2,'Here','FontSize',14);",
            "get(findobj(gca,'Type','text'),'FontSize')",
        ),
        (
            "plot(1:3);text(2,2,'Here');",
            "get(findobj(gca,'Type','text'),'String')",
        ),
        (
            "h=plot(1:3);set(h,'Tag','run');",
            "get(findobj(gca,'Type','line'),'Tag')",
        ),
        (
            "plot(1:9,'-o','MarkerIndices',[1 5 9]);",
            "get(findobj(gca,'Type','line'),'MarkerIndices')",
        ),
    ]
    .iter()
    .enumerate()
    {
        let mut e = engine(folder.path());
        run(&mut e, source);
        let before = run(&mut e, &format!("disp({value});"));
        run(
            &mut e,
            &format!("savefig('look{index}.fig');close all;openfig('look{index}.fig');"),
        );
        assert_eq!(run(&mut e, &format!("disp({value});")), before, "{source}");
    }
}

#[test]
fn a_fig_file_that_cannot_hold_the_figure_is_refused_and_names_the_other_format() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("kept.fig"), b"older file").unwrap();
    for source in [
        "imagesc(magic(4));",
        "imshow(zeros(40));drawrectangle('Position',[5 6 20 10]);",
        "plot([1 2],[1 3]);yyaxis right;plot([1 2],[100 300]);",
        "plot(1:3);colorbar;",
        "surf(peaks(8));",
        "pie([1 2 3]);",
        "bar([1 2 3]);",
        "stem(1:3);",
        "stairs(1:3);",
        "heatmap([1 2;3 4]);",
        "plot(1:3);annotation('textbox',[.2 .2 .2 .2],'String','Note');",
    ] {
        let mut e = engine(folder.path());
        run(&mut e, source);
        let error = e.execute("savefig('kept.fig');").unwrap_err();
        assert!(error.contains(".mrfig"), "{source}: {error}");
        assert!(!error.contains("MFIG"), "{source}: {error}");
        assert_eq!(
            std::fs::read(folder.path().join("kept.fig")).unwrap(),
            b"older file"
        );
        run(&mut e, "savefig('other.mrfig');");
    }
    let cancel = AtomicBool::new(false);
    assert!(files::figure_version::load(&folder.path().join("other.mrfig"), &cancel).is_ok());
}
