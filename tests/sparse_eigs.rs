//! Analytic sine-spectrum references; generator: tool/refs/eigs/sparse.py.
use matrust::{Array, Engine};

fn scalar(e: &Engine, name: &str) -> f64 {
    e.array(name).unwrap().as_numeric().unwrap().data()[0]
}
fn grid(m: usize, n: usize) -> Engine {
    let mut e = Engine::default();
    e.execute(&format!("m={m};n={n};T=spdiags([-ones(m,1) 2*ones(m,1) -ones(m,1)],[-1 0 1],m,m);S=spdiags([-ones(n,1) 2*ones(n,1) -ones(n,1)],[-1 0 1],n,n);A=kron(speye(n),T)+kron(S,speye(m));")).unwrap();
    e
}
fn spectrum(m: usize, n: usize) -> Vec<f64> {
    let term = |i: usize, m: usize| {
        4. * (std::f64::consts::PI * i as f64 / (2. * (m + 1) as f64))
            .sin()
            .powi(2)
    };
    let mut values: Vec<_> = (1..=m)
        .flat_map(|i| (1..=n).map(move |j| term(i, m) + term(j, n)))
        .collect();
    values.sort_by(f64::total_cmp);
    values
}
fn verify(e: &Engine, expected: &[f64], label: &str) {
    let values = e.array("d").unwrap();
    let values = values.as_numeric().unwrap().data();
    assert_eq!(values.len(), expected.len());
    let error = values
        .iter()
        .zip(expected)
        .map(|(a, b)| ((a - b) / b).abs())
        .fold(0., f64::max);
    eprintln!(
        "{label}: relative eigenvalue error={error:e}, relative residual={:e}, B orthogonality={:e}, flag={}",
        scalar(e, "r"),
        scalar(e, "o"),
        scalar(e, "flag")
    );
    assert!(
        error <= 1e-10,
        "{label}: {values:?} != {expected:?}; {error:e}"
    );
    assert!(scalar(e, "r") <= 1e-8, "{label}: residual");
    assert!(scalar(e, "o") <= 1e-10, "{label}: orthogonality");
    assert_eq!(scalar(e, "flag"), 0., "{label}: convergence");
}
#[test]
fn sparse_eigs_laplacian_10000() {
    let mut e = grid(100, 100);
    let values = spectrum(100, 100);
    for (sigma, expected) in [
        ("'smallestabs'", values[..6].to_vec()),
        (
            "'largestabs'",
            values.iter().rev().take(6).copied().collect(),
        ),
    ] {
        e.execute(&format!("[V,D,flag]=eigs(A,6,{sigma});d=diag(D);r=norm(A*V-V*D,'fro')/norm(D,'fro');o=norm(V'*V-eye(6),'fro');")).unwrap();
        verify(&e, &expected, sigma);
    }
    let shift = 0.013;
    let mut near = values.clone();
    near.sort_by(|a, b| {
        (a - shift)
            .abs()
            .total_cmp(&(b - shift).abs())
            .then(a.total_cmp(b))
    });
    near.truncate(6);
    e.execute("[V,D,flag]=eigs(A,6,0.013);d=diag(D);r=norm(A*V-V*D,'fro')/norm(D,'fro');o=norm(V'*V-eye(6),'fro');").unwrap();
    verify(&e, &near, "shift");
}
#[test]
fn sparse_eigs_reads_opts_tolerance() {
    // opts.Tolerance is MATLAB's documented field name; an invalid value must reach the check.
    let mut e = grid(31, 31);
    let err = e
        .execute("opts.Tolerance=-1;d=eigs(A,4,'smallestabs',opts);")
        .unwrap_err();
    assert!(
        err.to_string().contains("Tol must be finite and positive"),
        "{err}"
    );
}
#[test]
fn sparse_eigs_mid_size_generalized_takes_sparse_path_quickly() {
    // n = 961 used the dense QZ path (26 s on varpoissoneigen); every sparse n > 500 now uses Lanczos.
    let mut e = grid(31, 31);
    let start = std::time::Instant::now();
    e.execute("B=spdiags(1+(1:961)'/961,0,961,961);C=spdiags(sqrt(1+(1:961)'/961),0,961,961);A=C*A*C;[V,D,flag]=eigs(A,B,10,'smallestabs');d=diag(D);r=norm(A*V-B*V*D,'fro')/norm(D,'fro');o=norm(V'*B*V-eye(10),'fro');").unwrap();
    verify(&e, &spectrum(31, 31)[..10], "generalized n=961");
    assert!(
        start.elapsed().as_secs_f64() < 10.0,
        "n=961 took {:?}",
        start.elapsed()
    );
}
#[test]
fn sparse_eigs_generalized_diagonal_mass() {
    let mut e = grid(100, 100);
    // Congruence with a varying positive diagonal preserves the known pencil spectrum.
    e.execute("B=spdiags(1+(1:10000)'/10000,0,10000,10000);C=spdiags(sqrt(1+(1:10000)'/10000),0,10000,10000);A=C*A*C;[V,D,flag]=eigs(A,B,6,'sm');d=diag(D);r=norm(A*V-B*V*D,'fro')/norm(D,'fro');o=norm(V'*B*V-eye(6),'fro');").unwrap();
    verify(&e, &spectrum(100, 100)[..6], "generalized");
    e.execute("[V,D,flag]=eigs(A,B,10,'sm');d=diag(D);r=norm(A*V-B*V*D,'fro')/norm(D,'fro');o=norm(V'*B*V-eye(10),'fro');").unwrap();
    verify(&e, &spectrum(100, 100)[..10], "generalized k=10");
}
#[test]
fn sparse_eigs_options_boundaries_and_legacy() {
    let mut e = grid(46, 46);
    e.set_sparse_full_limit(1);
    e.execute("opts.Tol=1e-8;opts.MaxIterations=1;[V,D,flag]=eigs(A,6,'lm',opts);")
        .unwrap();
    assert_eq!(scalar(&e, "flag"), 1.);
    assert!(
        e.execute("opts.Tol=0;eigs(A,6,'sm',opts);")
            .unwrap_err()
            .contains("Tol")
    );
    e.execute("opts.Tol=1e-10;opts.MaxIterations=300;[V,D,flag]=eigs(A,6,'smallestalgebraic',opts);d=diag(D);r=norm(A*V-V*D,'fro')/norm(D,'fro');o=norm(V'*V-eye(6),'fro');").unwrap();
    verify(&e, &spectrum(46, 46)[..6], "sa");
    e.execute("A(1,2)=A(1,2)+1e-15;Uh=zeros(2118,6);freedof=(2:2117)';[Uh(freedof,:),D,flag]=eigs(A,6,'sm');V=Uh(freedof,:);d=diag(D);r=norm(A*V-V*D,'fro')/norm(D,'fro');o=norm(V'*V-eye(6),'fro');edge=norm(Uh([1 2118],:),'fro');").unwrap();
    verify(
        &e,
        &spectrum(46, 46)[..6],
        "numerically symmetric indexed output",
    );
    assert_eq!(scalar(&e, "edge"), 0.);

    for call in [
        "eigs(A,6,'bothendsreal')",
        "eigs(A+A*spdiags((1:2116)',0,2116,2116),6,'sm')",
        "eigs(A,-speye(2116),6,'sm')",
        "eigs(A,2116,'sm')",
    ] {
        assert!(
            e.execute(call)
                .unwrap_err()
                .contains("cannot be converted to full"),
            "{call}"
        );
    }
    let mut e = Engine::default();
    e.execute("a=eigs(sparse(diag(1:8)),3,'sm');b=eigs(diag(1:8),3,'sm');")
        .unwrap();
    assert_eq!(
        e.array("a").unwrap().as_numeric().unwrap().data(),
        e.array("b").unwrap().as_numeric().unwrap().data()
    );
    assert!(matches!(e.array("a"), Some(Array::Numeric(_))));
}

#[test]
#[ignore = "release benchmark: 60000 unknowns; run with --ignored --nocapture"]
fn sparse_eigs_release_60000() {
    for workers in [1, 20] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap();
        pool.install(|| {
            let mut e = grid(200, 300);
            let start = std::time::Instant::now();
            e.execute("[V,D,flag]=eigs(A,6,'sm');").unwrap();
            let seconds = start.elapsed().as_secs_f64();
            e.execute("d=diag(D);r=norm(A*V-V*D,'fro')/norm(D,'fro');o=norm(V'*V-eye(6),'fro');")
                .unwrap();
            verify(
                &e,
                &spectrum(200, 300)[..6],
                &format!("60000 workers={workers}"),
            );
            eprintln!("60000 eigs wall seconds: {seconds:.6} (workers={workers})");
            assert!(seconds < 10., "workers={workers}: {seconds:.3}s >= 10s");
        });
    }
}

#[test]
fn sparse_eigs_generalized_plain_and_indefinite_shift() {
    let mut e = grid(46, 46);
    e.set_sparse_full_limit(1);
    e.execute("B=speye(2116)+0.1*A;").unwrap();
    let values: Vec<_> = spectrum(46, 46)
        .into_iter()
        .map(|x| x / (1. + 0.1 * x))
        .collect();
    for sigma in ["'largestalgebraic'", "'la'", "2.7"] {
        let mut expected = values.clone();
        if sigma == "2.7" {
            expected.sort_by(|a, b| {
                (a - 2.7)
                    .abs()
                    .total_cmp(&(b - 2.7).abs())
                    .then(a.total_cmp(b))
            });
        } else {
            expected.reverse();
        }
        expected.truncate(6);
        e.execute(&format!("[V,D,flag]=eigs(A,B,6,{sigma});d=diag(D);r=norm(A*V-B*V*D,'fro')/norm(D,'fro');o=norm(V'*B*V-eye(6),'fro');")).unwrap();
        verify(&e, &expected, sigma);
    }
    e.execute("d=eigs(A,B,6,'sm');[V,D,flag]=eigs(A,B,6,'sm');r=norm(A*V-B*V*D,'fro')/norm(D,'fro');o=norm(V'*B*V-eye(6),'fro');").unwrap();
    verify(&e, &values[..6], "one output and non-diagonal mass");
}

#[test]
fn sparse_eigs_nonsymmetric_large_entry_falls_back_to_dense() {
    let mut e = Engine::default();
    e.execute(
        "A=100*speye(501);A(1,1)=1;A(2,2)=1;A(1,2)=1;A(501,501)=1e16;[V,D,flag]=eigs(A,2,'sm');d=diag(D);r=norm(A*V-V*D,'fro');",
    )
    .unwrap();
    let d = e.array("d").unwrap().as_numeric().unwrap().data().to_vec();
    assert_eq!(d.len(), 2);
    assert!(
        (d[0] - 1.).abs() < 1e-8 && (d[1] - 1.).abs() < 1e-8,
        "{d:?}"
    );
    assert_eq!(scalar(&e, "flag"), 0.);
    assert!(scalar(&e, "r") < 1e-8);
}

#[test]
fn sparse_eigs_nonconvergence_warns_without_flag() {
    let mut e = Engine::default();
    e.execute("n=501;A=spdiags([-ones(n,1) 2*ones(n,1) -ones(n,1)],[-1 0 1],n,n);opts.MaxIterations=1;opts.Tol=1e-14;")
        .unwrap();
    e.execute("lastwarn('');d=eigs(A,6,'lm',opts);[msg1,id1]=lastwarn;ok1=double(strcmp(id1,'MATLAB:eigs:NotAllEigsConverged') && contains(msg1,'of the 6 requested eigenvalues converged.'));")
        .unwrap();
    assert_eq!(scalar(&e, "ok1"), 1.);
    e.execute("lastwarn('');[V,D]=eigs(A,6,'lm',opts);[msg2,id2]=lastwarn;ok2=double(strcmp(id2,'MATLAB:eigs:NotAllEigsConverged'));")
        .unwrap();
    assert_eq!(scalar(&e, "ok2"), 1.);
    e.execute("lastwarn('');[V,D,flag]=eigs(A,6,'lm',opts);[msg3,id3]=lastwarn;ok3=double(isempty(msg3) && isempty(id3));")
        .unwrap();
    assert_eq!(scalar(&e, "flag"), 1.);
    assert_eq!(scalar(&e, "ok3"), 1.);
}

#[test]
fn sparse_eigs_output_order_matches_dense() {
    let mut e = Engine::default();
    e.execute("A=sparse(diag(1:501));ds=eigs(A,3,'sm');dd=eigs(full(A),3,'sm');")
        .unwrap();
    let ds = e.array("ds").unwrap().as_numeric().unwrap().data().to_vec();
    let dd = e.array("dd").unwrap().as_numeric().unwrap().data().to_vec();
    assert_eq!(ds, dd, "sm order");
    assert!(
        (ds[0] - 1.).abs() < 1e-8 && (ds[1] - 2.).abs() < 1e-8 && (ds[2] - 3.).abs() < 1e-8,
        "{ds:?}"
    );

    e.execute("B=sparse(diag(-255:250));dlm_s=eigs(B,4,'lm');dlm_d=eigs(full(B),4,'lm');dsh_s=eigs(B,4,2.4);dsh_d=eigs(full(B),4,2.4);").unwrap();
    for (s, d) in [("dlm_s", "dlm_d"), ("dsh_s", "dsh_d")] {
        let vs = e.array(s).unwrap().as_numeric().unwrap().data().to_vec();
        let vd = e.array(d).unwrap().as_numeric().unwrap().data().to_vec();
        let err = vs
            .iter()
            .zip(&vd)
            .map(|(a, b)| (a - b).abs())
            .fold(0., f64::max);
        assert!(err < 1e-8, "{s} vs {d}: {vs:?} vs {vd:?}");
    }
}

#[test]
fn sparse_eigs_600_matches_dense_all_sigmas() {
    let mut e = Engine::default();
    e.execute(
        "n=600;d0=(1:n)'-300.3;off=0.25*ones(n,1);A=spdiags([off d0 off],[-1 0 1],n,n);F=full(A);",
    )
    .unwrap();
    for sigma in ["'lm'", "'sm'", "'la'", "'sa'", "2.5"] {
        e.execute(&format!(
            "[Vs,Ds,flags]=eigs(A,6,{sigma});[Vd,Dd,flagd]=eigs(F,6,{sigma});ds=diag(Ds);dd=diag(Dd);derr=max(abs(ds-dd));"
        ))
        .unwrap();
        assert_eq!(scalar(&e, "flags"), 0., "{sigma} flags");
        assert_eq!(scalar(&e, "flagd"), 0., "{sigma} flagd");
        let derr = scalar(&e, "derr");
        assert!(derr < 1e-8, "{sigma} eigenvalue diff {derr}");
        e.execute(
            "verr=0;for j=1:6,verr=max(verr,min(norm(Vs(:,j)-Vd(:,j)),norm(Vs(:,j)+Vd(:,j))));end",
        )
        .unwrap();
        let verr = scalar(&e, "verr");
        assert!(verr < 1e-8, "{sigma} eigenvector diff {verr}");
    }
}

fn expected_order(mut all: Vec<f64>, sigma: &str, k: usize) -> Vec<f64> {
    let s = sigma.trim_matches('\'');
    match s {
        "lm" | "largestabs" => {
            all.sort_by(|a, b| b.abs().total_cmp(&a.abs()));
            all[..k].to_vec()
        }
        "sm" | "smallestabs" => {
            all.sort_by(|a, b| a.abs().total_cmp(&b.abs()));
            all[..k].to_vec()
        }
        "la" | "largestalgebraic" | "lr" | "largestreal" => {
            all.sort_by(|a, b| b.total_cmp(a));
            all[..k].to_vec()
        }
        "sa" | "smallestalgebraic" | "sr" | "smallestreal" => {
            all.sort_by(|a, b| a.total_cmp(b));
            all[..k].to_vec()
        }
        "be" | "bothendsreal" => {
            all.sort_by(|a, b| a.total_cmp(b));
            let low = k / 2;
            let high = k - low;
            let mut out = all[..low].to_vec();
            out.extend_from_slice(&all[all.len() - high..]);
            out.sort_by(|a, b| a.total_cmp(b));
            out
        }
        num => {
            let shift: f64 = num.parse().unwrap();
            all.sort_by(|a, b| (a - shift).abs().total_cmp(&(b - shift).abs()));
            all[..k].to_vec()
        }
    }
}

fn tridiag_spectrum(n: usize) -> Vec<f64> {
    (1..=n)
        .map(|k| 2. - 2. * (std::f64::consts::PI * k as f64 / (n + 1) as f64).cos())
        .collect()
}

fn check_symmetric_ordering(
    e: &mut Engine,
    all_eigs: &[f64],
    sigmas: &[&str],
    generalized: bool,
    label: &str,
) {
    let k = 4;
    let factor = if generalized { 0.5 } else { 1.0 };
    let eigs_scaled: Vec<f64> = all_eigs.iter().map(|&x| x * factor).collect();
    for &sigma in sigmas {
        let cmd = if generalized {
            format!(
                "opts=struct('Tolerance',1e-12,'MaxIterations',2000);[V,D,flag]=eigs(A,B,{k},{sigma},opts);d=diag(D);r=norm(A*V-B*V*D,'fro');"
            )
        } else {
            format!(
                "opts=struct('Tolerance',1e-12,'MaxIterations',2000);[V,D,flag]=eigs(A,{k},{sigma},opts);d=diag(D);r=norm(A*V-V*D,'fro');"
            )
        };
        e.execute(&cmd).unwrap();
        assert_eq!(scalar(e, "flag"), 0., "{label} {sigma} flag");
        let r = scalar(e, "r");
        assert!(r < 1e-8, "{label} {sigma} residual {r}");
        let got = e.array("d").unwrap().as_numeric().unwrap().data().to_vec();
        let want = expected_order(eigs_scaled.clone(), sigma, k);
        assert_eq!(got.len(), want.len(), "{label} {sigma} len");
        for (i, (g, w)) in got.iter().zip(&want).enumerate() {
            assert!(
                (g - w).abs() < 1e-8,
                "{label} {sigma} idx {i}: got {got:?}, expected {want:?}"
            );
        }
    }
}

#[test]
fn eigs_ordering_dense_symmetric_diag_and_tridiag() {
    let dense_sigmas = [
        "'lm'",
        "'largestabs'",
        "'sm'",
        "'smallestabs'",
        "'la'",
        "'sa'",
        "'lr'",
        "'largestreal'",
        "'sr'",
        "'smallestreal'",
        "'be'",
        "'bothendsreal'",
        "1.3",
    ];
    let mut e = Engine::default();
    e.execute("A=diag([-5,-4,-3,-2,-1,1.5,2.5,3.5,4.5,6]);B=2*eye(10);")
        .unwrap();
    let diag_eigs = vec![-5., -4., -3., -2., -1., 1.5, 2.5, 3.5, 4.5, 6.];
    check_symmetric_ordering(&mut e, &diag_eigs, &dense_sigmas, false, "dense diag std");
    check_symmetric_ordering(&mut e, &diag_eigs, &dense_sigmas, true, "dense diag gen");

    e.execute("n=10;A=full(spdiags([-ones(n,1) 2*ones(n,1) -ones(n,1)],[-1 0 1],n,n));B=2*eye(n);")
        .unwrap();
    let tri_eigs = tridiag_spectrum(10);
    check_symmetric_ordering(&mut e, &tri_eigs, &dense_sigmas, false, "dense tridiag std");
    check_symmetric_ordering(&mut e, &tri_eigs, &dense_sigmas, true, "dense tridiag gen");
}

#[test]
fn eigs_ordering_sparse_lanczos_diag_and_tridiag() {
    let sparse_sigmas = [
        "'lm'",
        "'largestabs'",
        "'sm'",
        "'smallestabs'",
        "'la'",
        "'largestalgebraic'",
        "'sa'",
        "'smallestalgebraic'",
        "'lr'",
        "'largestreal'",
        "'sr'",
        "'smallestreal'",
        "1.3",
    ];
    let n = 501;
    let mut e = Engine::default();
    e.set_sparse_full_limit(1);
    e.execute(&format!(
        "n={n};A=spdiags((1:n)'-250.3,0,n,n);B=2*speye(n);"
    ))
    .unwrap();
    let diag_eigs: Vec<f64> = (1..=n).map(|i| i as f64 - 250.3).collect();
    check_symmetric_ordering(&mut e, &diag_eigs, &sparse_sigmas, false, "sparse diag std");
    check_symmetric_ordering(&mut e, &diag_eigs, &sparse_sigmas, true, "sparse diag gen");

    e.execute(&format!(
        "n={n};A=spdiags([-ones(n,1) 2*ones(n,1) -ones(n,1)],[-1 0 1],n,n);B=2*speye(n);"
    ))
    .unwrap();
    let tri_eigs = tridiag_spectrum(n);
    check_symmetric_ordering(
        &mut e,
        &tri_eigs,
        &sparse_sigmas,
        false,
        "sparse tridiag std",
    );
    check_symmetric_ordering(
        &mut e,
        &tri_eigs,
        &sparse_sigmas,
        true,
        "sparse tridiag gen",
    );
}

#[test]
fn eigs_ordering_nonsymmetric_and_complex() {
    let mut e = Engine::default();
    e.execute("A=diag([1+2i, -4+1i, 2-5i, 3+4i, -1-0.5i, 0.5+3i]);")
        .unwrap();
    for (sigma, first_re, first_im) in [
        ("'lm'", 2.0, -5.0),
        ("'largestabs'", 2.0, -5.0),
        ("'sm'", -1.0, -0.5),
        ("'smallestabs'", -1.0, -0.5),
        ("'lr'", 3.0, 4.0),
        ("'largestreal'", 3.0, 4.0),
        ("'sr'", -4.0, 1.0),
        ("'smallestreal'", -4.0, 1.0),
        ("'li'", 3.0, 4.0),
        ("'largestimag'", 3.0, 4.0),
        ("'si'", 2.0, -5.0),
        ("'smallestimag'", 2.0, -5.0),
        ("'bothendsimag'", 2.0, -5.0),
        ("1.1", 1.0, 2.0),
    ] {
        e.execute(&format!(
            "[V,D,flag]=eigs(A,3,{sigma});d=diag(D);r=norm(A*V-V*D,'fro');"
        ))
        .unwrap();
        assert_eq!(scalar(&e, "flag"), 0., "{sigma} flag");
        assert!(scalar(&e, "r") < 1e-8, "{sigma} residual");
        let d = e.array("d").unwrap();
        let c = d.as_complex().unwrap().data()[0];
        assert!(
            (c.re - first_re).abs() < 1e-8 && (c.im - first_im).abs() < 1e-8,
            "{sigma}: got {c:?}, expected ({first_re}, {first_im})"
        );
    }
}
