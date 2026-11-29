use matrust::Engine;

// SciPy/NumPy reference: tool/refs/sparse/corpus_r3p.py.
#[test]
fn sparse_real_solve_complex_rhs() {
    let mut e = Engine::default();
    e.execute(r#"
      A=sparse(diag(4:9)+diag(ones(5,1),1)+diag(ones(5,1),-1));
      b=(1:6)'+1i*(6:-1:1)';
      x=A\b;
      expected=[0.17775314822953892+1.3424738682616422i;0.2889874070818444+0.630104526953431i;0.37730981636123906+0.5070034969712025i;0.44715369475072136+0.32787449121935375i;0.49261432038371133+0.19787506449332135i;0.6119317421795877+0.08912499283407542i];
      assert(norm(x-expected)/norm(expected)<1e-12); assert(~issparse(x));
      y=A\[b,2*b]; assert(norm(y(:,1)-expected)/norm(expected)<1e-12);
      assert(norm(y(:,2)-2*expected)/norm(expected)<1e-12);
    "#).unwrap();
}

#[test]
fn complex_rhs_does_not_densify_coefficients() {
    let mut e = Engine::default();
    e.set_sparse_full_limit(4);
    e.execute("A=speye(6); b=(1:6)'+1i*(6:-1:1)'; x=A\\b; assert(norm(x-b)<1e-12);")
        .unwrap();
}

#[test]
fn sparse_complex_jacobi_and_elementwise() {
    let mut e = Engine::default();
    e.execute(r#"
      r=(1:6)'+1i*(6:-1:1)'; D=sparse((2:7)');
      x=0.75*r./D;
      expected=[0.375+2.25i;0.5+1.25i;0.5625+0.75i;0.6+0.45i;0.625+0.25i;0.6428571428571428+0.10714285714285714i];
      assert(norm(x-expected)/norm(expected)<1e-12);
      assert(norm((D.*r)-full(D).*r)<1e-12);
      assert(norm((D+r)-(full(D)+r))<1e-12);
      assert(norm((D-r)-(full(D)-r))<1e-12);
    "#).unwrap();
}
