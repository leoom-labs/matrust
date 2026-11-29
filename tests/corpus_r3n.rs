use matrust::Engine;
use matrust::syntax::{MAX_EXPRESSION_HEIGHT, MAX_EXPRESSION_NESTING, MAX_STATEMENT_NODES};

// Symbolic Math generated code (optimTraj fiveLinkBiped autoGen_dynSs.m:183)
// writes one long left-to-right sum of products per statement. MATLAB has no
// node cap; ours bounds memory only.

/// `x1*x2+x3*x4+...` over `pairs` products and its exact value for
/// x_i = i: sum (2k-1)(2k) = 4n(n+1)(2n+1)/6 - n(n+1), an integer below 2^53.
fn sum_of_products(pairs: usize) -> (String, String, f64) {
    let names = 2 * pairs;
    let assigns: String = (1..=names).map(|i| format!("x{i}={i};")).collect();
    let terms: Vec<String> = (1..=pairs)
        .map(|k| format!("x{}*x{}", 2 * k - 1, 2 * k))
        .collect();
    let n = pairs as u64;
    let exact = 4 * n * (n + 1) * (2 * n + 1) / 6 - n * (n + 1);
    (assigns, terms.join("+"), exact as f64)
}

#[test]
fn generated_5000_node_sum_of_products_evaluates() {
    // 2500 products: 5000 names plus 2500 operators.
    let (assigns, sum, exact) = sum_of_products(2500);
    let mut e = Engine::default();
    e.execute(&assigns).unwrap();
    e.execute(&format!("s = {sum};")).unwrap();
    e.execute(&format!("assert(s == {exact});")).unwrap();
    // The same inside a matrix row of a function, as autoGen_dynSs.m does.
    let source = format!(
        "m = g();\nassert(isequal(m, [{exact}; {exact} - 1]));\n\
         function m = g()\n{assigns}\nm = [{sum}; {sum} - 1];\nend"
    );
    e.execute(&source).unwrap();
}

#[test]
fn deepest_admitted_chain_runs_on_the_8_mib_main_stack() {
    // The binaries reserve 8 MiB of main stack on every platform (build.rs
    // sets it on Windows, where the default 1 MiB overflowed in Clone). Parse,
    // clone, evaluate and drop the tallest tree the parser admits there (the
    // chain's left spine is the tree height).
    let handle = std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(|| {
            let links = MAX_EXPRESSION_HEIGHT - 2;
            let mut chain = String::from("s = x");
            for k in 0..links {
                chain.push_str(["+x", "-y"][k % 2]);
            }
            chain.push(';');
            let mut e = Engine::default();
            e.execute("x = 2; y = 1;").unwrap();
            e.execute(&chain).unwrap();
            let plus = (0..links).filter(|k| k % 2 == 0).count() as f64;
            let minus = (0..links).filter(|k| k % 2 == 1).count() as f64;
            let expected = 2. + 2. * plus - minus;
            e.execute(&format!("assert(s == {expected});")).unwrap();
            // Function bodies go through the function-file analysis walkers.
            e.execute(&format!(
                "r = h(2, 1); assert(r == {expected});\nfunction s = h(x, y)\n{chain}\nend"
            ))
            .unwrap();
            let program = matrust::syntax::parse(&chain).unwrap();
            drop(program.clone());
            drop(program);
            // One link more than the bound is a parse error, not a crash.
            let over = format!("s = x{};", "+x".repeat(MAX_EXPRESSION_HEIGHT));
            let err = e.execute(&over).unwrap_err().to_string();
            assert!(
                err.contains(&format!(
                    "Expression tree exceeds {MAX_EXPRESSION_HEIGHT} levels"
                )),
                "{err}"
            );
        })
        .unwrap();
    handle.join().unwrap();
}

#[test]
fn node_cap_no_longer_limits_long_statements() {
    assert_eq!(MAX_STATEMENT_NODES, 1_000_000);
    // A flat literal of 45,000 values (90,000 tokens, under the 100,000-token
    // script bound) has no tree height and parses as one statement.
    let ok = format!("A=[{}];", vec!["1"; 45_000].join(","));
    let mut e = Engine::default();
    e.execute(&ok).unwrap();
    e.execute("assert(isequal(size(A), [1 45000]));").unwrap();
}

#[test]
fn nesting_beyond_128_levels_still_errors() {
    assert_eq!(MAX_EXPRESSION_NESTING, 128);
    let nested = |levels: usize| format!("x = {}1{};", "(".repeat(levels), ")".repeat(levels));
    let mut e = Engine::default();
    e.execute(&nested(100)).unwrap();
    let err = e.execute(&nested(129)).unwrap_err().to_string();
    assert!(
        err.contains("Expression nesting exceeds 128 levels"),
        "{err}"
    );
}

// ifem showmesh/showsolution draw adaptive meshes with trisurf and
// patch('Faces',...,'Vertices',...); MATLAB has no 100,000-face cap.
const GRID: &str = "n = 389; [I, J] = ndgrid(1:n-1, 1:n-1); k = I(:) + (J(:) - 1) * n; \
     T = [k k+1 k+n; k+1 k+n+1 k+n]; [X, Y] = meshgrid(1:n); Z = X + Y;";

#[test]
fn trisurf_draws_300000_triangles() {
    let mut e = Engine::default();
    e.execute(GRID).unwrap();
    e.execute(
        "T = T(1:300000, :); h = trisurf(T, X(:), Y(:), Z(:)); F = get(h, 'Faces'); \
         assert(isequal(size(F), [300000 3])); assert(isequal(F, T)); \
         V = get(h, 'Vertices'); assert(isequal(size(V), [n*n 3]));",
    )
    .unwrap();
}

#[test]
fn indexed_patch_holds_250000_faces() {
    let mut e = Engine::default();
    e.execute(GRID).unwrap();
    e.execute(
        "F = T(1:250000, :); h = patch('Faces', F, 'Vertices', [X(:) Y(:)], 'FaceColor', 'none'); \
         G = get(h, 'Faces'); assert(isequal(size(G), [250000 3])); assert(isequal(G, F));",
    )
    .unwrap();
}
