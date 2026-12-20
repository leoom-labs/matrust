//! Parallel Computing Toolbox names run serially in MatRust (one worker).
use matrust::{
    Engine,
    engine::{
        Limits, ParforCutoffOverride, ParforPath, parfor_last_path, parfor_max_retained_results,
        parfor_test_cutoff_override, reset_parfor_test_stats,
    },
    syntax::{self, StatementKind},
};

fn scalar(e: &Engine, name: &str) -> f64 {
    e.array(name)
        .unwrap()
        .scalar(0, 0)
        .unwrap()
        .into_real()
        .unwrap()
}

fn text(e: &mut Engine, source: &str) -> String {
    e.execute(source).unwrap().output.concat()
}

#[test]
fn parfor_runs_like_for_in_both_forms() {
    let mut e = Engine::default();
    e.execute("s = 0; parfor k = 1:4, s = s + k; end").unwrap();
    assert_eq!(scalar(&e, "s"), 10.);
    e.execute("parfor (k = 1:3, 4)\n x(k) = k^2;\nend\nt = sum(x);")
        .unwrap();
    assert_eq!(scalar(&e, "t"), 14.);
    let err = e
        .execute("v = []; parfor k = [5 6], v(end+1) = k; end")
        .unwrap_err();
    assert!(
        err.contains("Unable to classify the variable 'v' in the body of the parfor-loop."),
        "{err}"
    );
    let err_range = e
        .execute("r = zeros(1, 6); parfor k = [5 6], r(k) = k; end")
        .unwrap_err();
    assert!(
        err_range
            .contains("The range of a parfor statement must be increasing consecutive integers."),
        "{err_range}"
    );
}

#[test]
fn spmd_runs_its_body_once() {
    let mut e = Engine::default();
    e.execute("c = 0; spmd, c = c + 1; r = spmdIndex * 10 + spmdSize; end")
        .unwrap();
    assert_eq!(scalar(&e, "c"), 1.);
    assert_eq!(scalar(&e, "r"), 11.);
    e.execute("spmd (4)\n q = labindex + numlabs;\nend")
        .unwrap();
    assert_eq!(scalar(&e, "q"), 2.);
}

#[test]
fn open_parfor_and_spmd_blocks_wait_for_more_input() {
    assert!(syntax::is_incomplete("parfor k = 1:3"));
    assert!(syntax::is_incomplete("parfor (k = 1:3, 2)\n x = k;"));
    assert!(syntax::is_incomplete("spmd\n x = 1;"));
    assert!(!syntax::is_incomplete("spmd, x = 1; end"));
}

#[test]
fn pool_has_one_worker_and_gcp_returns_it() {
    let mut e = Engine::default();
    e.execute("p0 = gcp('nocreate'); e0 = isempty(p0);")
        .unwrap();
    assert_eq!(scalar(&e, "e0"), 1.);
    let shown = text(&mut e, "p = parpool(4);");
    assert!(
        shown.contains("1 worker (runs serially in MatRust)"),
        "{shown}"
    );
    e.execute("n = p.NumWorkers; same = gcp == p; c = strcmp(class(p), 'parallel.ProcessPool');")
        .unwrap();
    assert_eq!(scalar(&e, "n"), 1.);
    assert_eq!(scalar(&e, "same"), 1.);
    assert_eq!(scalar(&e, "c"), 1.);
    let err = e.execute("parpool").unwrap_err();
    assert!(err.contains("delete(gcp('nocreate'))"), "{err}");
    e.execute("delete(p); gone = isempty(gcp('nocreate'));")
        .unwrap();
    assert_eq!(scalar(&e, "gone"), 1.);
    e.execute("t = parpool('Threads'); tc = strcmp(class(t), 'parallel.ThreadPool');")
        .unwrap();
    assert_eq!(scalar(&e, "tc"), 1.);
}

#[test]
fn parfeval_returns_a_finished_future() {
    let mut e = Engine::default();
    e.execute(
        "F = parfeval(@(x, y) x * y, 1, 6, 7); y = fetchOutputs(F); \
         fin = strcmp(F.State, 'finished'); fc = strcmp(class(F), 'parallel.FevalFuture'); rd = F.Read;",
    )
    .unwrap();
    assert_eq!(scalar(&e, "y"), 42.);
    assert_eq!(scalar(&e, "fin"), 1.);
    assert_eq!(scalar(&e, "fc"), 1.);
    assert_eq!(scalar(&e, "rd"), 1.);
    e.execute("G = parfeval(gcp, @sqrt, 1, 81); g = fetchOutputs(G);")
        .unwrap();
    assert_eq!(scalar(&e, "g"), 9.);
}

#[test]
fn future_arrays_fetch_next_and_concatenate_outputs() {
    let mut e = Engine::default();
    e.execute(
        "a = parfeval(@(x) 10 * x, 1, 1); b = parfeval(@(x) 10 * x, 1, 2); c = parfeval(@(x) 10 * x, 1, 3);\n\
         F = [a b c]; [i1, v1] = fetchNext(F); [i2, v2] = fetchNext(F);\n\
         all = fetchOutputs(F); s = sum(all); n = size(all, 1);\n\
         cells = fetchOutputs(F, 'UniformOutput', false); isc = iscell(cells);",
    )
    .unwrap();
    assert_eq!(scalar(&e, "i1"), 1.);
    assert_eq!(scalar(&e, "v1"), 10.);
    assert_eq!(scalar(&e, "i2"), 2.);
    assert_eq!(scalar(&e, "v2"), 20.);
    assert_eq!(scalar(&e, "s"), 60.);
    assert_eq!(scalar(&e, "n"), 3.);
    assert_eq!(scalar(&e, "isc"), 1.);
    let err = e.execute("fetchNext(F); fetchNext(F);").unwrap_err();
    assert!(err.contains("all futures have been read"), "{err}");
}

#[test]
fn errors_in_futures_are_kept_until_fetch() {
    let mut e = Engine::default();
    e.execute("F = parfeval(@error, 0, 'boom'); k = strcmp(class(F.Error), 'MException');")
        .unwrap();
    assert_eq!(scalar(&e, "k"), 1.);
    let err = e.execute("fetchOutputs(F)").unwrap_err();
    assert!(
        err.contains("One or more futures resulted in an error"),
        "{err}"
    );
    assert!(err.contains("boom"), "{err}");
    e.execute("after = 3;").unwrap();
    assert_eq!(scalar(&e, "after"), 3.);
}

#[test]
fn batch_runs_functions_at_once() {
    let mut e = Engine::default();
    e.execute(
        "j = batch(@plus, 1, {2, 3}); wait(j); r = fetchOutputs(j); v = r{1}; ic = iscell(r);",
    )
    .unwrap();
    assert_eq!(scalar(&e, "v"), 5.);
    assert_eq!(scalar(&e, "ic"), 1.);
    let err = e.execute("batch(@plus, 1, 2)").unwrap_err();
    assert!(err.contains("cell array"), "{err}");
}

#[test]
fn gpu_arrays_are_ordinary_arrays() {
    let mut e = Engine::default();
    e.execute(
        "g = gpuArray([1 2 3]); h = gather(g * 2); s = sum(h); same = isequal(class(g), 'double');",
    )
    .unwrap();
    assert_eq!(scalar(&e, "s"), 12.);
    assert_eq!(scalar(&e, "same"), 1.);
    e.execute("[a, b] = gather(1, 2); t = a + b;").unwrap();
    assert_eq!(scalar(&e, "t"), 3.);
}

#[test]
fn gpu_arrays_pass_nd_values_through() {
    let mut e = Engine::default();
    e.execute(
        "p = reshape(1:24, 2, 3, 4); g = gpuArray(p); h = gather(g); \
         ok = isequal(g, p) && isequal(h, p) && isequal(size(h), [2 3 4]) \
         && ~isgpuarray(g) && ~isgpuarray(p) && ~isgpuarray(1) && islogical(isgpuarray(p));",
    )
    .unwrap();
    assert_eq!(scalar(&e, "ok"), 1.);
}

#[test]
fn constructors_accept_gpu_and_distributed_type_names() {
    // vfi-toolkit ExogShockSetup_FHorz.m:222: zeros(prod(n_z),length(n_z),N_j,'gpuArray').
    let mut e = Engine::default();
    e.execute(
        "a = zeros(2, 3, 4, 'gpuArray'); b = ones(2, 'single', 'gpuArray'); \
         c = eye(3, 'distributed'); d = nan(1, 2, 'codistributed'); r = rand(2, 3, 'gpuArray'); \
         ok = isequal(a, zeros(2, 3, 4)) && isequal(b, ones(2, 'single')) && isa(b, 'single') \
         && isequal(c, eye(3)) && isequal(size(d), [1 2]) && all(isnan(d)) && isequal(size(r), [2 3]) \
         && isa(a, 'double') && ~isgpuarray(a) && isequal(zeros('gpuArray'), 0) \
         && isa(zeros('single'), 'single') && isequal(size(ones('single')), [1 1]);",
    )
    .unwrap();
    assert_eq!(scalar(&e, "ok"), 1.);
}

const ARRAYFUN_SIZE: &str = "Line 1, column 1: All of the input arguments must be of the same size and shape.\nPrevious inputs had size 2 in dimension 1. Input #3 has size 1";

#[test]
fn gpu_arrayfun_expands_singleton_dimensions() {
    let mut e = Engine::default();
    e.execute("r = arrayfun(@(a,b) a+b, gpuArray([1;2]), 3);")
        .unwrap();
    assert_eq!(e.variables["r"].data(), &[4., 5.]);
    assert_eq!(e.array("r").unwrap().dims().as_ref(), &[2, 1]);

    e.execute("r = arrayfun(@(a,b,c) a+b+c, gpuArray([1;2]), [10 20], 1);")
        .unwrap();
    // Column-major [12 22; 13 23] (1+10+1, 2+10+1; 1+20+1, 2+20+1).
    assert_eq!(e.variables["r"].data(), &[12., 13., 22., 23.]);
    assert_eq!(e.array("r").unwrap().dims().as_ref(), &[2, 2]);

    let cpu = e.execute("arrayfun(@(a,b) a+b, [1;2], 3)").unwrap_err();
    assert_eq!(cpu, ARRAYFUN_SIZE);
    let cpu_row = e
        .execute("arrayfun(@(a,b,c) a+b+c, [1;2], [10 20], 1)")
        .unwrap_err();
    assert_eq!(cpu_row, ARRAYFUN_SIZE);

    e.execute("x=gpuArray([1;2;3]); y=x([1 3]); r=arrayfun(@(a,b) a*b, y, 2);")
        .unwrap();
    assert_eq!(e.variables["r"].data(), &[2., 6.]);
    assert_eq!(e.array("r").unwrap().dims().as_ref(), &[2, 1]);

    e.execute("x=gpuArray([1 2; 3 4; 5 6]); y=x(:,1); r=arrayfun(@(a,b) a+b, y, 1);")
        .unwrap();
    assert_eq!(e.variables["r"].data(), &[2., 4., 6.]);
    e.execute("y=x([3 1],:); r=arrayfun(@(a,b) a+b, y, 10);")
        .unwrap();
    assert_eq!(e.variables["r"].data(), &[15., 11., 16., 12.]);
    assert_eq!(e.array("r").unwrap().dims().as_ref(), &[2, 2]);

    e.execute("x=gpuArray(reshape(1:12,2,3,2)); y=x([2 1],:,1); r=arrayfun(@(a,b) a+b, y, 0);")
        .unwrap();
    assert_eq!(e.variables["r"].data(), &[2., 1., 4., 3., 6., 5.]);
    assert_eq!(e.array("r").unwrap().dims().as_ref(), &[2, 3]);

    e.execute("x=gpuArray([1;2;3]); for k=1:1, y=x(2); end; r=arrayfun(@(a,b) a*b, y, [4 5]);")
        .unwrap();
    assert_eq!(e.variables["r"].data(), &[8., 10.]);
    assert_eq!(e.array("r").unwrap().dims().as_ref(), &[1, 2]);

    let gathered = e
        .execute("arrayfun(@(a,b) a+b, gather(gpuArray([1;2])), 3)")
        .unwrap_err();
    assert_eq!(gathered, ARRAYFUN_SIZE);

    e.execute("g=gpuArray(1); f=isgpuarray(g); c=class(g); same=strcmp(c,'double');")
        .unwrap();
    assert_eq!(scalar(&e, "f"), 0.);
    assert_eq!(scalar(&e, "same"), 1.);
    assert_eq!(e.array("g").unwrap().class(), "double");

    let nonuniform = e
        .execute("arrayfun(@(a,b) a+b, gpuArray([1;2]), 3, 'UniformOutput', false)")
        .unwrap_err();
    assert_eq!(nonuniform, ARRAYFUN_SIZE);

    let mismatch = e
        .execute("arrayfun(@(a,b) a+b, gpuArray([1;2]), [1;2;3])")
        .unwrap_err();
    assert!(
        mismatch.contains("All of the input arguments must be of the same size and shape."),
        "{mismatch}"
    );
    assert!(mismatch.contains("Input #3"), "{mismatch}");
}

#[test]
fn parallel_names_exist() {
    let mut e = Engine::default();
    e.execute(
        "x = [exist('parfor') exist('spmd') exist('parpool') exist('gcp') exist('parfeval') \
         exist('batch') exist('gpuArray') exist('gather') exist('fetchOutputs')]; m = min(x);",
    )
    .unwrap();
    assert!(scalar(&e, "m") > 0.);
}

#[test]
fn review_pool_is_a_gc_root_until_deleted() {
    let mut e = Engine::default();
    e.execute("p=parpool; clear p; F=cell(1,1030); for k=1:1030,F{k}=parfeval(@plus,1,1,1);end; gone=isempty(gcp('nocreate'));").unwrap();
    assert_eq!(scalar(&e, "gone"), 0.);
    e.execute("p=gcp('nocreate'); assert(p.NumWorkers==1); delete(p); gone=isempty(gcp('nocreate')); clear p F; q=parpool; assert(q==gcp('nocreate')); delete(q);").unwrap();
    assert_eq!(scalar(&e, "gone"), 1.);
}

#[test]
fn review_worker_argument_expressions_are_evaluated_before_body() {
    let mut e = Engine::default();
    for code in [
        "parfor (i=1:2,error('must evaluate')),disp(i);end",
        "spmd (error('must evaluate')),disp(1);end",
        "spmd (1,error('must evaluate')),disp(1);end",
        "parfor (i=1:0,error('must evaluate')),disp(i);end",
    ] {
        let err = e.execute(code).unwrap_err();
        assert!(err.contains("must evaluate"), "{code}: {err}");
    }
    e.execute("ans=123; calls=0; function n=countworker(), global counter; counter=counter+1; n=4; end; global counter; counter=0; parfor (i=1:2,countworker()),calls=calls+1;end; spmd (countworker(),countworker()),calls=calls+1;end; assert(counter==3); assert(calls==3); assert(ans==123);").unwrap();
}

#[test]
fn parfor_parses_into_own_ast_node() {
    let plain = syntax::parse("parfor k = 1:4, x(k) = k; end").unwrap();
    assert!(matches!(
        plain[0].kind,
        StatementKind::ParFor { workers: None, .. }
    ));
    let paren = syntax::parse("parfor (k = 1:4, 2), x(k) = k; end").unwrap();
    assert!(matches!(
        paren[0].kind,
        StatementKind::ParFor {
            workers: Some(_),
            ..
        }
    ));
    let for_stmt = syntax::parse("for k = 1:4, x(k) = k; end").unwrap();
    assert!(matches!(for_stmt[0].kind, StatementKind::For { .. }));
    let spmd_stmt = syntax::parse("spmd, x = 1; end").unwrap();
    assert!(matches!(
        spmd_stmt[0].kind,
        StatementKind::SerialBlock { .. }
    ));
}

#[test]
fn parfor_squares_display_matches_for_in_both_forms() {
    let normalize = |s: String| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut e_for = Engine::default();
    let out_for = text(
        &mut e_for,
        "r=zeros(1,4); for k=1:4, r(k)=k^2; end; disp(r)",
    );
    let mut e_plain = Engine::default();
    let out_plain = text(
        &mut e_plain,
        "r=zeros(1,4); parfor k=1:4, r(k)=k^2; end; disp(r)",
    );
    let mut e_paren = Engine::default();
    let out_paren = text(
        &mut e_paren,
        "r=zeros(1,4); M=2; parfor (k=1:4, M), r(k)=k^2; end; disp(r)",
    );
    assert_eq!(out_plain, out_for);
    assert_eq!(out_paren, out_for);
    assert_eq!(normalize(out_plain), "1 4 9 16");
    assert_eq!(normalize(out_paren), "1 4 9 16");
}

#[test]
fn parfor_and_for_stop_at_same_step_limit() {
    let limits = Limits {
        steps: Some(25),
        ..Limits::local()
    };
    let mut e_for = Engine::with_limits(limits);
    let mut e_plain = Engine::with_limits(limits);
    let mut e_paren = Engine::with_limits(limits);
    let err_for = e_for
        .execute("s = 0; for k = 1:100, s = s + k; end")
        .unwrap_err();
    let err_plain = e_plain
        .execute("s = 0; parfor k = 1:100, s = s + k; end")
        .unwrap_err();
    let err_paren = e_paren
        .execute("s = 0; parfor (k = 1:100, 2), s = s + k; end")
        .unwrap_err();
    // Same message; only the column differs, since `parfor` is longer than `for`.
    let message = |err: &str| {
        err.split_once(": ")
            .map_or(err.to_string(), |(_, m)| m.to_string())
    };
    assert_eq!(message(&err_plain), message(&err_for));
    assert_eq!(message(&err_paren), message(&err_for));
    assert_eq!(scalar(&e_plain, "s"), scalar(&e_for, "s"));
    assert_eq!(scalar(&e_paren, "s"), scalar(&e_for, "s"));
    assert!(scalar(&e_for, "s") > 0.);
}

fn matrix_bits(e: &Engine, name: &str) -> Vec<u64> {
    e.variables[name]
        .data()
        .iter()
        .map(|v| v.to_bits())
        .collect()
}

fn run_in_pool<T: Send>(threads: usize, f: impl FnOnce() -> T + Send) -> T {
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .unwrap()
        .install(f)
}

#[test]
fn parfor_threaded_deterministic_equals_for_bitwise() {
    let mut e_for = Engine::default();
    e_for
        .execute("r = zeros(1, 32); for k = 1:32, r(k) = sum(sqrt(1:k)); end")
        .unwrap();
    let e_par = run_in_pool(4, || {
        let mut e = Engine::default();
        e.execute("r = zeros(1, 32); parfor k = 1:32, r(k) = sum(sqrt(1:k)); end")
            .unwrap();
        e
    });
    assert_eq!(matrix_bits(&e_par, "r"), matrix_bits(&e_for, "r"));
}

#[test]
fn parfor_threaded_rand_eig_bitwise_identical_across_thread_counts() {
    let code = "rng(12345); r = zeros(1, 16); parfor k = 1:16, r(k) = max(abs(eig(rand(40)))); end; nxt = rand;";
    let e4 = run_in_pool(4, || {
        let mut e = Engine::default();
        e.execute(code).unwrap();
        e
    });
    let e1 = run_in_pool(1, || {
        let mut e = Engine::default();
        e.execute(code).unwrap();
        e
    });
    assert_eq!(matrix_bits(&e4, "r"), matrix_bits(&e1, "r"));
    assert_eq!(scalar(&e4, "nxt").to_bits(), scalar(&e1, "nxt").to_bits());
    assert!(
        e4.variables["r"]
            .data()
            .iter()
            .all(|&v| v.is_finite() && v > 0.)
    );
}

#[test]
fn parfor_ineligible_bodies_fall_back_to_serial() {
    let cases = [
        // Temporary variable
        (
            "r = zeros(1, 6); for k = 1:6, t = k * 2; r(k) = t + 1; end",
            "r = zeros(1, 6); parfor k = 1:6, t = k * 2; r(k) = t + 1; end",
        ),
        // User function call
        (
            "r = zeros(1, 6); for k = 1:6, r(k) = my_sq(k); end\nfunction y = my_sq(x), y = x * x; end",
            "r = zeros(1, 6); parfor k = 1:6, r(k) = my_sq(k); end\nfunction y = my_sq(x), y = x * x; end",
        ),
        // disp (I/O)
        (
            "r = zeros(1, 4); for k = 1:4, disp(k); r(k) = k; end",
            "r = zeros(1, 4); parfor k = 1:4, disp(k); r(k) = k; end",
        ),
        // No semicolon
        (
            "r = zeros(1, 3); for k = 1:3, r(k) = k * 10\nend",
            "r = zeros(1, 3); parfor k = 1:3, r(k) = k * 10\nend",
        ),
    ];
    run_in_pool(4, || {
        for (for_code, par_code) in cases {
            let mut e_for = Engine::default();
            let out_for = text(&mut e_for, for_code);
            let mut e_par = Engine::default();
            let out_par = text(&mut e_par, par_code);
            assert_eq!(
                matrix_bits(&e_par, "r"),
                matrix_bits(&e_for, "r"),
                "{par_code}"
            );
            assert_eq!(out_par, out_for, "{par_code}");
        }
    });
}

#[test]
fn parfor_threaded_error_writes_lower_k_and_reports_lowest_error() {
    let code_for = "r = zeros(1, 16); for k = 1:16, r(k) = k * (ones(1, 2) * ones(2 + (k == 5) + (k == 9), 1)); end";
    let code_par = "r = zeros(1, 16); parfor k = 1:16, r(k) = k * (ones(1, 2) * ones(2 + (k == 5) + (k == 9), 1)); end";
    let mut e_for = Engine::default();
    let err_for = e_for.execute(code_for).unwrap_err();
    let (e_par, err_par) = run_in_pool(4, || {
        let mut e = Engine::default();
        let err = e.execute(code_par).unwrap_err();
        (e, err)
    });
    let message = |err: &str| {
        err.split_once(": ")
            .map_or(err.to_string(), |(_, m)| m.to_string())
    };
    assert_eq!(message(&err_par), message(&err_for));
    let data = e_par.variables["r"].data();
    assert_eq!(&data[0..4], &[2., 4., 6., 8.]);
    assert!(data[4..].iter().all(|&v| v == 0.));
    assert_eq!(matrix_bits(&e_par, "r"), matrix_bits(&e_for, "r"));
}

#[test]
fn parfor_threaded_no_pool_fallback_matches_pooled() {
    let code = "rng(12345); r = zeros(1, 16); parfor k = 1:16, r(k) = max(abs(eig(rand(40)))); end; nxt = rand;";
    assert!(rayon::current_thread_index().is_none());
    let mut e_no_pool = Engine::default();
    e_no_pool.execute(code).unwrap();
    let e4 = run_in_pool(4, || {
        let mut e = Engine::default();
        e.execute(code).unwrap();
        e
    });
    assert_eq!(matrix_bits(&e_no_pool, "r"), matrix_bits(&e4, "r"));
    assert_eq!(
        scalar(&e_no_pool, "nxt").to_bits(),
        scalar(&e4, "nxt").to_bits()
    );
}

#[test]
fn parfor_non_scalar_rhs_matches_serial_error_and_rng() {
    for threads in [1, 4] {
        run_in_pool(threads, || {
            let mut serial = Engine::default();
            let mut parallel = Engine::default();
            let prefix = "rng(42); r=zeros(1,8); ";
            let for_err = serial
                .execute(&format!("{prefix}for k=1:8, r(k)=ones(500); end"))
                .unwrap_err();
            let par_err = parallel
                .execute(&format!("{prefix}parfor k=1:8, r(k)=ones(500); end"))
                .unwrap_err();
            let message = |err: &str| {
                err.split_once(": ")
                    .map_or(err.to_string(), |(_, m)| m.to_string())
            };
            assert_eq!(message(&par_err), message(&for_err));
            assert_eq!(matrix_bits(&parallel, "r"), matrix_bits(&serial, "r"));
            assert_eq!(scalar(&parallel, "k"), scalar(&serial, "k"));
            serial.execute("nxt=rand;").unwrap();
            parallel.execute("nxt=rand;").unwrap();
            assert_eq!(scalar(&parallel, "nxt"), scalar(&serial, "nxt"));
        });
    }
}

#[test]
fn parfor_diary_replays_warnings_once_in_iteration_order() {
    let folder = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let output = run_in_pool(4, || {
        let mut engine = Engine::default();
        engine.set_file_directory(folder.path()).unwrap();
        engine
            .execute("diary('warnings.txt'); r=zeros(1,8);")
            .unwrap();
        let out = engine
            .execute("parfor k=1:8, r(k)=sum(sum(inv([1 0; 0 10^(-k-16)]))); end")
            .unwrap();
        engine.execute("diary off;").unwrap();
        out.output
    });
    assert_eq!(output.len(), 8, "{output:?}");
    let mut serial = Engine::default();
    serial.execute("r=zeros(1,8);").unwrap();
    let expected = serial
        .execute("for k=1:8, r(k)=sum(sum(inv([1 0; 0 10^(-k-16)]))); end")
        .unwrap();
    assert_eq!(output, expected.output);
    let written = std::fs::read_to_string(folder.path().join("warnings.txt")).unwrap();
    assert_eq!(
        written,
        output
            .iter()
            .map(|line| format!("{line}\n"))
            .collect::<String>()
    );
    assert!(output.windows(2).all(|w| w[0] != w[1]), "{output:?}");
}

#[test]
fn parfor_lowest_failing_k_determines_error_vs_non_scalar_across_threads() {
    let cases = [
        // Lowest failing k=5 is non-scalar; k=1..4 are written back, k=5..8 run serially.
        "rng(42); r=zeros(1,8); parfor k=1:8, r(k)=sum(rand(1 + (k==5))); end",
        // Lowest failing k=3 is an error, while k=5 would be non-scalar: must report k=3 error.
        "rng(42); r=zeros(1,8); parfor k=1:8, r(k)=sum(rand(1 + (k==5))) * (ones(1,2) * ones(2 + (k==3), 1)); end",
    ];
    for code in cases {
        let (e1, err1) = run_in_pool(1, || {
            let mut e = Engine::default();
            let err = e.execute(code).unwrap_err();
            e.execute("nxt=rand;").unwrap();
            (e, err)
        });
        let (e4, err4) = run_in_pool(4, || {
            let mut e = Engine::default();
            let err = e.execute(code).unwrap_err();
            e.execute("nxt=rand;").unwrap();
            (e, err)
        });
        assert_eq!(err4, err1, "{code}");
        assert_eq!(matrix_bits(&e4, "r"), matrix_bits(&e1, "r"), "{code}");
        assert_eq!(
            scalar(&e4, "nxt").to_bits(),
            scalar(&e1, "nxt").to_bits(),
            "{code}"
        );
    }
}

// opt-in benchmark: cargo test -- --ignored
#[test]
#[ignore = "opt-in benchmark: cargo test -- --ignored"]
fn parfor_cheap_body_uses_serial_cutoff_and_stays_within_2x_for() {
    run_in_pool(4, || {
        reset_parfor_test_stats();
        let mut e_for = Engine::with_limits(Limits::local());
        e_for.execute("r = zeros(1, 1000000);").unwrap();
        let t_for = std::time::Instant::now();
        e_for
            .execute("for k = 1:1000000, r(k) = k * 2; end")
            .unwrap();
        let for_elapsed = t_for.elapsed();

        let mut e_par = Engine::with_limits(Limits::local());
        e_par.execute("r = zeros(1, 1000000);").unwrap();
        let t_par = std::time::Instant::now();
        e_par
            .execute("parfor k = 1:1000000, r(k) = k * 2; end")
            .unwrap();
        let par_elapsed = t_par.elapsed();

        assert_eq!(parfor_last_path(), Some(ParforPath::SerialCutoff));
        assert_eq!(matrix_bits(&e_par, "r"), matrix_bits(&e_for, "r"));
        assert!(
            par_elapsed <= for_elapsed * 2,
            "parfor ({par_elapsed:?}) exceeded 2x for ({for_elapsed:?})"
        );
    });
}

#[test]
fn parfor_windowed_execution_bounds_retained_results_to_window_size() {
    let workers = 4;
    let window_size = 256usize.max(64 * workers);
    run_in_pool(workers, || {
        let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Threaded);
        reset_parfor_test_stats();
        let mut e = Engine::default();
        e.execute("r = zeros(1, 600); parfor k = 1:600, r(k) = max(abs(eig(rand(40)))); end")
            .unwrap();
        assert_eq!(parfor_last_path(), Some(ParforPath::Threaded));
        let max_retained = parfor_max_retained_results();
        assert!(
            max_retained > 0 && max_retained <= window_size,
            "retained={max_retained}, W={window_size}"
        );
    });
}

#[test]
fn gpu_provenance_survives_scalar_slot_copy_in_loop() {
    let mut e = Engine::default();
    e.execute(
        "x = gpuArray(1); for k = 1:1, y = x; end; r = gather(arrayfun(@(a,b) a+b, y, [1;2]));",
    )
    .unwrap();
    assert_eq!(e.variables["r"].data(), [2.0, 3.0]);
    assert_eq!(e.variables["r"].rows(), 2);
}

/// Function files for the lookup tests: `ufun` (in an added folder) is
/// inlined into the inner loop and uses the builtins `exp` and `Inf` (like
/// the vfi-toolkit ReturnFn); `shadow` holds an `exp.m` that shadows `exp`.
fn lookup_folders() -> (tempfile::TempDir, tempfile::TempDir, tempfile::TempDir) {
    let base = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let added = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let shadow = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    std::fs::write(
        added.path().join("ufun.m"),
        "function F = ufun(a)\nW = 1 + exp(a);\nF = -Inf;\nif W > 0\n    F = W;\nend\nend\n",
    )
    .unwrap();
    std::fs::write(
        shadow.path().join("exp.m"),
        "function y = exp(x)\ny = 100 + x;\nend\n",
    )
    .unwrap();
    (base, added, shadow)
}

fn lookup_engine(base: &std::path::Path, added: &std::path::Path) -> Engine {
    let mut e = Engine::default();
    e.set_current_folder(base).unwrap();
    e.execute(&format!("addpath('{}');", added.display()))
        .unwrap();
    e
}

const LOOKUP_LOOP: &str =
    "r=zeros(1,NN); parfor k=1:NN, s=0; for j=1:3, s=s+ufun(j*k/NN); end; r(k)=s; end";

#[test]
fn parfor_iterations_repeat_no_function_file_lookups() {
    use matrust::files::read_fallback::lookup_stat_count;
    let (base, added, _shadow) = lookup_folders();
    let mut stats = Vec::new();
    for nn in [10, 200] {
        let _g = parfor_test_cutoff_override(ParforCutoffOverride::Serial);
        let mut e = lookup_engine(base.path(), added.path());
        let before = lookup_stat_count();
        e.execute(&format!("NN={nn}; {LOOKUP_LOOP}")).unwrap();
        stats.push(lookup_stat_count() - before);
        // exp(k/NN) + exp(2k/NN) + exp(3k/NN) + 3, summed over k.
        let expected: f64 = (1..=nn)
            .map(|k| {
                (1..=3)
                    .map(|j| 1.0 + (j as f64 * k as f64 / nn as f64).exp())
                    .sum::<f64>()
            })
            .sum();
        let got: f64 = e.variables["r"].data().iter().sum();
        assert!(
            (got - expected).abs() < 1e-9 * expected,
            "{got} vs {expected}"
        );
    }
    // Lookups of the first iteration only: 190 more iterations add none.
    assert!(stats[0] > 0, "{stats:?}");
    assert_eq!(stats[0], stats[1], "per-iteration file lookups: {stats:?}");
}

/// A shadowing `exp.m` made visible between two parfor loops (by `addpath`
/// or `cd`) is used by the second loop, as by a plain `for` loop.
#[test]
fn parfor_sees_shadowing_function_after_addpath_or_cd() {
    let (base, added, shadow) = lookup_folders();
    for change in [
        format!("addpath('{}');", shadow.path().display()),
        format!("cd('{}');", shadow.path().display()),
    ] {
        let _g = parfor_test_cutoff_override(ParforCutoffOverride::Serial);
        let mut e = lookup_engine(base.path(), added.path());
        e.execute(&format!("NN=50; {LOOKUP_LOOP}; r1=r;")).unwrap();
        e.execute(&format!("{change} {LOOKUP_LOOP}; r2=r;"))
            .unwrap();
        e.execute(&LOOKUP_LOOP.replace("parfor", "for")).unwrap();
        let r1 = e.variables["r1"].data().to_vec();
        let r2 = e.variables["r2"].data().to_vec();
        let plain = e.variables["r"].data().to_vec();
        // Shadowed: each ufun call is 1 + (100 + a).
        let expected: Vec<f64> = (1..=50)
            .map(|k| (1..=3).map(|j| 101.0 + j as f64 * k as f64 / 50.0).sum())
            .collect();
        assert_ne!(r1, r2, "{change}");
        assert_eq!(r2, plain, "{change}");
        for (got, want) in r2.iter().zip(&expected) {
            assert!((got - want).abs() < 1e-12, "{change}: {got} vs {want}");
        }
    }
}

/// A function file written during the run (fopen/fprintf/fclose) shadows the
/// builtin in a later loop even after an earlier loop or parfor resolved the
/// builtin: fopen for writing drops the cached misses (resolver and slot-loop
/// check). Expected value: the file's own `y = 99` (sin(1) = 0.8415 is the
/// builtin, Rust f64::sin).
#[test]
fn loop_sees_function_file_created_mid_run() {
    let write = "f=fopen('sin.m','w'); fprintf(f,'function y=sin(x)\\ny=99;\\nend\\n'); fclose(f);";
    for (label, source) in [
        ("plain", format!("x=sin(1); {write} y=sin(1);")),
        (
            "for",
            format!("for k=1:1, x=sin(k); end; {write} for j=1:1, y=sin(j); end"),
        ),
        (
            "parfor",
            format!(
                "x=0; parfor k=1:1, x(k)=sin(k); end; {write} y=0; parfor j=1:1, y(j)=sin(j); end"
            ),
        ),
    ] {
        let _g = parfor_test_cutoff_override(ParforCutoffOverride::Serial);
        let base = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut e = Engine::default();
        e.set_current_folder(base.path()).unwrap();
        e.execute(&source).unwrap();
        assert!((scalar(&e, "x") - 1f64.sin()).abs() < 1e-15, "{label}");
        assert_eq!(scalar(&e, "y"), 99., "{label}");
    }
}
