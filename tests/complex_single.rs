use matrust::Engine;

#[test]
fn complex_single_rectangular_solve_preserves_class() {
    // NumPy: np.linalg.lstsq([[3j], [4j]], [1, 2], rcond=None)[0] = -0.44j.
    let mut e = Engine::default();
    for source in [
        "d=[3i;4i]\\[1;2]; q=single([3i;4i])\\[1;2]; assert(isa(d,'double') && isa(q,'single')); assert(abs(double(q)-d)<1.1920929e-7 && abs(imag(q)+0.44)<1.1920929e-7);",
        "d=[1 2]/[3i 4i]; q=[1 2]/single([3i 4i]); assert(isa(d,'double') && isa(q,'single')); assert(abs(double(q)-d)<1.1920929e-7);",
        "d=mldivide([3i;4i],[1;2]); q=mldivide(single([3i;4i]),[1;2]); assert(isa(d,'double') && isa(q,'single')); assert(abs(double(q)-d)<1.1920929e-7);",
        "d=[3;4]\\[1i;2i]; q=[3;4]\\single([1i;2i]); r=single([1i 2i])/[3 4]; assert(isa(d,'double') && isa(q,'single') && isa(r,'single')); assert(abs(double(q)-d)<1.1920929e-7 && abs(double(r)-d)<1.1920929e-7);",
        "q=mrdivide([1 2],single([3i 4i])); d=[1 2]/[3i 4i]; assert(isa(q,'single') && abs(double(q)-d)<1.1920929e-7);",
        "a=single(complex(zeros(2,0))); q=a\\[1;2]; assert(isa(q,'single') && isequal(size(q),[0 1]));",
    ] {
        e.execute(source)
            .unwrap_or_else(|err| panic!("{source}: {err}"));
    }
}

#[test]
fn real_nd_angle_preserves_shape_and_values() {
    let mut e = Engine::default();
    e.execute("a=reshape([-1 0 1 -2 3 4 -5 6],2,2,2); q=angle(a); assert(isequal(size(q),[2 2 2])); assert(q(1)==pi && q(2)==0 && q(3)==0 && q(4)==pi); q=angle(single(a)); assert(isa(q,'single') && isequal(size(q),[2 2 2])); assert(abs(q(1)-pi)<1e-6);").unwrap();
}

#[test]
fn complex_single_nd_real_reductions_preserve_shape() {
    // NumPy: std([1+1j, 2+1j], ddof=1) = sqrt(0.5); rms = sqrt(3.5).
    let mut e = Engine::default();
    e.execute("z=single(reshape(1:8,2,2,2)+1i); s=std(z,0,1); r=rms(z,1); assert(isa(s,'single') && isa(r,'single')); assert(isequal(size(s),[1 2 2]) && isequal(size(r),[1 2 2])); assert(abs(s(1)-sqrt(0.5))<1e-6 && abs(r(1)-sqrt(3.5))<1e-6);").unwrap();
}

#[test]
fn complex_single_sum_output_options() {
    let mut e = Engine::default();
    e.execute("z=single([16777216+1i 1+1i]); d=sum(z,'double'); assert(isa(d,'double') && real(d)==16777217 && imag(d)==2); n=sum(z,'native'); a=sum(z,'default'); assert(isa(n,'single') && isa(a,'single')); assert(real(n)==16777216 && real(a)==16777216);").unwrap();
}

#[test]
fn complex_single_fft2_real_and_empty_outputs() {
    // NumPy: np.fft.ifft2([[4,0],[0,0]]) is a 2x2 array of ones.
    let mut e = Engine::default();
    e.execute("z=single(complex([4 0;0 0])); q=ifft2(z); assert(isa(q,'single') && isreal(q) && all(q(:)==1)); z=single(complex(zeros(0,0))); a=fft2(z); b=ifft2(z); assert(isa(a,'single') && isa(b,'single') && isempty(a) && isempty(b)); r=single([4 0;0 0]); qr=ifft2(r); assert(isa(qr,'single') && isreal(qr) && all(qr(:)==1)); rf=fft2(single([1 2;3 4])); assert(isa(rf,'single')); re=single(zeros(0,0)); assert(isa(fft2(re),'single') && isa(ifft2(re),'single'));").unwrap();
}

#[test]
fn complex_single_conversion_and_arithmetic() {
    // NumPy: np.complex64(1.1 + 2.2j); np.complex64(1+2j) * np.complex64(2-1j)
    let mut e = Engine::default();
    e.execute("z=single(1.1+2.2i); assert(isa(z,'single')); assert(~isreal(z)); assert(isfloat(z)); d=double(z); assert(isa(d,'double')); assert(real(d)==1.10000002384185791015625); assert(imag(d)==2.2000000476837158203125); a=single(1+2i); b=a.*(2-1i); assert(isa(b,'single')); assert(real(b)==4 && imag(b)==3); c=single(2)+a; assert(isa(c,'single')); assert(real(c)==3 && imag(c)==2);").unwrap();
    assert!(e.execute("x=int8(1)+single(1i);").is_err());
}

#[test]
fn complex_single_operations() {
    // NumPy: z=np.array([1+2j,3+4j],dtype=np.complex64); np.fft.fft(z)
    let mut e = Engine::default();
    for source in [
        "z=complex(single([1 3]),[2 4]); assert(isa(z,'single')); assert(real(z(2))==3);",
        "z=single([1+2i 3+4i]); q=-z; assert(isa(q,'single')); assert(imag(q(1))==-2);",
        "z=single([1+2i 3+4i]); q=z.*2; assert(isa(q,'single')); assert(imag(q(2))==8);",
        "z=single([1+2i 3+4i]); q=5-z; assert(isa(q,'single')); assert(real(q(1))==4 && imag(q(1))==-2);",
        "z=single([1+2i 3+4i]); q=z*[2;1]; assert(isa(q,'single')); assert(real(q)==5 && imag(q)==8);",
        "z=single([1+2i 3+4i]); q=z./2; assert(isa(q,'single')); assert(real(q(1))==0.5 && imag(q(1))==1);",
        "z=single([1+2i 3+4i]); q=sum(z); assert(isa(q,'single')); assert(real(q)==4 && imag(q)==6);",
        "z=single([1+2i 3+4i]); q=mean(z); assert(isa(q,'single')); assert(real(q)==2 && imag(q)==3); q=prod(z); assert(isa(q,'single')); assert(real(q)==-5 && imag(q)==10);",
        "z=single([1+2i 3+4i]); q=fft(z); assert(isa(q,'single')); assert(real(q(1))==4 && imag(q(1))==6);",
        "z=single([1+2i 3+4i]); q=ifft(fft(z)); assert(isa(q,'single')); assert(real(q(1))==1 && imag(q(1))==2);",
        "z=single(complex([2 0 2 0])); q=ifft(z,'symmetric'); assert(isa(q,'single') && isreal(q)); assert(q(1)==1 && q(2)==0);",
        "z=single([1+3i 2+1i 3-2i 99-50i]); q=ifft(z,'symmetric'); assert(isa(q,'single') && isreal(q)); assert(q(1)==2 && q(2)==-1 && q(3)==0 && q(4)==0);",
        "r=single([1 2 3 99]); q=ifft(r,'symmetric'); assert(isa(q,'single') && isreal(q)); assert(q(1)==2 && q(2)==-0.5 && q(3)==0 && q(4)==-0.5);",
        "z=single([1+2i; 2-1i]); q=ifft(z,4,'symmetric'); assert(isa(q,'single') && isreal(q)); assert(isequal(size(q),[4 1])); assert(abs(q(1)-1.25)<1e-6 && abs(q(2)-0.75)<1e-6);",
        "z=single(3+4i); q=abs(z); assert(isa(q,'single') && q==5); assert(isa(real(z),'single') && isa(imag(z),'single') && isa(angle(z),'single'));",
        "z=single(1i); q=exp(z); assert(isa(q,'single')); assert(abs(real(q)-0.5403023)<1e-6 && abs(imag(q)-0.841471)<1e-6);",
        "z=single(3+4i); q=sqrt(z); assert(isa(q,'single')); assert(real(q)==2 && imag(q)==1); q=log(z); assert(isa(q,'single')); assert(abs(real(q)-1.609438)<1e-6);",
        "z=single([1+2i 3+4i]); q=z.^2; assert(isa(q,'single')); assert(real(q(1))==-3 && imag(q(1))==4);",
        "z=single([1+2i 3+4i]); q=bsxfun(@plus,z,[1;2]); assert(isa(q,'single')); assert(real(q(2,1))==3 && imag(q(2,1))==2);",
        "z=single([1+2i 3+4i]); q=repmat(z,2,1); assert(isa(q,'single')); assert(imag(q(2,1))==2);",
        "z=single([1+2i 3+4i]); q=conj(z); assert(isa(q,'single')); assert(imag(q(1))==-2);",
        "z=single([1+2i 3+4i]); q=fftshift(z); assert(isa(q,'single')); assert(real(q(1))==3);",
    ] {
        e.execute(source)
            .unwrap_or_else(|err| panic!("{source}: {err}"));
    }
}

#[test]
fn complex_single_nd_shapes() {
    let mut e = Engine::default();
    for source in [
        "z=single(reshape(1:8,2,2,2)+1i); assert(isa(z,'single')); q=z.*2; assert(isa(q,'single')); assert(imag(q(1))==2);",
        "q=permute(z,[3 2 1]); assert(isa(q,'single')); assert(imag(q(1))==1);",
        "q=repmat(z,[1 1 2]); assert(isa(q,'single')); assert(imag(q(1))==1);",
        "q=circshift(z,[1 0 0]); assert(isa(q,'single')); assert(real(q(1))==2);",
        "q=cat(3,z,z); assert(isa(q,'single')); assert(imag(q(1))==1);",
        "q=fftn(z); assert(isa(q,'single')); r=ifftn(q); assert(isa(r,'single')); assert(abs(real(r(1))-1)<1e-5);",
        "a=single([1+2i 3+4i;5+6i 7+8i]); b=fft2(a); assert(isa(b,'single')); c=ifft2(b); assert(isa(c,'single')); assert(abs(real(c(1))-1)<1e-5);",
        "q=sqrt(single(-4)); assert(isa(q,'single')); assert(imag(q)==2);",
        "a=[1.1 2]; a(2)=single(1i); assert(isa(a,'double')); assert(real(a(1))==1.1 && imag(a(1))==0 && real(a(2))==0 && imag(a(2))==1);",
    ] {
        e.execute(source)
            .unwrap_or_else(|err| panic!("{source}: {err}"));
    }
}

#[test]
fn complex_single_fft_numpy_reference() {
    // tool/ref-python.sh -c 'import numpy as np; x=np.array([.1+.2j,1.25-.5j,-3+.75j],dtype=np.complex64); print(np.fft.fft(x))'
    let mut e = Engine::default();
    e.execute("q=fft(single([.1+.2i 1.25-.5i -3+.75i])); assert(isa(q,'single'));")
        .unwrap();
    let expected = [
        (-1.649999976158142, 0.44999998807907104),
        (-0.10753175616264343, -3.6056079864501953),
        (2.0575318336486816, 3.755608081817627),
    ];
    for (actual, (re, im)) in e.complex_variables["q"].data().iter().zip(expected) {
        assert!((actual.re - re).abs() <= 2.0 * 2f64.powi(-22));
        assert!((actual.im - im).abs() <= 2.0 * 2f64.powi(-22));
    }
}

#[test]
fn complex_single_long_display_uses_single_precision() {
    let mut e = Engine::default();
    e.execute("format long;").unwrap();
    let text = e.execute("z=single(1.1+2.2i)").unwrap().output.join("\n");
    assert!(
        text.contains("1.1000000") && text.contains("2.2000000"),
        "{text}"
    );
}

#[test]
fn complex_single_rev1_fixes_and_numpy_values() {
    let mut e = Engine::default();
    // Item 7: single(0.1+0.2i)/0.3 rounds 0.3 to f32 first:
    // np.float32(np.float64(np.float32(0.1)) / np.float64(np.float32(0.3))) == 0.3333333134651184
    e.execute("q=single(0.1+0.2i)/0.3; assert(isa(q,'single'));")
        .unwrap();
    let q = e.complex_variables["q"].data()[0];
    assert_eq!(q.re, (0.1_f32 as f64 / 0.3_f32 as f64) as f32 as f64);
    assert_eq!(q.im, (0.2_f32 as f64 / 0.3_f32 as f64) as f32 as f64);

    // Item 1: nd_reduce option and N-D forms keep single.
    // NumPy: a=np.array([[1+2j,3-4j],[5+6j,7-8j]],dtype=np.complex64)
    // np.cumsum(a[::-1,:],axis=0)[::-1,:] -> [[6+8j,10-12j],[5+6j,7-8j]]
    // max(|a|) -> 7-8j; std(a,ddof=1) -> 6.73300313949585
    for source in [
        "a=single([1+2i 3-4i;5+6i 7-8i]); r=cumsum(a,'reverse'); assert(isa(r,'single')); assert(real(r(1,1))==6 && imag(r(1,1))==8 && real(r(1,2))==10 && imag(r(1,2))==-12);",
        "a=single([1+2i 3-4i;5+6i 7-8i]); m=max(a,[],'all'); assert(isa(m,'single')); assert(real(m)==7 && imag(m)==-8);",
        "a=single([1+2i 3-4i;5+6i 7-8i]); s=std(a,0,'all'); assert(isa(s,'single') && isreal(s)); assert(abs(s-6.733003)<1e-5);",
        "a=single([1+2i 3-4i;5+6i 7-8i]); med=median(a,'all'); assert(isa(med,'single'));",
        "z=single(reshape(1:8,2,2,2)+1i); c=cumsum(z,3); assert(isa(c,'single')); assert(real(c(1,1,2))==6 && imag(c(1,1,2))==2);",
        // Item 2: round(z,n) and 'decimals'/'significant' keep single.
        "r=round(single(1.25+2.55i),1); assert(isa(r,'single')); assert(abs(real(r)-1.3)<1e-6 && abs(imag(r)-2.6)<1e-6);",
        "r=round(single(12.34+56.78i),3,'significant'); assert(isa(r,'single')); assert(abs(real(r)-12.3)<1e-5 && abs(imag(r)-56.8)<1e-5);",
        "r=round(single(1.25+0.01i),1,'decimals'); assert(isa(r,'single') && isreal(r)); assert(abs(r-1.3)<1e-6);",
        // Item 3 (representative 5): log2, rot90, vecnorm, expm, svd.
        // NumPy/SciPy: np.log2(np.complex64(3+4j)) -> 2.321928+1.3378042j
        "q=log2(single(3+4i)); assert(isa(q,'single')); assert(abs(real(q)-2.321928)<1e-5 && abs(imag(q)-1.3378042)<1e-5);",
        "q=rot90(single([1+2i 3+4i])); assert(isa(q,'single')); assert(real(q(1,1))==3 && real(q(2,1))==1);",
        // np.linalg.norm(np.array([3+4j, 0], dtype=np.complex64)) -> 5.0
        "q=vecnorm(single([3+4i;0])); assert(isa(q,'single') && isreal(q)); assert(q==5);",
        // scipy.linalg.expm(np.array([[0,1j],[1j,0]],dtype=np.complex64)) -> [[0.5403023,0.84147096j],...]
        "q=expm(single([0 1i;1i 0])); assert(isa(q,'single')); assert(abs(real(q(1,1))-0.5403023)<1e-6 && abs(imag(q(1,2))-0.84147096)<1e-6);",
        // np.linalg.svd(np.array([[3,0],[0,4j]],dtype=np.complex64),compute_uv=False) -> [4.0, 3.0]
        "q=svd(single([3 0;0 4i])); assert(isa(q,'single') && isreal(q)); assert(q(1)==4 && q(2)==3);",
        // Item 5: dot/cross with one real single and one complex double operand -> single.
        // np.vdot([1,2],[3+4j,5+6j]) -> 13+16j; np.cross([1,0,0],[0,1+2j,0]) -> [0,0,1+2j]
        "q=dot(single([1 2]),[3+4i 5+6i]); assert(isa(q,'single')); assert(real(q)==13 && imag(q)==16);",
        "q=cross(single([1 0 0]),[0 1+2i 0]); assert(isa(q,'single')); assert(real(q(3))==1 && imag(q(3))==2);",
        // Item 6: max/min(A,B) single vs double rounds double to single first.
        "q=max(single(3+4i),5.0000001); assert(isa(q,'single')); assert(real(q)==3 && imag(q)==4);",
        "q=min(single(3-4i),4.9999999); assert(isa(q,'single')); assert(real(q)==3 && imag(q)==-4);",
    ] {
        e.execute(source)
            .unwrap_or_else(|err| panic!("{source}: {err}"));
    }
}

#[test]
fn complex_single_carry_rescue_groups() {
    // tool/ref-python.sh -c '
    // import numpy as np, scipy.linalg
    // z = np.array([[1+2j, 3-4j], [5+6j, 7-8j]], dtype=np.complex64)
    // np.linalg.eigvals(z) -> [-1.5860595-0.13572688j, 9.58606-5.864273j]
    // (z @ z).astype(np.complex64) -> [[36+2j, -50j], [76+18j, 24-114j]]
    // np.linalg.inv(z).astype(np.complex64) -> [[-0.55+0.225j, 0.25-0.125j], [0.1+0.425j, -0.125j]]
    // scipy.linalg.fractional_matrix_power(z.astype(np.complex128), 0.5).astype(np.complex64) ->
    //   [[0.30279642-0.44489354j, 1.197245-0.42763558j], [0.21899788+1.9737612j, 2.9777722-1.7243469j]]
    // scipy.linalg.expm(np.log(2.0)*z.astype(np.complex128)).astype(np.complex64) ->
    //   [[-199.09993-49.093185j, -59.147892+300.4046j], [-435.32178-198.05046j, -264.22592+662.041j]]
    // (z @ z @ z).astype(np.complex64) -> [[332-176j, -284-488j], [844-256j, -444-1240j]]
    // np.trapezoid(z, axis=0).astype(np.complex64) -> [3+4j, 5-6j]
    // np.complex64(np.polyval(np.array([1+2j, 3-4j, 5+6j], dtype=np.complex64), np.float32(2.0))) -> 15+6j
    // np.convolve(np.array([1+2j, 3-4j], dtype=np.complex64), np.array([1, 2], dtype=np.float32)).astype(np.complex64) -> [1+2j, 5+0j, 6-8j]
    // '
    let mut e = Engine::default();
    for source in [
        // 1. eig (every form)
        "z=single([1+2i 3-4i;5+6i 7-8i]); d=eig(z); assert(isa(d,'single')); s=sort(real(d)); assert(abs(s(1)-(-1.5860595))<1e-5 && abs(s(2)-9.58606)<1e-5);",
        "z=single([1+2i 3-4i;5+6i 7-8i]); [V,D]=eig(z); assert(isa(V,'single') && isa(D,'single')); assert(max(max(abs(z*V-V*D)))<1e-4);",
        "z=single([1+2i 3-4i;5+6i 7-8i]); [V,D,W]=eig(z); assert(isa(V,'single') && isa(D,'single') && isa(W,'single'));",
        "z=single([1+2i 3-4i;5+6i 7-8i]); d=eig(z,single([2 0;0 3])); assert(isa(d,'single'));",
        // 2. cplx_poly (including real single operands next to complex)
        "z=single([1+2i 3-4i;5+6i 7-8i]); t=trapz(z); assert(isa(t,'single')); assert(real(t(1))==3 && imag(t(1))==4 && real(t(2))==5 && imag(t(2))==-6);",
        "z=single([1+2i 3-4i;5+6i 7-8i]); ct=cumtrapz(z); assert(isa(ct,'single')); assert(real(ct(2,1))==3 && imag(ct(2,1))==4);",
        "p=polyval(single([1+2i 3-4i 5+6i]),2); assert(isa(p,'single')); assert(real(p)==15 && imag(p)==6);",
        "y=interp1([1 2 3],single([1+2i 3-4i 5+6i]),1.5); assert(isa(y,'single')); assert(real(y)==2 && imag(y)==-1);",
        "c=conv(single([1+2i 3-4i]),single([1 2])); assert(isa(c,'single')); assert(real(c(1))==1 && imag(c(1))==2 && real(c(2))==5 && imag(c(2))==0 && real(c(3))==6 && imag(c(3))==-8);",
        "[q,r]=deconv(single([1+2i 5 6-8i]),single([1 2])); assert(isa(q,'single') && isa(r,'single'));",
        "f=filter(single([1 2]),1,single([1+2i 3-4i])); assert(isa(f,'single'));",
        "r=roots(single([1 0 1i])); assert(isa(r,'single'));",
        "p=poly(single([1+2i 3-4i])); assert(isa(p,'single'));",
        "dp=polyder(single([1+2i 3-4i 5+6i])); assert(isa(dp,'single'));",
        // 3. Matrix power with complex single operand
        "z=single([1+2i 3-4i;5+6i 7-8i]); q=z^2; assert(isa(q,'single')); assert(real(q(1,1))==36 && imag(q(1,1))==2 && real(q(1,2))==0 && imag(q(1,2))==-50);",
        "z=single([1+2i 3-4i;5+6i 7-8i]); q=z^-1; assert(isa(q,'single')); assert(abs(real(q(1,1))-(-0.55))<1e-6 && abs(imag(q(1,1))-0.225)<1e-6);",
        "z=single([1+2i 3-4i;5+6i 7-8i]); q=z^0.5; assert(isa(q,'single')); assert(abs(real(q(1,1))-0.30279642)<1e-5 && abs(imag(q(1,1))-(-0.44489354))<1e-5);",
        "z=single([1+2i 3-4i;5+6i 7-8i]); q=2^z; assert(isa(q,'single')); assert(abs(real(q(1,1))-(-199.09993))<1e-3 && abs(imag(q(1,1))-(-49.093185))<1e-3);",
        "z=single([1+2i 3-4i;5+6i 7-8i]); q=mpower(z,3); assert(isa(q,'single')); assert(real(q(1,1))==332 && imag(q(1,1))==-176 && real(q(2,2))==-444 && imag(q(2,2))==-1240);",
        // 4. 2-D permute and ipermute
        "z=single([1+2i 3-4i;5+6i 7-8i]); q=permute(z,[2 1]); assert(isa(q,'single')); assert(real(q(1,2))==5 && imag(q(1,2))==6 && real(q(2,1))==3 && imag(q(2,1))==-4);",
        "z=single([1+2i 3-4i;5+6i 7-8i]); q=ipermute(z,[2 1]); assert(isa(q,'single')); assert(real(q(1,2))==5 && imag(q(1,2))==6 && real(q(2,1))==3 && imag(q(2,1))==-4);",
    ] {
        e.execute(source)
            .unwrap_or_else(|err| panic!("{source}: {err}"));
    }
}

#[test]
fn complex_single_nd_extreme_pair_and_ifft_char_flag() {
    // tool/ref-python.sh -c '
    // import numpy as np
    // np.float32(5.0000001) == 5.0; abs(np.complex64(3+4j)) == 5.0; angle(3+4j) > 0
    // np.float32(4.9999999) == 5.0; abs(np.complex64(3-4j)) == 5.0; angle(3-4j) < 0
    // z = (np.arange(1, 9, dtype=np.float32).reshape((2, 2, 2), order="F") + 1j).astype(np.complex64)
    // np.abs(z).ravel(order="F")[0] == sqrt(2) < 2; remaining elements >= sqrt(5) > 2
    // np.fft.ifft(np.array([1, 2+1j, 3, 2-1j])).real -> [2., -1., 0., 0.]
    // '
    let mut e = Engine::default();
    for source in [
        // Item 1: flagged 2-D and N-D min/max pairs preserve single and round double to single first.
        "q=max(single(3+4i),5.0000001,'omitnan'); assert(isa(q,'single')); assert(real(q)==3 && imag(q)==4);",
        "q=min(single(3-4i),4.9999999,'omitnan'); assert(isa(q,'single')); assert(real(q)==3 && imag(q)==-4);",
        "q=max(single(5),3+4i,'omitnan'); assert(isa(q,'single')); assert(real(q)==3 && imag(q)==4);",
        "q=max(single(1+1i),10,'omitnan'); assert(isa(q,'single') && isreal(q) && q==10);",
        "q=max(single(reshape(1:8,2,2,2)+1i),2); assert(isa(q,'single') && isequal(size(q),[2 2 2])); assert(real(q(1,1,1))==2 && imag(q(1,1,1))==0 && real(q(2,1,1))==2 && imag(q(2,1,1))==1 && real(q(2,2,2))==8 && imag(q(2,2,2))==1);",
        "q=min(single(reshape(1:8,2,2,2)+1i),2); assert(isa(q,'single') && isequal(size(q),[2 2 2])); assert(real(q(1,1,1))==1 && imag(q(1,1,1))==1 && real(q(2,1,1))==2 && imag(q(2,1,1))==0 && real(q(2,2,2))==2 && imag(q(2,2,2))==0);",
        // Item 2: ifft with 'symmetric' stored in a char variable.
        "flag='symmetric'; y=ifft([1 2+1i 3 99],flag); assert(isreal(y) && max(abs(y-[2 -1 0 0]))<1e-12);",
        "flag='symmetric'; y=ifft(single([1 2+1i 3 99]),flag); assert(isa(y,'single') && isreal(y) && max(abs(y-single([2 -1 0 0])))<1e-5);",
    ] {
        e.execute(source)
            .unwrap_or_else(|err| panic!("{source}: {err}"));
    }
}

#[test]
fn complex_single_mixed_real_single_unhandled_builtins_error() {
    let mut e = Engine::default();
    for source in [
        "conv2(single([1 2;3 4]),[1i 2])",
        "filter2(single([1 2;3 4]),[1i 2;3 4])",
        "convn(single([1 2;3 4]),[1i 2])",
    ] {
        let err = e.execute(source).expect_err(&format!(
            "{source} must error rather than return wrong values"
        ));
        assert!(
            err.contains("not supported yet"),
            "{source}: unexpected error: {err}"
        );
    }
}

#[test]
fn complex_single_indexed_assignment_preserves_double_destination() {
    let mut e = Engine::default();
    for source in [
        "A=[16777217 0]; A(2)=single(1+2i); assert(isa(A,'double')); assert(real(A(1))==16777217 && imag(A(1))==0 && real(A(2))==1 && imag(A(2))==2);",
        "A=zeros(2,2,2); A(1)=16777217; A(2,1,2)=single(1i); assert(isa(A,'double')); assert(real(A(1))==16777217 && imag(A(1))==0 && real(A(2,1,2))==0 && imag(A(2,1,2))==1);",
        "clear U; U(2)=single(1+2i); assert(isa(U,'single')); assert(real(U(2))==1 && imag(U(2))==2);",
        "clear V; V(2,1,2)=single(1i); assert(isa(V,'single')); assert(real(V(2,1,2))==0 && imag(V(2,1,2))==1);",
        "E=[]; E(2)=single(1+2i); assert(isa(E,'double')); assert(real(E(2))==1 && imag(E(2))==2);",
    ] {
        e.execute(source)
            .unwrap_or_else(|err| panic!("{source}: {err}"));
    }
}
