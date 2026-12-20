//! lu, qr, chol, pinv, null, orth, expm, logm, sqrtm, mldivide, mrdivide, cond, norm.
//! The review cases use stored reference values; factor signs that LAPACK leaves free
//! (null/orth bases) are checked through invariants (projectors, orthogonality, residuals).
use matrust::{Engine, Matrix};

fn run(src: &str) -> Engine {
    let mut e = Engine::default();
    e.execute(src).unwrap_or_else(|err| panic!("{src}: {err}"));
    e
}
fn fail(src: &str) -> String {
    Engine::default().execute(src).unwrap_err()
}
fn scalar(e: &Engine, name: &str) -> f64 {
    let m: &Matrix = &e.variables[name];
    assert_eq!(m.len(), 1);
    m.data()[0]
}
fn close(src: &str, name: &str, want: f64, tol: f64) {
    let got = scalar(&run(src), name);
    assert!(
        (got - want).abs() <= tol * want.abs().max(1.0),
        "{src}: {got} vs {want}"
    );
}
fn small(src: &str) {
    let e = run(src);
    let got = scalar(&e, "err");
    assert!(got < 1e-12, "{src}: err {got}");
}
fn values(e: &Engine, name: &str, shape: (usize, usize), want: &[f64], tol: f64) {
    let m: &Matrix = &e.variables[name];
    assert_eq!((m.rows(), m.cols()), shape, "{name} shape");
    for (g, w) in m.data().iter().zip(want) {
        assert!(
            (g - w).abs() <= tol * w.abs().max(1.0),
            "{name}: {:?} vs {want:?}",
            m.data()
        );
    }
}

const A: &str = "A=[1 2 3;4 5 6;7 8 10]; B=[2 -1 0;4 3 1]; ";

#[test]
fn lu_forms_and_pivoting() {
    let e = run(&format!(
        "{A}[L,U,P]=lu(A); [L2,U2]=lu(A); Y=lu(A); [~,~,p]=lu(A,'vector');"
    ));
    values(
        &e,
        "L",
        (3, 3),
        &[1., 1. / 7., 4. / 7., 0., 1., 0.5, 0., 0., 1.],
        1e-14,
    );
    values(
        &e,
        "U",
        (3, 3),
        &[7., 0., 0., 8., 6. / 7., 0., 10., 11. / 7., -0.5],
        1e-14,
    );
    values(&e, "P", (3, 3), &[0., 1., 0., 0., 0., 1., 1., 0., 0.], 0.0);
    values(&e, "p", (1, 3), &[3., 1., 2.], 0.0);
    values(
        &e,
        "Y",
        (3, 3),
        &[7., 1. / 7., 4. / 7., 8., 6. / 7., 0.5, 10., 11. / 7., -0.5],
        1e-14,
    );
    small(&format!("{A}[L,U]=lu(A); err=norm(L*U-A,1);"));
    small(&format!("{A}[L,U,P]=lu(B'); err=norm(L*U-P*B',1);"));
    small(&format!(
        "{A}[L,U,P]=lu(B); err=norm(L*U-P*B,1); [r,c]=size(L); if r~=2||c~=2,err=1;end"
    ));
    let e = run("[L,U,P]=lu(zeros(0,3)); a=size(U,2);");
    assert_eq!(scalar(&e, "a"), 3.0);
}

#[test]
fn qr_signs_economy_and_pivoting() {
    let e = run("[Q,R]=qr([1 2;3 4]);");
    let s = 10f64.sqrt();
    values(&e, "Q", (2, 2), &[-1. / s, -3. / s, -3. / s, 1. / s], 1e-14);
    values(&e, "R", (2, 2), &[-s, 0., -14. / s, -2. / s], 1e-14);
    small(&format!(
        "{A}[Q,R]=qr(A); err=norm(Q*R-A,1)+norm(Q'*Q-eye(3),1);"
    ));
    small(&format!(
        "{A}[Q,R]=qr(B'); err=norm(Q*R-B',1)+norm(Q'*Q-eye(3),1);"
    ));
    small(&format!(
        "{A}[Q,R]=qr(B); err=norm(Q*R-B,1)+norm(Q'*Q-eye(2),1);"
    ));
    let e = run(&format!(
        "{A}[Q,R]=qr(B',0); a=size(Q,2); b=size(R,1); c=norm(Q*R-B',1);"
    ));
    assert_eq!((scalar(&e, "a"), scalar(&e, "b")), (2.0, 2.0));
    assert!(scalar(&e, "c") < 1e-13);
    small(&format!(
        "{A}[Q,R,E]=qr(A); err=norm(Q*R-A*E,1); d=abs(diag(R)); if d(1)<d(2)||d(2)<d(3),err=1;end"
    ));
    small(&format!(
        "{A}[Q,R,p]=qr(B',0); T=B'; err=norm(Q*R-T(:,p),1);"
    ));
    // A single output is the full-size packed factorization.
    let e = run(&format!("{A}R=qr(B'); [r,c]=size(R);"));
    assert_eq!((scalar(&e, "r"), scalar(&e, "c")), (3.0, 2.0));
}

#[test]
fn qr_single_output_is_packed_even_in_economy_form() {
    let s = 10f64.sqrt();
    for option in ["", ",0"] {
        let e = run(&format!("X=qr([1 2;3 4]{option});"));
        values(
            &e,
            "X",
            (2, 2),
            &[-s, 3. / (1. + s), -14. / s, -2. / s],
            1e-14,
        );
        let e = run(&format!("{A}X=qr(B'{option});"));
        values(
            &e,
            "X",
            (3, 2),
            &[
                -5f64.sqrt(),
                -0.236067977499790,
                0.,
                -5f64.sqrt(),
                -21f64.sqrt(),
                0.110439739956261,
            ],
            1e-14,
        );
        let e = run(&format!("X=qr(zeros(3,0){option});"));
        values(&e, "X", (3, 0), &[], 0.0);
    }
}

#[test]
fn lu_matrix_option_matches_default_for_all_output_counts() {
    for call in [
        "Y=lu(A,'matrix'); Y0=lu(A); err=norm(Y-Y0,1);",
        "[L,U]=lu(A,'matrix'); err=norm(L*U-A,1);",
        "[L,U,P]=lu(A,'matrix'); [L0,U0,P0]=lu(A); err=norm(L-L0,1)+norm(U-U0,1)+norm(P-P0,1);",
    ] {
        small(&format!("{A}{call}"));
    }
}

#[test]
fn qr_explicit_permutation_forms() {
    let e = run(&format!(
        "{A}[Q,R,p]=qr(A,'vector'); [Qm,Rm,E]=qr(A,'matrix');"
    ));
    values(&e, "p", (1, 3), &[3., 1., 2.], 0.0);
    values(&e, "E", (3, 3), &[0., 0., 1., 1., 0., 0., 0., 1., 0.], 0.0);
    small(&format!(
        "{A}[Q,R,p]=qr(A,'vector'); err=norm(Q*R-A(:,p),1)+norm(Q'*Q-eye(3),1);"
    ));
    small(&format!(
        "{A}[Q,R,E]=qr(A,'matrix'); err=norm(Q*R-A*E,1)+norm(Q'*Q-eye(3),1);"
    ));
    for option in ["vector", "matrix"] {
        let e = run(&format!("{A}[Q,R,E]=qr(B','{option}');"));
        assert_eq!((e.variables["Q"].rows(), e.variables["Q"].cols()), (3, 3));
        assert_eq!((e.variables["R"].rows(), e.variables["R"].cols()), (3, 2));
    }
    assert!(fail("[Q,R,E]=qr(ones(1,100000),'matrix');").contains("element limit"));
    let e = run("[Q,R,p]=qr(ones(1,100000),'vector'); n=numel(p);");
    assert_eq!(scalar(&e, "n"), 100000.0);
}

#[test]
fn chol_forms() {
    let e = run(
        "R=chol([4 2;2 3]); L=chol([4 2;2 3],'lower'); [Rp,p]=chol([1 2;2 1]); [~,q]=chol([4 2;2 3]);",
    );
    values(&e, "R", (2, 2), &[2., 0., 1., 2f64.sqrt()], 1e-14);
    values(&e, "L", (2, 2), &[2., 1., 0., 2f64.sqrt()], 1e-14);
    values(&e, "Rp", (1, 1), &[1.], 0.0);
    assert_eq!(scalar(&e, "p"), 2.0);
    assert_eq!(scalar(&e, "q"), 0.0);
    // only the upper triangle is read
    let e = run("R=chol([4 2;9 3]);");
    values(&e, "R", (2, 2), &[2., 0., 1., 2f64.sqrt()], 1e-14);
    assert!(fail("chol([1 2;2 1])").ends_with("Matrix must be positive definite."));
    small(
        "M=[8 1 6 3 5 7;3 5 7 9 1 2;4 9 2 6 8 1;1 2 3 4 5 6;9 8 7 6 5 4;2 7 1 8 3 9]; M=M*M'+6*eye(6); R=chol(M); err=norm(R'*R-M,1);",
    );
}

#[test]
fn chol_large_spd_upper_and_lower() {
    let e = run(
        "n=200; i=(1:n)'; j=1:n; B=sin(i*1.3+j*0.7)+0.5*cos(i.*j*0.017); A=B'*B+n*eye(n); \
         [R,pu]=chol(A); [L,pl]=chol(A,'lower'); \
         erru=norm(R'*R-A,'fro')/norm(A,'fro'); errl=norm(L*L'-A,'fro')/norm(A,'fro');",
    );
    assert_eq!(scalar(&e, "pu"), 0.0);
    assert_eq!(scalar(&e, "pl"), 0.0);
    assert!(
        scalar(&e, "erru") <= 1e-13,
        "upper rel err {}",
        scalar(&e, "erru")
    );
    assert!(
        scalar(&e, "errl") <= 1e-13,
        "lower rel err {}",
        scalar(&e, "errl")
    );
    let r = &e.variables["R"];
    let l = &e.variables["L"];
    assert_eq!((r.rows(), r.cols()), (200, 200));
    assert_eq!((l.rows(), l.cols()), (200, 200));
    let rd = r.data();
    let ld = l.data();
    for j in 0..200 {
        assert!(rd[j * 200 + j] > 0.0, "R diag {j} not positive");
        assert!(ld[j * 200 + j] > 0.0, "L diag {j} not positive");
        for i in (j + 1)..200 {
            assert_eq!(rd[j * 200 + i], 0.0, "R not upper at ({i},{j})");
            assert_eq!(ld[i * 200 + j], 0.0, "L not lower at ({j},{i})");
        }
    }
}

#[test]
fn chol_large_partial_factor_bitwise() {
    fn ref_chol(a: &Matrix, lower: bool) -> (Vec<f64>, usize, usize) {
        let n = a.rows();
        let src = if lower { a.transpose() } else { a.clone() };
        let s = src.data();
        let mut r = vec![0.0; n * n];
        let mut fail = 0usize;
        'cols: for j in 0..n {
            for i in 0..j {
                let dot: f64 = (0..i).map(|k| r[i * n + k] * r[j * n + k]).sum();
                r[j * n + i] = (s[j * n + i] - dot) / r[i * n + i];
            }
            let d = s[j * n + j] - (0..j).map(|k| r[j * n + k].powi(2)).sum::<f64>();
            if d.is_nan() || d <= 0.0 {
                fail = j + 1;
                break 'cols;
            }
            r[j * n + j] = d.sqrt();
        }
        let size = if fail > 0 { fail - 1 } else { n };
        let mut out = vec![0.0; size * size];
        for j in 0..size {
            for i in 0..=j {
                if lower {
                    out[i * size + j] = r[j * n + i];
                } else {
                    out[j * size + i] = r[j * n + i];
                }
            }
        }
        (out, size, fail)
    }

    let setup = "n=30; i=(1:n)'; j=1:n; B=sin(i*1.1+j*0.9); A=B'*B+n*eye(n); A(25,25)=-1;";
    let e = run(&format!("{setup} [R,pu]=chol(A); [L,pl]=chol(A,'lower');"));
    assert!(fail(&format!("{setup} chol(A);")).ends_with("Matrix must be positive definite."));
    let a = &e.variables["A"];
    for (name, p_name, lower) in [("R", "pu", false), ("L", "pl", true)] {
        let (want, size, want_p) = ref_chol(a, lower);
        assert_eq!(want_p, 25);
        assert_eq!(scalar(&e, p_name), 25.0);
        let got = &e.variables[name];
        assert_eq!((got.rows(), got.cols()), (size, size));
        for (idx, (g, w)) in got.data().iter().zip(&want).enumerate() {
            assert_eq!(
                g.to_bits(),
                w.to_bits(),
                "{name} mismatch at {idx}: {g} vs {w}"
            );
        }
    }
}

#[test]
fn chol_large_nonsymmetric_reads_only_triangle() {
    let e = run(
        "n=40; i=(1:n)'; j=1:n; B=sin(i*0.8+j*1.2); S=B'*B+n*eye(n); \
         Au=S+tril(ones(n),-1)*1e6; Au(30,5)=NaN; \
         Al=S+triu(ones(n),1)*1e6; Al(5,30)=NaN; \
         Ru1=chol(Au); Ru2=chol(triu(Au)+triu(Au,1)'); \
         Ll1=chol(Al,'lower'); Ll2=chol(tril(Al)+tril(Al,-1)','lower');",
    );
    for (a, b) in [("Ru1", "Ru2"), ("Ll1", "Ll2")] {
        let ma = &e.variables[a];
        let mb = &e.variables[b];
        assert_eq!((ma.rows(), ma.cols()), (mb.rows(), mb.cols()));
        for (idx, (x, y)) in ma.data().iter().zip(mb.data()).enumerate() {
            assert_eq!(x.to_bits(), y.to_bits(), "{a} vs {b} at {idx}: {x} vs {y}");
        }
    }
}

#[test]
fn svd_based_functions() {
    let e = run(&format!(
        "{A}P=pinv(B); Q=pinv([1 2;2 4]); Z=pinv(zeros(2,3)); T=pinv([1 2;2 4],10);"
    ));
    small(&format!(
        "{A}P=pinv(B); err=norm(B*P*B-B,1)+norm(P*B*P-P,1)+norm((B*P)'-B*P,1);"
    ));
    values(&e, "Q", (2, 2), &[0.04, 0.08, 0.08, 0.16], 1e-13);
    values(&e, "Z", (3, 2), &[0.; 6], 0.0);
    values(&e, "T", (2, 2), &[0.; 4], 0.0);
    // null/orth: signs are free, so test spans
    small(&format!(
        "{A}N=null(B); err=norm(B*N,1)+norm(N'*N-eye(1),1); if size(N,2)~=1,err=1;end"
    ));
    small(&format!(
        "{A}N=null([1 1 1]); err=norm([1 1 1]*N,1)+norm(N'*N-eye(2),1);"
    ));
    small(&format!(
        "{A}N=null([1 2;2 4]); err=norm(N-[-2;1]/sqrt(5),1); if err>1e-12,err=norm(N-[2;-1]/sqrt(5),1);end"
    ));
    small(&format!(
        "{A}O=orth([1 2;2 4]); err=norm(O*O'*[1;2]-[1;2],1)+norm(O'*O-1,1);"
    ));
    small(&format!(
        "{A}O=orth(B); err=norm(O'*O-eye(2),1)+norm(O*O'*B-B,1);"
    ));
    let e = run(&format!(
        "{A}a=size(null(A),2); b=size(orth(zeros(2,3)),2); c=size(null(zeros(2,3)),2); d=size(null([]),1);"
    ));
    assert_eq!(
        (
            scalar(&e, "a"),
            scalar(&e, "b"),
            scalar(&e, "c"),
            scalar(&e, "d")
        ),
        (0.0, 0.0, 3.0, 0.0)
    );
    close(&format!("{A}c=cond(A);"), "c", 88.44827973, 1e-8);
    close(&format!("{A}c=cond(A,1);"), "c", 133.0, 1e-12);
    close(&format!("{A}c=cond(A,Inf);"), "c", 158.3333333333333, 1e-12);
    close(&format!("{A}c=cond(B);"), "c", 2.647588, 1e-6);
    assert!(fail("cond([1 2 3;4 5 6],1)").contains("rectangular"));
    assert!(fail("pinv([1 NaN;2 4])").contains("must not contain NaN or Inf"));
}

#[test]
fn norms() {
    close("n=norm([3 4]);", "n", 5.0, 1e-15);
    close("n=norm([3 4]',1);", "n", 7.0, 1e-15);
    close("n=norm([3 4],Inf);", "n", 4.0, 0.0);
    close("n=norm([3 4],-Inf);", "n", 3.0, 0.0);
    close("n=norm([3 4],'inf');", "n", 4.0, 0.0);
    close("n=norm([3 4],3);", "n", 91f64.powf(1.0 / 3.0), 1e-14);
    // Reference behavior: any real p is sum(abs(v).^p)^(1/p); p = 0 gives Inf.
    close("n=norm([3 4],-1);", "n", 12.0 / 7.0, 1e-15);
    close("n=norm([3 4],-2);", "n", 2.4, 1e-15);
    assert_eq!(scalar(&run("n=norm([3 4],0);"), "n"), f64::INFINITY);
    close("n=norm([3 4],'fro');", "n", 5.0, 1e-15);
    close("n=norm([]);", "n", 0.0, 0.0);
    close(&format!("{A}n=norm(A,1);"), "n", 19.0, 0.0);
    close(&format!("{A}n=norm(A,Inf);"), "n", 25.0, 0.0);
    close(&format!("{A}n=norm(A,'fro');"), "n", 304f64.sqrt(), 1e-14);
    close(&format!("{A}n=norm(A);"), "n", 17.4125052, 1e-8);
    assert!(scalar(&run("n=norm([1 NaN;2 3]);"), "n").is_nan());
    assert_eq!(scalar(&run("n=norm([1 Inf;2 3]);"), "n"), f64::INFINITY);
    assert!(fail("norm(ones(2),3)").contains("The only matrix norms available"));
    assert!(fail("norm(1,2,3)").ends_with("Too many input arguments."));
    close("n=norm(true);", "n", 1.0, 0.0);
}

#[test]
fn matrix_functions() {
    // MATLAB documentation values for A = [1 2;3 4]
    let e = run("E=expm([1 2;3 4]); L=logm([1 2;3 4]); S=sqrtm([4 1;0 9]);");
    values(
        &e,
        "E",
        (2, 2),
        &[51.968956198705, 112.104847, 74.736564567003, 164.073803],
        1e-8,
    );
    values(&e, "S", (2, 2), &[2., 0., 0.2, 3.], 1e-14);
    let l = e.complex_variables["L"].clone();
    let want = [
        (-0.3504398139985536, 2.391117954451724),
        (1.3940268085570522, -1.6406432553136552),
        (0.9293512057047018, -1.0937621702091036),
        (1.0435869945584986, 0.7504746991380685),
    ];
    for (z, (re, im)) in l.data().iter().zip(want) {
        assert!(
            (z.re - re).abs() < 1e-12 && (z.im - im).abs() < 1e-12,
            "{z}"
        );
    }
    small("X=[0 1;-1 0]; err=norm(expm(X)-[cos(1) sin(1);-sin(1) cos(1)],1);");
    small("err=norm(expm(zeros(3))-eye(3),1);");
    small("M=[1 2 3;4 5 6;7 8 10]/10; err=norm(expm(M)*expm(-M)-eye(3),1);");
    small("M=[1 2 3;4 5 6;7 8 10]*3; err=norm(expm(M)*expm(-M)-eye(3),1)/norm(expm(M),1);");
    small("err=abs(expm(1)-exp(1))+norm(expm([])-[],1);");
    small("M=[2 1;1 2]; X=sqrtm(M); err=norm(X*X-M,1);");
    small("M=[4 1 0;1 5 2;0 2 6]; X=sqrtm(M); err=norm(X*X-M,1);");
    let e = run("X=sqrtm([1 2;3 4]);");
    let x = &e.complex_variables["X"];
    let (a, b, c, d) = (x.data()[0], x.data()[1], x.data()[2], x.data()[3]);
    for (got, want) in [
        (a * a + c * b, 1.0),
        (a * c + c * d, 2.0),
        (b * a + d * b, 3.0),
        (b * c + d * d, 4.0),
    ] {
        assert!(
            (got.re - want).abs() < 1e-13 && got.im.abs() < 1e-13,
            "{got}"
        );
    }
    small("M=[4 1 0;1 5 2;0 2 6]; err=norm(expm(logm(M))-M,1)/norm(M,1);");
    small("M=[1 2 3;0 4 5;0 0 6]; err=norm(expm(logm(M))-M,1)/norm(M,1);");
    small("err=norm(logm(eye(3)),1);");
    close("a=real(sqrtm(-4)); b=imag(sqrtm(-4));", "b", 2.0, 1e-14);
    close("b=imag(logm(-1));", "b", std::f64::consts::PI, 1e-14);
    assert!(fail("expm([1 2 3])").ends_with("Matrix must be square."));
    assert!(fail("logm(0)").contains("singular"));
}

#[test]
fn divide_functions_and_arity() {
    small(&format!(
        "{A}b=[1;2;3]; err=norm(mldivide(A,b)-A\\b,1)+norm(mrdivide(b',A)-b'/A,1);"
    ));
    small(&format!("{A}b=[1;2;3]; err=norm(A*mldivide(A,b)-b,1);"));
    close("x=mrdivide(4,2);", "x", 2.0, 0.0);
    assert!(fail("lu()").ends_with("Not enough input arguments."));
    assert!(fail("[a,b,c,d]=lu(1)").ends_with("Too many output arguments."));
    assert!(fail("lu('a')").contains("char"));
}

// NumPy lstsq / SciPy pivoted-QR reference generator is retained in
// docs/tasks/corpus-r4-f1b-rectangula-261635-notes.md (tool/ is read-only for this task).
#[test]
fn rectangular_divide_real_and_multiple_rhs() {
    let mut e = Engine::default();
    let out = e
        .execute(
            "A=[1 2;3 4;5 7]; B=[2 1;-1 3;4 2]; x=A\\B; y=mldivide(A,B); \
         z=B.'/A.'; w=mrdivide(B.',A.'); u=[1 0 2;0 3 1]\\[5;6];",
        )
        .unwrap();
    assert!(out.output.is_empty());
    for name in ["x", "y"] {
        values(&e, name, (2, 2), &[-61. / 14., 3.5, 4. / 7., 0.], 2e-13);
    }
    for name in ["z", "w"] {
        values(&e, name, (2, 2), &[-61. / 14., 4. / 7., 3.5, 0.], 2e-13);
    }
    values(&e, "u", (3, 1), &[0., 7. / 6., 2.5], 2e-14);
    // A single RHS and a badly conditioned full-rank system must use QR,
    // without squaring the condition number through normal equations.
    let e = run("x=[1 2;3 4;5 7]\\[2;-1;4]; y=[1 1;0 1e-10;0 0]\\[2;1e-10;0];");
    values(&e, "x", (2, 1), &[-61. / 14., 3.5], 2e-13);
    values(&e, "y", (2, 1), &[1., 1.], 2e-13);
}

#[test]
fn rectangular_divide_rank_basic_solution_and_warning_state() {
    let mut e = Engine::default();
    let out = e
        .execute(
            "A=[1 2 0;2 4 1;3 6 0;4 8 1]; b=[1;0;3;2]; x=A\\b; \
         normal=norm(A'*(A*x-b)); [msg,id]=lastwarn(); \
         ok=double(strcmp(msg,'Rank deficient, rank = 2, tol = 7.105427e-15.') && \
            strcmp(id,'MATLAB:rankDeficientMatrix'));",
        )
        .unwrap();
    assert_eq!(
        out.output,
        ["Warning: Rank deficient, rank = 2, tol = 7.105427e-15."]
    );
    values(&e, "x", (3, 1), &[0., 0.5, -2.], 2e-14);
    assert_eq!(e.variables["x"].data()[0], 0.);
    assert!(scalar(&e, "normal") < 1e-12);
    assert_eq!(scalar(&e, "ok"), 1.);
    let out = e.execute("multi=A\\[b 2*b];").unwrap();
    assert_eq!(out.output.len(), 1);
    values(&e, "multi", (3, 2), &[0., 0.5, -2., 0., 1., -4.], 2e-14);
    assert_eq!(e.variables["multi"].data()[3], 0.);
    e.execute("warning('off','MATLAB:rankDeficientMatrix');")
        .unwrap();
    assert!(e.execute("y=mldivide(A,b);").unwrap().output.is_empty());
    values(&e, "y", (3, 1), &[0., 0.5, -2.], 2e-14);
    e.execute("warning('on','MATLAB:rankDeficientMatrix');")
        .unwrap();
    let out = e.execute("z=zeros(4,3)\\ones(4,2);").unwrap();
    assert_eq!(
        out.output,
        ["Warning: Rank deficient, rank = 0, tol = 1.976263e-323."]
    );
    values(&e, "z", (3, 2), &[0.; 6], 0.);
    // Distinguish eps(R11) from eps*R11 and the complex 10x cutoff.
    let out = e.execute("v=[1.5 0;0 8e-16;0 0]\\[1.5;8e-16;0];").unwrap();
    assert!(out.output.is_empty());
    values(&e, "v", (2, 1), &[1., 1.], 1e-14);
}

#[test]
fn rectangular_divide_complex_and_right_transpose() {
    let mut e = Engine::default();
    let out = e
        .execute(
            "A=[1+1i 2;0 1-1i;2 -1i]; B=[1+2i 2;3 1i;-1i 4-1i]; \
         x=A\\B; y=mldivide(A,B); z=B.'/A.'; w=mrdivide(B.',A.'); \
         err=norm(A'*(A*x-B)); same=norm(y-x)+norm(z-x.')+norm(w-x.'); \
         mixed=[1 2;3 4;5 7]\\[2i;-1i;4i]; \
         realrhs=A\\[1;3;0]; \
         basic=[1 0 2i;0 3 1]\\[5i;6];",
        )
        .unwrap();
    assert!(out.output.is_empty());
    let want = [
        (-19. / 22., 3. / 22.),
        (13. / 11., 16. / 11.),
        (21. / 11., -1.),
        (-6. / 11., -1. / 11.),
    ];
    let x = &e.complex_variables["x"];
    assert_eq!((x.rows(), x.cols()), (2, 2));
    for (got, (re, im)) in x.data().iter().zip(want) {
        assert!(
            (got.re - re).abs() < 2e-13 && (got.im - im).abs() < 2e-13,
            "{got}"
        );
    }
    assert!(scalar(&e, "err") < 1e-12);
    assert!(scalar(&e, "same") < 1e-12);
    // This particular basic solution is real, so it narrows to a real matrix.
    assert!(!e.complex_variables.contains_key("basic"));
    values(&e, "basic", (3, 1), &[0., 7. / 6., 2.5], 1e-14);
    let mixed = &e.complex_variables["mixed"];
    assert!((mixed.data()[0].im + 61. / 14.).abs() < 2e-13);
    assert!((mixed.data()[1].im - 3.5).abs() < 2e-13);
    let realrhs = &e.complex_variables["realrhs"];
    for (got, (re, im)) in realrhs
        .data()
        .iter()
        .zip([(-15. / 22., 7. / 22.), (12. / 11., 8. / 11.)])
    {
        assert!(
            (got.re - re).abs() < 2e-13 && (got.im - im).abs() < 2e-13,
            "{got}"
        );
    }
    // The fixture's complex cutoff is 10*max(m,n)*eps*abs(R11).
    let out = e
        .execute("v=[1.5i 0;0 8e-16i;0 0]\\[1.5i;8e-16i;0];")
        .unwrap();
    assert_eq!(
        out.output,
        ["Warning: Rank deficient, rank = 1, tol =  9.992007e-15."]
    );
    values(&e, "v", (2, 1), &[1., 0.], 1e-14);
    let out = e.execute("x=[1 1i;2 2i;3 3i]\\[1;2;3];").unwrap();
    assert_eq!(
        out.output,
        ["Warning: Rank deficient, rank = 1, tol =  2.492445e-14."]
    );
    values(&e, "x", (2, 1), &[1., 0.], 1e-14);
    e.execute("warning('off','MATLAB:rankDeficientMatrix');")
        .unwrap();
    assert!(
        e.execute("x=[1 1i;2 2i;3 3i]\\[1;2;3];")
            .unwrap()
            .output
            .is_empty()
    );
}

#[test]
fn rectangular_divide_empty_and_row_mismatch() {
    let e = run("a=zeros(0,3)\\zeros(0,2); b=zeros(3,0)\\ones(3,2); \
         c=ones(3,2)\\zeros(3,0); d=zeros(2,0)/zeros(3,0); \
         z=complex(zeros(0,3))\\zeros(0,2); w=complex(zeros(3,0))\\ones(3,2);");
    for name in ["a", "z"] {
        values(&e, name, (3, 2), &[0.; 6], 0.);
    }
    for name in ["b", "w"] {
        values(&e, name, (0, 2), &[], 0.);
    }
    values(&e, "c", (2, 0), &[], 0.);
    values(&e, "d", (2, 3), &[0.; 6], 0.);
    for code in [
        "x=ones(3,2)\\ones(2,1);",
        "x=mldivide(ones(3,2),ones(2,1));",
        "x=complex(ones(3,2))\\ones(2,1);",
        "x=zeros(0,3)\\ones(1,2);",
        "x=ones(2,4)/ones(2,3);",
    ] {
        assert!(fail(code).contains("row dimensions must agree"), "{code}");
    }
    for (code, message) in [
        ("x=zeros(1,9000)\\zeros(1,9000);", "element limit"),
        (
            "x=complex(zeros(1,9000))\\zeros(1,9000);",
            "128 MiB payload limit",
        ),
    ] {
        let error = fail(code);
        assert!(error.contains(message), "{code}: {error}");
    }
}

#[test]
fn rectangular_divide_sparse_dense_fallback_and_cap() {
    let mut e = Engine::default();
    let out = e
        .execute(
            "A=[1 2;3 4;5 7]; b=[2;-1;4]; x=sparse(A)\\b; \
         y=full(sparse(A)\\sparse(b)); z=b.'/sparse(A.'); \
         mixed=sparse(A)\\(1i*b); under=sparse([1 0 2;0 3 1])\\[5;6];",
        )
        .unwrap();
    assert!(out.output.is_empty());
    for name in ["x", "y"] {
        values(&e, name, (2, 1), &[-61. / 14., 3.5], 2e-13);
    }
    values(&e, "z", (1, 2), &[-61. / 14., 3.5], 2e-13);
    values(&e, "under", (3, 1), &[0., 7. / 6., 2.5], 1e-14);
    assert!((e.complex_variables["mixed"].data()[1].im - 3.5).abs() < 2e-13);
    e.set_sparse_full_limit(5);
    let error = e.execute("x=sparse(A)\\b;").unwrap_err();
    assert!(
        error.contains("more than 5 elements cannot be converted to full"),
        "{error}"
    );
}

#[test]
fn rectangular_divide_nonfinite_warning_policy() {
    let warning = "Warning: Matrix is singular, close to singular or badly scaled. Results may be inaccurate. RCOND = NaN.";
    for code in [
        "x=[NaN 1;1 2;2 3]\\[1;2;3];",
        "x=[Inf 1;1 2;2 3]\\[1;2;3];",
        "x=complex([NaN 1;1 2;2 3])\\[1;2;3];",
    ] {
        let mut e = Engine::default();
        assert_eq!(e.execute(code).unwrap().output, [warning]);
        e.execute("warning('off','MATLAB:illConditionedMatrix');")
            .unwrap();
        assert!(e.execute(code).unwrap().output.is_empty());
    }
    let mut e = Engine::default();
    assert!(
        e.execute("x=[1 2;3 4;5 7]\\[NaN;1;2];")
            .unwrap()
            .output
            .is_empty()
    );
    assert!(e.variables["x"].data().iter().all(|v| v.is_nan()));
}

#[test]
fn output_sizes_are_checked_before_allocation() {
    // Full Q (m-by-m), P (m-by-m) and E (n-by-n) of a long vector exceed the element limit.
    for src in [
        "[Q,R]=qr(ones(100000,1));",
        "[L,U,P]=lu(ones(100000,1));",
        "[Q,R,E]=qr(ones(1,100000));",
    ] {
        assert!(fail(src).contains("element limit"), "{src}");
    }
    // Wide null/orth pad to n-by-n: rejected before the padded copy exists.
    assert!(fail("N=null(ones(1,100000));").contains("limit"));
    assert!(fail("O=orth(ones(1,100000));").contains("limit"));
    // The same inputs work where the outputs stay small.
    let e = run(
        "R=qr(ones(100000,1)); [Q,R2]=qr(ones(100000,1),0); [L,U,p]=lu(ones(100000,1),'vector'); a=size(Q,2); b=numel(p);",
    );
    assert_eq!((scalar(&e, "a"), scalar(&e, "b")), (1.0, 100000.0));
    assert!((scalar(&e, "R2") + 100000f64.sqrt()).abs() < 1e-9);
}

#[test]
fn sqrtm_of_singular_triangular_matrices() {
    let e = run("X=sqrtm(zeros(2)); Y=sqrtm([0 1;0 0]); Z=sqrtm([4 0 0;0 0 0;0 0 9]);");
    values(&e, "X", (2, 2), &[0.; 4], 0.0);
    let y: &Matrix = &e.variables["Y"];
    assert_eq!(y.data(), &[0.0, 0.0, f64::INFINITY, 0.0]);
    values(&e, "Z", (3, 3), &[2., 0., 0., 0., 0., 0., 0., 0., 3.], 0.0);
    let e = run("W=sqrtm([0 0 1;0 0 0;0 0 0]);");
    let w: &Matrix = &e.variables["W"];
    for j in 0..3 {
        for i in 0..3 {
            if i < j {
                assert!(w.get(i, j).is_nan(), "W({i},{j}) = {}", w.get(i, j));
            } else {
                assert_eq!(w.get(i, j), 0.0);
            }
        }
    }
}

#[test]
fn qr_reflector_does_not_overflow_or_underflow() {
    let e = run("[Q,R]=qr([1e308;1e307]); [Q2,R2]=qr([1e-310;1e-310]);");
    for name in ["Q", "R", "Q2", "R2"] {
        let m: &Matrix = &e.variables[name];
        assert!(
            m.data().iter().all(|v| v.is_finite()),
            "{name}: {:?}",
            m.data()
        );
    }
    let r = scalar_at(&e, "R", 0);
    assert!((r + 1e308f64.hypot(1e307)).abs() <= 1e-15 * r.abs(), "{r}");
    let r2 = scalar_at(&e, "R2", 0);
    assert!(
        (r2 + 2f64.sqrt() * 1e-310).abs() <= 1e-12 * r2.abs(),
        "{r2}"
    );
    small("A=[1e308;1e307]; [Q,R]=qr(A); err=norm(Q*R-A,1)/norm(A,1)+norm(Q'*Q-eye(2),1);");
    small("A=[1e-310;1e-310]; [Q,R]=qr(A); err=norm(Q*R-A,1)/norm(A,1)+norm(Q'*Q-eye(2),1);");
    small("A=[1e308;1e307]; [Q,R,E]=qr(A); err=norm(Q*R-A,1)/norm(A,1)+norm(Q'*Q-eye(2),1);");
}

#[test]
fn infinity_norms_keep_nan() {
    for src in [
        "n=norm([NaN 1],Inf);",
        "n=norm([1 NaN],Inf);",
        "n=norm([NaN 1],-Inf);",
        "n=norm([NaN;1],'inf');",
    ] {
        assert!(scalar(&run(src), "n").is_nan(), "{src}");
    }
}

fn scalar_at(e: &Engine, name: &str, i: usize) -> f64 {
    e.variables[name].data()[i]
}

#[test]
fn large_inputs_are_not_double_charged() {
    let e = run("A=zeros(3000); n=norm(A,1);");
    assert_eq!(scalar(&e, "n"), 0.0);
    assert!(fail("[Q,R]=qr(ones(100000,1));").contains("element limit"));
}

#[test]
fn reference_reviewer_cases() {
    let cases: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("linalg2-expected-rev3.json")).unwrap();
    assert_eq!(cases.len(), 85);
    for case in cases {
        let source = case["source"].as_str().unwrap();
        let mut e = run(A);
        let result = e.execute(&format!("{source};"));
        let mut actual = serde_json::json!({"source": source, "values": {}});
        if let Err(error) = &result {
            actual["error"] = error.clone().into();
        } else {
            for name in ["X", "L", "U", "P", "Q", "R", "E", "p"] {
                if let Some(m) = e.variables.get(name) {
                    actual["values"][name] = serde_json::json!({
                        "rows": m.rows(), "cols": m.cols(),
                        "data": m.data().iter().map(f64::to_string).collect::<Vec<_>>()
                    });
                } else if let Some(m) = e.complex_variables.get(name) {
                    actual["values"][name] = serde_json::json!({
                        "rows": m.rows(), "cols": m.cols(),
                        "data": m.data().iter().map(|v| v.re.to_string()).collect::<Vec<_>>(),
                        "imag": m.data().iter().map(|v| v.im.to_string()).collect::<Vec<_>>()
                    });
                }
            }
        }
        println!("LA2_ORACLE {actual}");
        // Keep documented differences visible without pinning those limitations in tests.
        if !case["identical_values"].as_bool().unwrap() {
            continue;
        }
        if let Some(error) = case["error"].as_str() {
            assert!(result.unwrap_err().ends_with(error), "{source}");
            continue;
        }
        result.unwrap_or_else(|err| panic!("{source}: {err}"));
        for (name, expected) in case["values"].as_object().unwrap() {
            let m = &e.variables[name];
            assert_eq!(
                m.rows(),
                expected["rows"].as_u64().unwrap() as usize,
                "{source}"
            );
            assert_eq!(
                m.cols(),
                expected["cols"].as_u64().unwrap() as usize,
                "{source}"
            );
            let data = expected["data"].as_array().unwrap();
            assert_eq!(m.len(), data.len());
            // LAPACK leaves basis signs/rotations free. Compare the projectors,
            // even for a basis that happened to match the recorded run exactly.
            if source.contains("=null(") || source.contains("=orth(") {
                let want: Vec<f64> = data
                    .iter()
                    .map(|v| v.as_str().unwrap().parse().unwrap())
                    .collect();
                for j in 0..m.rows() {
                    for i in 0..m.rows() {
                        let got: f64 = (0..m.cols()).map(|k| m.get(i, k) * m.get(j, k)).sum();
                        let want: f64 = (0..m.cols())
                            .map(|k| want[k * m.rows() + i] * want[k * m.rows() + j])
                            .sum();
                        assert!((got - want).abs() < 1e-12, "{source}: basis projector");
                    }
                }
                continue;
            }
            for (&got, want) in m.data().iter().zip(data) {
                let want: f64 = want.as_str().unwrap().parse().unwrap();
                assert!(
                    got == want
                        || (got.is_nan() && want.is_nan())
                        || (got.is_finite()
                            && want.is_finite()
                            && (got - want).abs() <= 1e-12 * want.abs().max(1.0)),
                    "{source}, {name}: {got} vs {want}"
                );
            }
        }
    }
}

#[test]
#[ignore = "release measurement; run explicitly with LA2_BENCH_WORKERS=1 and 4"]
fn benchmark_round3_paths() {
    let workers = std::env::var("LA2_BENCH_WORKERS")
        .unwrap_or_else(|_| "1".into())
        .parse::<usize>()
        .unwrap();
    matrust::initialize_worker_pool(workers).unwrap();
    for (name, rows, cols, repetitions, setup, operation) in [
        ("packed QR small", 2, 2, 1000, "A=[1 2;3 4];", "X=qr(A,0);"),
        ("packed QR tall", 256, 64, 40, "", "X=qr(A,0);"),
        ("sqrtm diagonal", 64, 64, 200, "A=4*eye(64);", "X=sqrtm(A);"),
        (
            "sqrtm triangular",
            64,
            64,
            100,
            "A=4*eye(64)+diag(ones(63,1),1);",
            "X=sqrtm(A);",
        ),
    ] {
        let mut engine = Engine::default();
        if setup.is_empty() {
            let data = (0..rows * cols)
                .map(|i| ((i * 17 + 3) as f64).sin())
                .collect();
            engine.variables.insert(
                "A".into(),
                Matrix::from_column_vec(rows, cols, data).unwrap(),
            );
        } else {
            engine.execute(setup).unwrap();
        }
        for _ in 0..3 {
            engine.execute(operation).unwrap();
        }
        let start = std::time::Instant::now();
        for _ in 0..repetitions {
            engine.execute(operation).unwrap();
            std::hint::black_box(&engine.variables["X"]);
        }
        println!(
            "LA2_BENCH workers={workers} path={name:?} size={rows}x{cols} repetitions={repetitions} us_per_call={:.3}",
            start.elapsed().as_secs_f64() * 1e6 / repetitions as f64
        );
    }
}

#[test]
fn review_d1112_rank_and_pinv_keep_realmax() {
    // MathWorks eps: the gap from |x| to the next larger double. At realmax
    // that next value is Inf, so eps(realmax) is the gap below, 2^971.
    // NumPy: np.spacing(np.finfo(float).max) == 2**971 == 1.99584030953472e+292.
    // Octave 10.3: rank(realmax) is 1 and pinv(realmax) is 1/realmax.
    let e = run(
        "r=rank(realmax); p=pinv(realmax); rn=rank(-realmax); pn=pinv(-realmax); \
         rc=rank(realmax+0i); pc=pinv(realmax+0i); q=lsqminnorm(realmax,1);",
    );
    let reciprocal = 1.0 / f64::MAX;
    assert_eq!(scalar(&e, "r"), 1.0, "rank(realmax)");
    assert_eq!(scalar(&e, "p"), reciprocal, "pinv(realmax)");
    assert_eq!(scalar(&e, "rn"), 1.0, "rank(-realmax)");
    assert_eq!(scalar(&e, "pn"), -reciprocal, "pinv(-realmax)");
    assert_eq!(scalar(&e, "rc"), 1.0, "rank(complex realmax)");
    assert_eq!(scalar(&e, "pc"), reciprocal, "pinv(complex realmax)");
    assert_eq!(scalar(&e, "q"), reciprocal, "lsqminnorm(realmax, 1)");
}

// ---- decomposition(A, 'banded') -------------------------------------------
// Expected solutions: LAPACK band LU with partial pivoting (dgbsv through
// scipy.linalg.solve_banded), cross-checked against dgesv, from
// tool/refs/linalg/decomposition_banded.py. The tridiagonal system has a zero
// leading pivot, so a solve without the row exchange cannot return it.
const TRI: &str = "A=[0 2 0;1 3 -1;0 4 2]; b=[-2;-4;2]; ";

#[test]
fn decomposition_banded_direct_solve_needs_the_row_exchange() {
    let e = run(&format!("{TRI}x=decomposition(A,'banded')\\b;"));
    values(&e, "x", (3, 1), &[2., -1., 3.], 1e-12);
}

#[test]
fn decomposition_banded_keeps_its_matrix_after_the_caller_changes_it() {
    // A0 is the saved original. After D is built the caller's A is changed (two
    // entries, later the whole variable) and D is copied and cleared: every
    // solve must still satisfy A0*x = b.
    let e = run(&format!(
        "{TRI}A0=A; D=decomposition(A,'banded'); A(1,1)=5; A(3,2)=-7; b2=[1;2;3]; \
         x1=D\\b; x2=D\\b2; r1=norm(A0*x1-b); r2=norm(A0*x2-b2); \
         y1=A\\b; moved=norm(y1-x1); other=norm(A*x1-b); \
         A=eye(2); E=D; x3=E\\b2; clear D; x4=E\\b;"
    ));
    values(&e, "x1", (3, 1), &[2., -1., 3.], 1e-12);
    values(&e, "x2", (3, 1), &[1., 0.5, 0.5], 1e-12);
    assert!(scalar(&e, "r1") < 1e-12, "residual of the first solve");
    assert!(scalar(&e, "r2") < 1e-12, "residual of the second solve");
    // The changed A has another solution and x1 does not solve it, so an
    // object that followed the caller's variable fails here.
    assert!(
        scalar(&e, "moved") > 1.0,
        "the changed A solves differently"
    );
    assert!(
        scalar(&e, "other") > 1.0,
        "x1 is not a solution of the changed A"
    );
    values(&e, "x3", (3, 1), &[1., 0.5, 0.5], 1e-12);
    values(&e, "x4", (3, 1), &[2., -1., 3.], 1e-12);
    // The object holds the matrix by sharing its storage, not by copying it.
    let matrust::Array::Struct(object) = e.array("E").unwrap() else {
        panic!("a decomposition is a tagged scalar struct");
    };
    let slot = object.field_index("MatRustDecompositionMatrix").unwrap();
    let matrust::Array::Numeric(stored) = object.get(slot, 0).unwrap().as_ref() else {
        panic!("the stored matrix is a real double matrix");
    };
    assert!(std::ptr::eq(
        stored.data().as_ptr(),
        e.variables["A0"].data().as_ptr()
    ));
}

#[test]
fn decomposition_banded_solves_a_block_matrix_with_couplings() {
    // MM = [K C; G M] from 3-by-3 blocks with nonzero off-diagonal blocks C and
    // G (bandwidth (4, 5)) and two right-hand sides, in the source form of the
    // direct call and through mldivide.
    let e = run(
        "K=[4 -1 0;-1 4 -1;0 -1 4]; M=[0 2 1;3 0 -2;1 1 5]; C=[1 0 2;0 -3 0;2 0 1]; \
         G=[0 1 0;-2 0 1;0 0.5 0]; MM=[K C;G M]; bb=[1 0;2 -1;3 0;4 2;5 0;6 -3]; \
         X=decomposition(MM,'banded')\\bb; err=norm(MM*X-bb); \
         Y=mldivide(decomposition(MM,'banded'),bb); same=double(isequal(X,Y));",
    );
    values(
        &e,
        "X",
        (6, 2),
        &[
            -0.13022372308991131,
            1.3056141831996624,
            0.01519628535246949,
            1.887716336006754,
            1.1124947235120306,
            0.46939636977627686,
            0.6863655550865345,
            0.8138455044322499,
            0.5487547488391727,
            -0.27691008864499794,
            1.0067539046010976,
            -0.8273533136344451,
        ],
        1e-12,
    );
    assert!(scalar(&e, "err") < 1e-12, "block residual");
    assert_eq!(scalar(&e, "same"), 1.0, "mldivide(D, B) is D\\B");
}

#[test]
fn decomposition_is_an_object_with_its_declared_type() {
    let mut e = Engine::default();
    let shown = e
        .execute(&format!("{TRI}D=decomposition(A,'Banded')"))
        .unwrap()
        .output
        .join("\n");
    assert!(shown.contains("decomposition with properties:"), "{shown}");
    assert!(shown.contains("Type: 'banded'"), "{shown}");
    assert!(shown.contains("MatrixSize: [3 3]"), "{shown}");
    assert!(!shown.contains("MatRust"), "{shown}");
    e.execute(
        "S=decomposition(A,\"banded\"); n=D.MatrixSize; xs=S\\b; \
         is=double([strcmp(class(D),'decomposition') strcmp(D.Type,'banded') \
         strcmp(S.Type,'banded') isa(D,'decomposition') isobject(D)]); \
         isnot=double([isnumeric(D) isstruct(D) isa(D,'double') isequal(D,A) \
         isfield(D,'Type') any(strncmp(fieldnames(D),'MatRust',7))]); \
         one=decomposition(4,'banded')\\[8 12]; none=size(decomposition([],'banded')\\zeros(0,2));",
    )
    .unwrap();
    values(&e, "n", (1, 2), &[3., 3.], 0.);
    values(&e, "xs", (3, 1), &[2., -1., 3.], 1e-12);
    values(&e, "is", (1, 5), &[1.; 5], 0.);
    values(&e, "isnot", (1, 6), &[0.; 6], 0.);
    values(&e, "one", (1, 2), &[2., 3.], 1e-15);
    values(&e, "none", (1, 2), &[0., 2.], 0.);
}

#[test]
fn decomposition_rejects_unknown_and_unimplemented_types() {
    let message = fail(&format!("{TRI}D=decomposition(A,'bandit');"));
    assert!(message.contains("unknown type 'bandit'"), "{message}");
    // The other types of the reference are refused by name: none of them is
    // solved as if it were 'banded'.
    for kind in [
        "auto",
        "qr",
        "cod",
        "lu",
        "ldl",
        "chol",
        "triangular",
        "permutedTriangular",
        "hessenberg",
        "diagonal",
    ] {
        let message = fail(&format!("{TRI}x=decomposition(A,'{kind}')\\b;"));
        assert!(
            message.contains(&format!("the '{kind}' type is not supported yet")),
            "{kind}: {message}"
        );
    }
    for (src, want) in [
        (
            "D=decomposition(A);",
            "automatic type selection is not supported yet",
        ),
        (
            "D=decomposition(A,'banded','CheckCondition',false);",
            "options after the type are not supported yet",
        ),
        (
            "D=decomposition(A,1);",
            "the type must be a character vector or string scalar",
        ),
        (
            "D=decomposition([1 2 3;4 5 6],'banded');",
            "needs a square matrix, not 2-by-3",
        ),
        (
            "D=decomposition([1 2;3 4i],'banded');",
            "complex matrices are not supported yet",
        ),
        (
            "D=decomposition(sparse(A),'banded');",
            "sparse matrices are not supported yet",
        ),
        (
            "D=decomposition(single(A),'banded');",
            "single and integer matrices are not supported yet",
        ),
        (
            "D=decomposition(true(2),'banded');",
            "the matrix must be a real double 2-D matrix",
        ),
        (
            "[D,E]=decomposition(A,'banded');",
            "Too many output arguments.",
        ),
    ] {
        let message = fail(&format!("{TRI}{src}"));
        assert!(message.contains(want), "{src}: {message}");
    }
}

#[test]
fn decomposition_rejects_a_wrong_right_hand_side_and_other_operations() {
    const ONLY: &str = "only D\\B is supported for a decomposition object";
    const TRANSPOSE: &str = "transposing a decomposition object is not supported yet";
    const PRIVATE: &str =
        "No public property MatRustDecompositionMatrix exists for class decomposition.";
    for (src, want) in [
        // B needs one row per row of the stored matrix: no scalar expansion.
        (
            "x=D\\[1;2];",
            "size(B, 1) is 2 but the stored matrix is 3-by-3",
        ),
        ("x=D\\[1;2;3;4];", "size(B, 1) is 4"),
        ("x=D\\[1 2 3];", "size(B, 1) is 1"),
        ("x=D\\2;", "size(B, 1) is 1"),
        ("x=mldivide(D,[1;2]);", "size(B, 1) is 2"),
        (
            "x=decomposition(4,'banded')\\[8;12];",
            "size(B, 1) is 2 but the stored matrix is 1-by-1",
        ),
        (
            "x=D\\[1i;2;3];",
            "complex right-hand sides are not supported yet",
        ),
        (
            "x=D\\{1;2;3};",
            "the right-hand side must be a real double 2-D matrix",
        ),
        ("x=[1 2 3]/D;", "B/D is not supported yet"),
        ("x=mrdivide([1 2 3],D);", "B/D is not supported yet"),
        ("x=D*2;", ONLY),
        ("x=2*D;", ONLY),
        ("x=D+1;", ONLY),
        ("x=D\\D;", ONLY),
        // A transposed object would have to solve with A'; returning D
        // unchanged would silently solve with A.
        ("x=D'\\b;", TRANSPOSE),
        ("x=D.'\\b;", TRANSPOSE),
        (
            "x=transpose(D)\\b;",
            "Undefined function 'transpose' for input arguments of type 'decomposition'.",
        ),
        (
            "x=ctranspose(D)\\b;",
            "Undefined function 'ctranspose' for input arguments of type 'decomposition'.",
        ),
        (
            "D.Type='lu';",
            "You cannot set the read-only property 'Type' of decomposition.",
        ),
        ("x=D.MatRustDecompositionMatrix;", PRIVATE),
        ("x=getfield(D,'MatRustDecompositionMatrix');", PRIVATE),
    ] {
        let message = fail(&format!("{TRI}D=decomposition(A,'banded'); {src}"));
        assert!(message.contains(want), "{src}: {message}");
    }
}

#[test]
fn decomposition_banded_keeps_the_square_solve_singular_policy() {
    // The numeric solve keeps its warning and its values; the object gives the
    // same warning and bit-identical values from the stored matrix.
    for (a, warning) in [
        (
            "[1 2;2 4]",
            "Warning: Matrix is singular to working precision.",
        ),
        (
            "zeros(3)",
            "Warning: Matrix is singular to working precision.",
        ),
        (
            "[1 1;1 1+2*eps]",
            "Warning: Matrix is close to singular or badly scaled. Results may be inaccurate. RCOND = 1.110223e-16.",
        ),
        ("[0 2 0;1 3 -1;0 4 2]", ""),
    ] {
        let mut e = Engine::default();
        let mut output = |src: &str| e.execute(src).unwrap().output.join("\n");
        let numeric = output(&format!("A={a}; b=(1:size(A,1))'; x=A\\b;"));
        let object = output("D=decomposition(A,'banded'); A=A+1; y=D\\b;");
        assert_eq!(numeric.trim(), warning, "{a}: numeric solve");
        assert_eq!(object.trim(), warning, "{a}: stored solve");
        let bits = |name: &str| -> Vec<u64> {
            e.variables[name]
                .data()
                .iter()
                .map(|v| v.to_bits())
                .collect()
        };
        assert_eq!(bits("x"), bits("y"), "{a}");
    }
}

#[test]
fn chol_factors_above_the_general_dense_work_limit() {
    // 1700^3 is over the general 1600-square limit; chol's blocked path allows it.
    let mut e = Engine::default();
    e.execute("A = 4*eye(1700); A(2,1) = 1; A(1,2) = 1; [R,p] = chol(A);")
        .unwrap();
    assert_eq!(e.variables["p"].data(), &[0.0]);
    let r = e.variables["R"].data();
    assert_eq!(r.len(), 1700 * 1700);
    assert_eq!(r[0], 2.0);
    assert_eq!(r[1700], 0.5);
    let err = e
        .execute("B = eye(4200); chol(B);")
        .unwrap_err()
        .to_string();
    assert!(err.contains("dense work limit"), "{err}");
}

#[test]
fn chol_parallel_400_matches_seq_and_reconstructs() {
    let setup = "rng(42); B = randn(400); A = B'*B + 400*eye(400);";
    let mut base = Engine::default();
    base.execute(setup).unwrap();
    let a = base.variables["A"].clone();

    let run_in_pool = |threads: usize| -> (Matrix, Matrix, f64, f64) {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        pool.install(|| {
            assert_eq!(rayon::current_num_threads(), threads);
            let mut e = Engine::default();
            e.variables.insert("A".into(), a.clone());
            e.execute(
                "[R, pu] = chol(A); [L, pl] = chol(A, 'lower'); \
                 erru = norm(R'*R - A, 'fro') / norm(A, 'fro'); \
                 errl = norm(L*L' - A, 'fro') / norm(A, 'fro');",
            )
            .unwrap();
            assert_eq!(scalar(&e, "pu"), 0.0);
            assert_eq!(scalar(&e, "pl"), 0.0);
            (
                e.variables["R"].clone(),
                e.variables["L"].clone(),
                scalar(&e, "erru"),
                scalar(&e, "errl"),
            )
        })
    };

    let (r_seq, l_seq, erru_seq, errl_seq) = run_in_pool(1);
    let (r_par, l_par, erru_par, errl_par) = run_in_pool(4);

    assert!(erru_seq <= 1e-10, "seq upper recon err {erru_seq:.3e}");
    assert!(errl_seq <= 1e-10, "seq lower recon err {errl_seq:.3e}");
    assert!(erru_par <= 1e-10, "par upper recon err {erru_par:.3e}");
    assert!(errl_par <= 1e-10, "par lower recon err {errl_par:.3e}");

    let rel_fro = |x: &Matrix, y: &Matrix| -> f64 {
        let diff_sq: f64 = x
            .data()
            .iter()
            .zip(y.data())
            .map(|(a, b)| (a - b).powi(2))
            .sum();
        let ref_sq: f64 = y.data().iter().map(|v| v * v).sum();
        diff_sq.sqrt() / ref_sq.sqrt()
    };
    let rel_r = rel_fro(&r_par, &r_seq);
    let rel_l = rel_fro(&l_par, &l_seq);
    assert!(rel_r <= 1e-12, "par vs seq R rel diff {rel_r:.3e}");
    assert!(rel_l <= 1e-12, "par vs seq L rel diff {rel_l:.3e}");

    let n = 400usize;
    let rd = r_par.data();
    let ld = l_par.data();
    for j in 0..n {
        assert!(rd[j * n + j] > 0.0, "R diag {j} not positive");
        assert!(ld[j * n + j] > 0.0, "L diag {j} not positive");
        for i in (j + 1)..n {
            assert_eq!(rd[j * n + i], 0.0, "R not upper at ({i},{j})");
            assert_eq!(ld[i * n + j], 0.0, "L not lower at ({j},{i})");
        }
    }
}

#[test]
fn chol_parallel_300_non_spd_errors() {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(4)
        .build()
        .unwrap();
    pool.install(|| {
        let setup = "A = eye(300); A(200, 200) = -1;";
        let mut e = Engine::default();
        let err = e.execute(&format!("{setup} chol(A);")).unwrap_err();
        assert!(
            err.ends_with("Matrix must be positive definite."),
            "unexpected error: {err}"
        );
        e.execute(&format!("{setup} [R, p] = chol(A);")).unwrap();
        assert_eq!(scalar(&e, "p"), 200.0);
    });
}

/// Runs `src` with `A` preset inside a pool of `threads` workers: 1 worker takes the single
/// sequential faer call, more take the blocked task-parallel factorization (n >= 256).
fn chol_in_pool(a: &Matrix, threads: usize, src: &str) -> Result<Engine, String> {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .unwrap();
    pool.install(|| {
        assert_eq!(rayon::current_num_threads(), threads);
        let mut e = Engine::default();
        e.variables.insert("A".into(), a.clone());
        e.execute(src).map_err(|err| err.to_string())?;
        Ok(e)
    })
}

/// Blocked parallel chol against the sequential factor, element by element, for one order.
/// Bound per element: 4*n*eps*norm(A,1). Higham, Accuracy and Stability, 2nd ed., Theorem 10.3:
/// |A - R'*R| <= gamma_(n+1)*|R'|*|R|, whose elements stay near sqrt(a_ii*a_jj) <= norm(A,1);
/// forming R'*R in the check adds gamma_n of the same.
fn chol_blocked_matches_sequential(n: usize) {
    let base = run(&format!(
        "n={n}; i=(1:n)'; j=1:n; B=sin(i*1.3+j*0.7)+0.5*cos(i.*j*0.017); A=B'*B+n*eye(n);"
    ));
    let a = base.variables["A"].clone();
    let norm1 = (0..n)
        .map(|j| {
            a.data()[j * n..(j + 1) * n]
                .iter()
                .map(|v| v.abs())
                .sum::<f64>()
        })
        .fold(0.0, f64::max);
    let bound = 4.0 * n as f64 * f64::EPSILON * norm1;
    let src = "[R,pu]=chol(A); [L,pl]=chol(A,'lower'); \
               Eu=abs(R'*R-A); erru=max(Eu(:)); El=abs(L*L'-A); errl=max(El(:));";
    let seq = chol_in_pool(&a, 1, src).unwrap();
    for threads in [2, 4, 7] {
        let par = chol_in_pool(&a, threads, src).unwrap();
        assert_eq!(scalar(&par, "pu"), 0.0);
        assert_eq!(scalar(&par, "pl"), 0.0);
        for name in ["erru", "errl"] {
            let err = scalar(&par, name);
            assert!(
                err <= bound,
                "n={n} threads={threads} {name}={err:e} bound={bound:e}"
            );
        }
        let (r, l) = (&par.variables["R"], &par.variables["L"]);
        assert_eq!((r.rows(), r.cols()), (n, n));
        assert_eq!((l.rows(), l.cols()), (n, n));
        let (rd, ld) = (r.data(), l.data());
        for j in 0..n {
            assert!(rd[j * n + j] > 0.0, "R diag {j} not positive");
            assert!(ld[j * n + j] > 0.0, "L diag {j} not positive");
            for i in (j + 1)..n {
                assert_eq!(rd[j * n + i], 0.0, "R not upper at ({i},{j})");
                assert_eq!(ld[i * n + j], 0.0, "L not lower at ({j},{i})");
            }
        }
        for name in ["R", "L"] {
            let (got, want) = (par.variables[name].data(), seq.variables[name].data());
            let worst = got
                .iter()
                .zip(want)
                .map(|(g, w)| (g - w).abs())
                .fold(0.0, f64::max);
            assert!(
                worst <= bound,
                "n={n} threads={threads} {name} differs from the sequential factor by {worst:e}, bound {bound:e}"
            );
        }
    }
}

#[test]
fn chol_blocked_parallel_300_matches_sequential_within_bound() {
    chol_blocked_matches_sequential(300);
}

#[test]
fn chol_blocked_parallel_700_matches_sequential_within_bound() {
    chol_blocked_matches_sequential(700);
}

#[test]
fn chol_blocked_parallel_400_non_pd_same_p_as_sequential() {
    let n = 400usize;
    let base = run(&format!(
        "n={n}; i=(1:n)'; j=1:n; B=sin(i*1.3+j*0.7)+0.5*cos(i.*j*0.017); S=B'*B+n*eye(n);"
    ));
    let s = base.variables["S"].clone();
    // The pivot fails inside the first diagonal block (60), inside a later block after panel
    // and trailing updates (250), on the first column of a block (257) and in the last block
    // (390). (250) keeps a positive diagonal entry: only the updated pivot is negative.
    for (at, value) in [(60usize, -1.0), (250, 1e-3), (257, -1.0), (390, 0.0)] {
        let mut data = s.data().to_vec();
        data[(at - 1) * n + at - 1] = value;
        let a = Matrix::from_column_vec(n, n, data).unwrap();
        let src = "[R,pu]=chol(A); [L,pl]=chol(A,'lower');";
        let seq = chol_in_pool(&a, 1, src).unwrap();
        assert_eq!(scalar(&seq, "pu"), at as f64);
        assert_eq!(scalar(&seq, "pl"), at as f64);
        for threads in [2, 4] {
            let par = chol_in_pool(&a, threads, src).unwrap();
            for name in ["pu", "pl"] {
                assert_eq!(
                    scalar(&par, name),
                    scalar(&seq, name),
                    "{name} at {at}, {threads} threads"
                );
            }
            for name in ["R", "L"] {
                let (got, want) = (&par.variables[name], &seq.variables[name]);
                assert_eq!((got.rows(), got.cols()), (at - 1, at - 1));
                assert_eq!(got.data(), want.data(), "{name} at {at}, {threads} threads");
            }
            for call in ["chol(A);", "chol(A,'lower');"] {
                let err = chol_in_pool(&a, threads, call).err().unwrap();
                assert!(
                    err.ends_with("Matrix must be positive definite."),
                    "{call} at {at}: {err}"
                );
            }
        }
    }
}

#[test]
#[ignore = "timing benchmark for 2000x2000 SPD chol (Seq vs rayon)"]
fn chol_2000_timing_seq_vs_rayon() {
    let n = 2000usize;
    let mut state = 0x1234_5678_9abc_def0u64;
    let mut b_data = vec![0.0; n * n];
    for v in &mut b_data {
        let mut x = state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        state = x;
        let mixed = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
        *v = (mixed >> 11) as f64 / ((1u64 << 53) as f64) - 0.5;
    }
    let b = Matrix::from_column_vec(n, n, b_data).unwrap();
    let mut setup = Engine::default();
    setup.variables.insert("B".into(), b);
    setup.execute("A = B'*B + 2000*eye(2000);").unwrap();
    let a = setup.variables["A"].clone();

    let seq_pool = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap();
    let t_seq = seq_pool.install(|| {
        let mut e = Engine::default();
        e.variables.insert("A".into(), a.clone());
        let t0 = std::time::Instant::now();
        e.execute("R = chol(A);").unwrap();
        t0.elapsed().as_secs_f64()
    });

    let par_threads = rayon::current_num_threads();
    let mut e = Engine::default();
    e.variables.insert("A".into(), a);
    let t0 = std::time::Instant::now();
    e.execute("R = chol(A);").unwrap();
    let t_par = t0.elapsed().as_secs_f64();

    eprintln!(
        "chol 2000x2000: seq(1 thread)={t_seq:.3}s, rayon({par_threads} threads)={t_par:.3}s, speedup={:.2}x",
        t_seq / t_par
    );
}
