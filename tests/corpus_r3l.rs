use matrust::Engine;

// ifem multigrid/AMG solvers (solver/mg.m:199, coarsenAMGc.m:33, mgMaxwell.m:187,
// tripremixPoisson.m:70) run sparse operators and Krylov callbacks several user-function frames
// deep. The budget of parked caller workspaces counts storage that is held: a sparse matrix by
// its stored entries, a variable read not at all, a solver's step counter not at all, and an
// operator is not a call. Frames that really hold dense data still reach the limit.
const RETAINED: &str = "Retained function caller workspaces/evaluation estimates exceed 256 MiB";

const CHAIN: &str = "
function r = outer(A)
  B = A';
  r = middle(A, B);
end
function r = middle(A, B)
  C = A + B;
  r = inner(A, B, C);
end
function r = inner(A, B, C)
  n = size(A, 1);
  idx = false(n, 1); idx(1:2:n) = true;
  m = nnz(idx);
  D = spdiags(1./diag(A(idx,idx)), 0, m, m);
  T = speye(n);
  E = T*A*T + B;
  r = [full(sum(diag(D))), nnz(E), nnz(C)];
end
";

// Every frame owns one 3000x3000 full matrix (72 MB); `last` frames are stacked.
const DEEP: &str = "
function r = deep(k, last)
  L = zeros(3000) + k;
  if k < last
    r = deep(k + 1, last) + L(1);
  else
    r = L(1);
  end
end
";

// Three parked 72 MB frames; the innermost statement first holds a 58 MB temporary and then
// divides a full vector by a sparse one, as an operator or through a function handle.
const OPERATOR: &str = "
function r = op_chain(k, last, call)
  L = zeros(3000) + k;
  if k < last
    r = op_chain(k + 1, last, call) + L(1);
  else
    n = 1000; v = (1:n)'; s = sparse(v);
    if call
      g = @(a, b) a ./ b;
      r = sum(sum(ones(2700))) + full(sum(g(v, s)));
    else
      r = sum(sum(ones(2700))) + full(sum(v ./ s));
    end
  end
end
";

// Two parked 72 MB frames and a third that runs pcg on a function operator with twenty distinct
// eigenvalues: twenty steps, each of which the solver counts against the statement (4.8 MB a step).
const SOLVER: &str = "
function r = slv_chain(k, last)
  L = zeros(3000) + k;
  if k < last
    r = slv_chain(k + 1, last) + L(1);
  else
    n = 200000; b = ones(n, 1);
    [x, flag, relres, iter] = pcg(@apply_d, b, 1e-10, 40);
    assert(flag == 0 && iter >= 16);
    assert(norm(apply_d(x) - b) < 1e-6);
    r = L(1);
  end
end
function y = apply_d(x)
  n = numel(x);
  d = mod((0:n-1)', 20) + 1;
  y = d .* x;
end
";

fn limited() -> Engine {
    // The 256 MiB budgets of `Engine::default()`.
    Engine::default()
}

#[test]
fn sparse_frames_in_user_call_chain_stay_under_retained_budget() {
    let mut e = limited();
    let source = format!(
        "n = 60000; k = (1:n)';
         A = spdiags([k+1, ones(n,9)], [0 -2 -1 1 2 -5000 5000 -20000 20000 7], n, n);
         assert(nnz(A) > 500000 && nnz(A) < 700000);
         r = outer(A);
         assert(abs(r(1) - sum(1./(k(1:2:n)+1))) < 1e-9);
         assert(r(2) == nnz(A + A') && r(3) == r(2));
         {CHAIN}"
    );
    e.execute(&source).unwrap();
}

#[test]
fn dense_frames_in_user_call_chain_still_exceed_retained_budget() {
    // Three frames hold 216 MB; six hold 432 MB, and the call out of the fourth is refused.
    let mut e = limited();
    e.execute(&format!("r = deep(1, 3); assert(r == 6); {DEEP}"))
        .unwrap();
    let mut e = limited();
    let err = e
        .execute(&format!("r = deep(1, 6); {DEEP}"))
        .unwrap_err()
        .to_string();
    assert!(err.contains(RETAINED), "{err}");
}

#[test]
fn sparse_operator_on_the_full_path_is_not_a_function_call() {
    let mut e = limited();
    e.execute(&format!(
        "r = op_chain(1, 4, false); assert(r == 2700^2 + 1000 + 6); {OPERATOR}"
    ))
    .unwrap();
    // The same statement through a handle is a call and keeps the limit.
    let mut e = limited();
    let err = e
        .execute(&format!("r = op_chain(1, 4, true); {OPERATOR}"))
        .unwrap_err()
        .to_string();
    assert!(err.contains(RETAINED), "{err}");
}

#[test]
fn krylov_steps_are_not_retained_for_the_frame_under_a_callback() {
    let mut e = limited();
    e.execute(&format!("r = slv_chain(1, 3); assert(r == 6); {SOLVER}"))
        .unwrap();
}
