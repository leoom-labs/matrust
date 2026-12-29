//! Tests for plotSFR using the esfrChart / measureSharpness fixtures of
//! tests/image_esfr.rs and tests/image_esfr_sharp.rs.
//! Behaviour: public MathWorks plotSFR documentation (text only).
//! Numerical sources: NumPy oracles tool/refs/image/image_esfr.py and
//! tool/refs/image/image_esfr_sharp.py.
use matrust::{Array, Engine};
use serde_json::Value as Json;

fn run(e: &mut Engine, code: &str) {
    e.execute(code)
        .unwrap_or_else(|err| panic!("{code}\n{err}"));
}

fn values(e: &mut Engine, code: &str) -> Vec<f64> {
    run(e, &format!("zz__=double({code});"));
    e.variables["zz__"].data().to_vec()
}

fn text_val(e: &mut Engine, code: &str) -> String {
    run(e, &format!("zz__s=char({code});"));
    let Some(Array::Character(c)) = e.array("zz__s") else {
        panic!("{code}: expected character data");
    };
    c.to_utf8(&std::sync::atomic::AtomicBool::new(false))
        .unwrap()
}

fn error(e: &mut Engine, code: &str) -> String {
    match e.execute(code) {
        Ok(_) => panic!("{code}: expected an error"),
        Err(err) => err.to_string(),
    }
}

fn layout() -> Json {
    serde_json::from_str(include_str!("fixtures/image/image_esfr/reference.json")).unwrap()
}

fn numbers(v: &Json) -> Vec<f64> {
    v.as_array()
        .unwrap_or_else(|| panic!("not a list: {v}"))
        .iter()
        .map(|v| v.as_f64().unwrap_or(f64::NAN))
        .collect()
}

fn chart(e: &mut Engine, variable: &str, case: &str, style: &str) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/image/image_esfr")
        .join(format!("{case}.png"));
    let p = numbers(&layout()[case]["points"]);
    run(
        e,
        &format!(
            "I=imread('{}'); P=[{} {};{} {};{} {};{} {}]; {variable}=esfrChart(I,'RegistrationPoints',P,'Style','{style}');",
            path.display(),
            p[0],
            p[4],
            p[1],
            p[5],
            p[2],
            p[6],
            p[3],
            p[7]
        ),
    );
}

fn close(got: &[f64], want: &[f64], ctx: &str) {
    assert_eq!(got.len(), want.len(), "{ctx}: len mismatch");
    for (i, (a, b)) in got.iter().zip(want).enumerate() {
        assert!(
            (a - b).abs() <= 1e-12 || a == b || (a.is_nan() && b.is_nan()),
            "{ctx}[{i}]: {a} != {b}"
        );
    }
}

/// Collect line children of `ax` in creation order (Children is newest-first).
fn line_handles_count(e: &mut Engine, ax: &str, out_var: &str) -> usize {
    run(
        e,
        &format!(
            "zz_c=get({ax},'Children'); {out_var}=[]; for zz_i=numel(zz_c):-1:1, if strcmp(get(zz_c(zz_i),'Type'),'line'), {out_var}(end+1)=zz_c(zz_i); end, end;"
        ),
    );
    values(e, &format!("numel({out_var})"))[0] as usize
}

#[test]
fn plot_sfr_per_roi_aggregate_and_grayscale() {
    let mut e = Engine::default();
    chart(&mut e, "c", "extended", "Extended");
    run(&mut e, "[T,agg]=measureSharpness(c,'ROIIndex',[2 5]);");

    // Default selects the first measured row (documented plotSFR behaviour).
    run(&mut e, "plotSFR(T);");
    assert_eq!(values(&mut e, "numel(get(gcf,'Children'))"), vec![1.]);
    assert_eq!(text_val(&mut e, "get(get(gca,'Title'),'String')"), "ROI 2");

    // Explicit selection tiles 2 axes, 8 lines each, split at Nyquist, with legend.
    run(&mut e, "plotSFR(T,'ROIIndex',[2 5],'displayLegend',true);");
    run(&mut e, "axs=get(gcf,'Children');");
    assert_eq!(values(&mut e, "numel(axs)"), vec![2.]);
    let want_rgb_legend = [
        "Red Channel",
        "Green Channel",
        "Blue Channel",
        "Luminance Channel",
        "Red Channel Beyond Nyquist",
        "Green Channel Beyond Nyquist",
        "Blue Channel Beyond Nyquist",
        "Luminance Channel Beyond Nyquist",
    ];
    for (_, ax) in e.figure.as_ref().unwrap().all_axes() {
        assert!(ax.legend, "expected legend when displayLegend is true");
        let entries: Vec<String> = ax
            .legend_entries()
            .map(|(_, s)| s.label.to_string())
            .collect();
        assert_eq!(entries, want_rgb_legend);
    }

    // Children are newest-first, so axs(2) is ROI 2 and axs(1) is ROI 5.
    for (ax_idx, row_idx, roi_num) in [(2, 1, 2), (1, 2, 5)] {
        let ax = format!("axs({ax_idx})");
        assert_eq!(line_handles_count(&mut e, &ax, "ls"), 8);
        assert_eq!(
            text_val(&mut e, &format!("get(get({ax},'Title'),'String')")),
            format!("ROI {roi_num}")
        );
        assert_eq!(
            text_val(&mut e, &format!("get(get({ax},'XLabel'),'String')")),
            "Spatial Frequency (Line pairs per pixel)"
        );
        assert_eq!(
            text_val(&mut e, &format!("get(get({ax},'YLabel'),'String')")),
            "SFR (Spatial Frequency Response)"
        );
        let want_f = values(&mut e, &format!("T.SFR{{{row_idx}}}.F"));
        for (line_idx, (col, label)) in [
            ("SFR_R", "Red Channel"),
            ("SFR_G", "Green Channel"),
            ("SFR_B", "Blue Channel"),
            ("SFR_Y", "Luminance Channel"),
        ]
        .iter()
        .enumerate()
        {
            let want_y = values(&mut e, &format!("T.SFR{{{row_idx}}}.{col}"));
            let split = want_f.iter().position(|&f| f > 0.5).unwrap();
            for (offset, range, style) in [(0, 0..split, "-"), (4, split..want_f.len(), "--")] {
                let k = line_idx + offset + 1;
                close(
                    &values(&mut e, &format!("get(ls({k}),'XData')")),
                    &want_f[range.clone()],
                    "SFR XData",
                );
                close(
                    &values(&mut e, &format!("get(ls({k}),'YData')")),
                    &want_y[range],
                    "SFR YData",
                );
                assert_eq!(
                    text_val(&mut e, &format!("get(ls({k}),'LineStyle')")),
                    style
                );
                let expected_label = if offset == 0 {
                    label.to_string()
                } else {
                    format!("{label} Beyond Nyquist")
                };
                assert_eq!(
                    text_val(&mut e, &format!("get(ls({k}),'DisplayName')")),
                    expected_label
                );
            }
        }
    }

    // ROIIndex selection on sharpnessTable.
    run(&mut e, "plotSFR(T,'ROIIndex',5);");
    assert_eq!(values(&mut e, "numel(get(gcf,'Children'))"), vec![1.]);
    assert_eq!(text_val(&mut e, "get(get(gca,'Title'),'String')"), "ROI 5");

    run(
        &mut e,
        "plotSFR(T,ROIIndex=uint8([5 5 2]),displayLegend=false,displayTitle=0);",
    );
    assert_eq!(values(&mut e, "numel(get(gcf,'Children'))"), vec![2.]);
    assert!(
        e.figure
            .as_ref()
            .unwrap()
            .all_axes()
            .all(|(_, ax)| !ax.legend && ax.title.is_empty())
    );

    // Aggregate tables ignore ROIIndex, including unavailable indices.
    run(&mut e, "plotSFR(agg,ROIIndex=99);");
    run(&mut e, "axs=get(gcf,'Children');");
    let n_agg = values(&mut e, "height(agg)")[0] as usize;
    assert_eq!(values(&mut e, "numel(axs)"), vec![n_agg as f64]);

    for k in 1..=n_agg {
        let ax = format!("axs({})", n_agg - k + 1);
        assert_eq!(line_handles_count(&mut e, &ax, "ls"), 8);
        let orientation = text_val(&mut e, &format!("agg.Orientation({k})"));
        let title = if orientation == "vertical" {
            "Average Vertical SFR"
        } else {
            "Average Horizontal SFR"
        };
        assert_eq!(
            text_val(&mut e, &format!("get(get({ax},'Title'),'String')")),
            title
        );
        let f = values(&mut e, &format!("agg.SFR{{{k}}}.F"));
        let y = values(&mut e, &format!("agg.SFR{{{k}}}.SFR_G"));
        close(
            &values(&mut e, "[get(ls(2),'XData') get(ls(6),'XData')]"),
            &f,
            "aggregate F",
        );
        close(
            &values(&mut e, "[get(ls(2),'YData') get(ls(6),'YData')]"),
            &y,
            "aggregate SFR_G",
        );
    }

    // Grayscale image form (1 channel: SFR_I).
    run(
        &mut e,
        "[X,Y]=meshgrid(1:120,1:160); t=5*(pi/180); d=(X-60.3)*cos(t)+(Y-80.5)*sin(t); G=0.1+0.8*0.5*(1+erf(d/sqrt(2))); Tg=measureSharpness(G,[11 11 98 138]); plotSFR(Tg);",
    );
    assert_eq!(values(&mut e, "numel(get(gcf,'Children'))"), vec![1.]);
    assert_eq!(line_handles_count(&mut e, "gca", "ls"), 2);
    let got_x = values(&mut e, "[get(ls(1),'XData') get(ls(2),'XData')]");
    let got_y = values(&mut e, "[get(ls(1),'YData') get(ls(2),'YData')]");
    let want_x = values(&mut e, "Tg.SFR{1}.F");
    let want_y = values(&mut e, "Tg.SFR{1}.SFR_I");
    close(&got_x, &want_x, "gray XData");
    close(&got_y, &want_y, "gray YData");
    assert_eq!(
        text_val(&mut e, "get(ls(1),'DisplayName')"),
        "Intensity Channel"
    );
    for (_, ax) in e.figure.as_ref().unwrap().all_axes() {
        assert!(
            ax.legend,
            "expected legend by default for grayscale plotSFR"
        );
        let entries: Vec<String> = ax
            .legend_entries()
            .map(|(_, s)| s.label.to_string())
            .collect();
        assert_eq!(
            entries,
            ["Intensity Channel", "Intensity Channel Beyond Nyquist"]
        );
    }
    run(&mut e, "close all;");
}

#[test]
fn plot_sfr_opens_new_figure_without_clearing_current() {
    let mut e = Engine::default();
    run(
        &mut e,
        "[X,Y]=meshgrid(1:120,1:160); t=5*(pi/180); d=(X-60.3)*cos(t)+(Y-80.5)*sin(t); G=0.1+0.8*0.5*(1+erf(d/sqrt(2))); T=measureSharpness(G,[11 11 98 138]);",
    );
    run(&mut e, "h=plot(1:3); oldfig=gcf; plotSFR(T); newfig=gcf;");
    assert_eq!(values(&mut e, "isgraphics(h)"), vec![1.]);
    assert_eq!(values(&mut e, "isequal(oldfig,newfig)"), vec![0.]);
    close(
        &values(&mut e, "get(h,'YData')"),
        &[1., 2., 3.],
        "preserved plot YData",
    );
    assert_eq!(values(&mut e, "numel(get(newfig,'Children'))"), vec![1.]);
    run(&mut e, "close all;");
}

#[test]
fn validation_errors_and_help_examples() {
    let mut e = Engine::default();
    run(&mut e, "bad=table([1;2],'VariableNames',{'X'});");
    assert!(error(&mut e, "plotSFR(1);").contains("sharpness table"));
    assert!(error(&mut e, "plotSFR(bad);").contains("sharpness table"));

    run(
        &mut e,
        "[X,Y]=meshgrid(1:120,1:160); t=5*(pi/180); d=(X-60.3)*cos(t)+(Y-80.5)*sin(t); G=0.1+0.8*0.5*(1+erf(d/sqrt(2))); [Tg,agg]=measureSharpness(G,[11 11 98 138]);",
    );
    assert!(error(&mut e, "plotSFR(Tg,'Parent',gca);").contains("not supported yet"));
    assert!(error(&mut e, "plotSFR(Tg,'ROIIndex',99);").contains("not found"));
    assert!(error(&mut e, "plotSFR(Tg,'ROIIndex',[1 1;1 1]);").contains("vector"));
    assert!(error(&mut e, "plotSFR(Tg,'ROIIndex',[]);").contains("non-empty"));
    assert!(error(&mut e, "plotSFR(Tg,'ROIIndex',0.5);").contains("positive integer"));
    assert!(error(&mut e, "plotSFR(Tg,'displayTitle',2);").contains("0 or 1"));
    assert!(error(&mut e, "plotSFR(Tg,'displayLegend',[1 0]);").contains("scalar"));
    assert!(error(&mut e, "plotSFR(Tg,'ShowMTF50',true);").contains("unsupported option"));
    assert!(error(&mut e, "plotSFR(Tg,'ROIIndex');").contains("name-value pairs"));
    assert!(error(&mut e, "[a,b]=plotSFR(Tg);").contains("too many output arguments"));
    assert!(error(&mut e, "plotSFR();").contains("not enough input"));
    run(&mut e, "bad2=agg(1,:); bad2.Orientation=strings(1,0);");
    assert!(error(&mut e, "plotSFR(bad2);").contains("'Orientation'"));

    // Execute the actual help example, including its expected output, so
    // help edits cannot silently drift from the filtered gate's coverage.
    let pages = matrust::help::parse_pages(include_str!("../assets/help/functions.md"));
    for line in pages["plotSFR"]
        .lines()
        .filter_map(|l| l.strip_prefix("Example: "))
    {
        let (code, expected) = line.split_once('%').unwrap();
        let result = e
            .execute(code.trim())
            .unwrap_or_else(|err| panic!("plotSFR: {err}"));
        assert_eq!(
            result.output.join(" ").split_whitespace().last(),
            Some(expected.trim()),
            "plotSFR"
        );
    }
    run(&mut e, "close all;");
}

#[test]
fn rejected_tables_and_budgets_preserve_existing_graphics() {
    let mut e = Engine::default();
    run(
        &mut e,
        "old=plot([1 2],[3 4]); oldax=gca; F=[0;0.25;0.75;1]; S=table(F,[1;0.8;0.2;0],'VariableNames',{'F','SFR_I'}); T=table([1;2],{S;17},'VariableNames',{'ROI','SFR'});",
    );
    assert!(error(&mut e, "plotSFR(T,ROIIndex=[1 2]);").contains("SFR column entries"));
    run(
        &mut e,
        "assert(isgraphics(old)); assert(isequal(oldax,gca)); assert(isequal(get(old,'YData'),[3 4]));",
    );
    run(
        &mut e,
        "T=table((1:17)',repmat({S},17,1),'VariableNames',{'ROI','SFR'});",
    );
    assert!(error(&mut e, "plotSFR(T,ROIIndex=1:17);").contains("at most 16"));
    run(
        &mut e,
        "assert(isgraphics(old)); Z=table(zeros(0,1),cell(0,1),'VariableNames',{'ROI','SFR'});",
    );
    assert!(error(&mut e, "plotSFR(Z);").contains("no rows"));
    // Module-wide point accounting catches multi-channel data that would fit
    // the lower-level per-line guard, before drawing the first ROI.
    run(
        &mut e,
        "F=(0:250000)'/250000; S=table(F,F,F,F,F,'VariableNames',{'F','SFR_R','SFR_G','SFR_B','SFR_Y'}); T=table(1,{S},'VariableNames',{'ROI','SFR'});",
    );
    assert!(error(&mut e, "plotSFR(T);").contains("1000000 plotted points"));
    run(&mut e, "assert(isgraphics(old));");
    run(&mut e, "close all;");
}

#[test]
fn drawing_workspace_budget_is_checked_before_opening_figure() {
    let mut e = Engine::with_limits(matrust::engine::Limits {
        memory_bytes: 8192,
        ..matrust::engine::Limits::default()
    });
    run(
        &mut e,
        "old=plot([1 2],[3 4]); F=(0:63)'/63; S=table(F,F,F,F,F,'VariableNames',{'F','SFR_R','SFR_G','SFR_B','SFR_Y'}); T=table(1,{S},'VariableNames',{'ROI','SFR'});",
    );
    assert!(error(&mut e, "plotSFR(T);").contains("plotSFR: workspace exceeds"));
    run(
        &mut e,
        "assert(isgraphics(old)); assert(isequal(get(old,'YData'),[3 4])); close all;",
    );
}

/// Manual timing probe in the optimized gate profile. Run separately with
/// IPT_PLOT_WORKERS=1 and 4; the implementation itself adds no worker pool.
#[test]
#[ignore = "manual optimized-profile timing"]
fn plot_timings() {
    let workers = std::env::var("IPT_PLOT_WORKERS")
        .unwrap_or_else(|_| "1".into())
        .parse::<usize>()
        .unwrap();
    matrust::initialize_worker_pool(workers).unwrap();
    let mut e = Engine::default();
    chart(&mut e, "c", "extended", "Extended");
    run(&mut e, "S=measureSharpness(c,'ROIIndex',1:16);");
    for (name, command) in [
        ("SFR one ROI", "plotSFR(S);"),
        ("SFR 16 ROIs", "plotSFR(S,ROIIndex=1:16);"),
    ] {
        run(&mut e, command);
        run(&mut e, "close all;");
        let start = std::time::Instant::now();
        for _ in 0..20 {
            run(&mut e, command);
            run(&mut e, "close all;");
        }
        eprintln!(
            "workers={workers}, {name}: {:.3} ms/call (20 calls)",
            start.elapsed().as_secs_f64() * 1000. / 20.
        );
    }
}
