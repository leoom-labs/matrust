//! c1 core: numbers, canonical constructors (automatic simplification), ordering, hashing, bounds,
//! MATLAB display. Expected values: the SymPy 1.14 expression named in each comment (checked with
//! `tool/ref-python.sh -c '...'`); display shapes from public MATLAB doc pages (see print.rs header).

use std::collections::HashSet;

use matsym::num::{exact_root, gcd_int, root_split};
use matsym::*;

fn x() -> Expr {
    Expr::sym("x")
}
fn y() -> Expr {
    Expr::sym("y")
}
fn n(v: i64) -> Expr {
    Expr::int(v)
}
fn q(p: i64, d: i64) -> Expr {
    Expr::rational(p, d)
}
fn s(e: &Expr) -> String {
    to_matlab(e)
}
fn sqrt(e: &Expr) -> Expr {
    pow(e, &q(1, 2))
}
fn num(v: i64) -> Number {
    Number::int(v)
}

// ---------------------------------------------------------------- numbers

#[test]
fn number_rational_add() {
    // SymPy: Rational(1,2) + Rational(1,3) -> 5/6
    let r = Number::rational(1, 2)
        .unwrap()
        .add(&Number::rational(1, 3).unwrap());
    assert_eq!(r, Number::rational(5, 6).unwrap());
    assert_eq!(s(&(q(1, 2) + q(1, 3))), "5/6");
}

#[test]
fn number_complex_mul_div() {
    // SymPy: expand((3+2*I)*(1-I)) -> 5 - I; simplify((1+I)/(1-I)) -> I
    let a = Number::new(3.into(), 2.into());
    let b = Number::new(1.into(), (-1).into());
    assert_eq!(a.mul(&b), Number::new(5.into(), (-1).into()));
    let c = Number::new(1.into(), 1.into()).checked_div(&b).unwrap();
    assert_eq!(c, Number::i());
    assert_eq!(s(&(Expr::complex(3, 2) * Expr::complex(1, -1))), "5 - 1i");
}

#[test]
fn number_div_by_zero_is_none() {
    assert!(num(1).checked_div(&num(0)).is_none());
    assert!(num(0).recip().is_none());
}

#[test]
fn number_predicates() {
    assert!(num(0).is_zero() && num(1).is_one() && num(-1).is_minus_one());
    assert!(num(4).is_integer() && !Number::rational(1, 2).unwrap().is_integer());
    assert!(!Number::i().is_integer() && !Number::i().is_real());
    assert_eq!(num(-3).sign(), Some(-1));
    assert_eq!(num(0).sign(), Some(0));
    assert_eq!(Number::rational(2, 7).unwrap().sign(), Some(1));
    assert_eq!(Number::i().sign(), None);
}

#[test]
fn number_cmp_real() {
    use std::cmp::Ordering;
    let a = Number::rational(1, 3).unwrap();
    let b = Number::rational(1, 2).unwrap();
    assert_eq!(a.cmp_real(&b), Some(Ordering::Less));
    assert_eq!(b.cmp_real(&a), Some(Ordering::Greater));
    assert_eq!(a.cmp_real(&Number::i()), None);
}

#[test]
fn number_gcd() {
    // SymPy: igcd(12, 18) -> 6; igcd(-4, 0) -> 4
    assert_eq!(gcd_int(&num(12), &num(18)), Some(num(6)));
    assert_eq!(gcd_int(&num(-4), &num(0)), Some(num(4)));
    assert_eq!(gcd_int(&Number::rational(1, 2).unwrap(), &num(2)), None);
}

#[test]
fn number_integer_power() {
    // SymPy: Integer(2)**10 -> 1024; Rational(2,3)**-2 -> 9/4
    let lim = Limits::default();
    assert_eq!(num(2).pow_int(&10.into(), &lim).unwrap(), Some(num(1024)));
    let r = Number::rational(2, 3)
        .unwrap()
        .pow_int(&(-2).into(), &lim)
        .unwrap();
    assert_eq!(r, Number::rational(9, 4));
    // 0^-1 is a division by zero
    assert_eq!(num(0).pow_int(&(-1).into(), &lim).unwrap(), None);
}

#[test]
fn number_complex_power() {
    // SymPy: expand((1+I)**4) -> -4
    let r = Number::new(1.into(), 1.into())
        .pow_int(&4.into(), &Limits::default())
        .unwrap();
    assert_eq!(r, Some(num(-4)));
}

#[test]
fn number_root_tests() {
    // SymPy: integer_nthroot(27, 3) -> (3, True); integer_nthroot(28, 3) -> (3, False)
    assert_eq!(exact_root(&27u32.into(), 3), Some(3u32.into()));
    assert_eq!(exact_root(&28u32.into(), 3), None);
    // 12 = 2^2 * 3 ; 1000003^2 * 2 (prime above the trial bound, caught by the cofactor test)
    assert_eq!(
        root_split(&12u32.into(), 2, 100),
        (2u32.into(), 3u32.into())
    );
    let big = dashu_int::UBig::from(1_000_003u64 * 1_000_003u64 * 2);
    assert_eq!(root_split(&big, 2, 100), (1_000_003u32.into(), 2u32.into()));
}

#[test]
fn number_display() {
    assert_eq!(s(&q(1, 3)), "1/3");
    assert_eq!(s(&q(-1, 3)), "-1/3");
    assert_eq!(s(&Expr::complex(3, 2)), "3 + 2i");
    assert_eq!(s(&Expr::complex(3, -2)), "3 - 2i");
    assert_eq!(s(&Expr::complex(0, 2)), "2i");
    assert_eq!(s(&Expr::complex(0, -1)), "-1i");
    assert_eq!(s(&Expr::i()), "1i");
}

// ---------------------------------------------------------------- numeric folding, i

#[test]
fn fold_integers() {
    // SymPy: Integer(2) + 3 -> 5; Integer(2) * 3 - 7 -> -1
    assert_eq!(n(2) + n(3), n(5));
    assert_eq!(&(&n(2) * &n(3)) - &n(7), n(-1));
}

#[test]
fn fold_numbers_inside_sums() {
    // SymPy: x + 1 + 2 -> x + 3
    assert_eq!(s(&add_all(&[x(), n(1), n(2)])), "x + 3");
    // edge: numbers cancel -> no Num term left: x + 1 - 1 -> x
    assert_eq!(add_all(&[x(), n(1), n(-1)]), x());
}

#[test]
fn i_squared() {
    // SymPy: I**2 -> -1; I*I -> -1; I**3 -> -I
    assert_eq!(pow(&Expr::i(), &n(2)), n(-1));
    assert_eq!(Expr::i() * Expr::i(), n(-1));
    assert_eq!(s(&pow(&Expr::i(), &n(3))), "-1i");
}

#[test]
fn i_huge_power_cycles_without_bound() {
    // SymPy: I**(10**9) -> 1 ; I**(10**9 + 1) -> I
    assert_eq!(
        try_pow(&Expr::i(), &n(1_000_000_000), &Limits::default()),
        Ok(n(1))
    );
    assert_eq!(pow(&Expr::i(), &n(1_000_000_001)), Expr::i());
}

// ---------------------------------------------------------------- like terms

#[test]
fn like_terms_merge() {
    // SymPy: 2*x + 3*x -> 5*x
    assert_eq!(s(&(&(&n(2) * &x()) + &(&n(3) * &x()))), "5*x");
}

#[test]
fn like_terms_commuted_product() {
    // SymPy: x*y + y*x -> 2*x*y
    let e = &(&x() * &y()) + &(&y() * &x());
    assert_eq!(e, &n(2) * &(&x() * &y()));
    assert_eq!(s(&e), "2*x*y");
}

#[test]
fn like_terms_cancel_to_zero() {
    // SymPy: x - x -> 0 ; 2*x*y - y*x*2 -> 0
    assert_eq!(&x() - &x(), n(0));
    let t = &n(2) * &(&x() * &y());
    assert_eq!(&t - &(&(&y() * &x()) * &n(2)), n(0));
}

#[test]
fn like_terms_rational_coefficients() {
    // SymPy: x/2 + x/3 -> 5*x/6
    assert_eq!(s(&(&(&x() / &n(2)) + &(&x() / &n(3)))), "(5*x)/6");
}

// ---------------------------------------------------------------- equal bases

#[test]
fn equal_base_merge() {
    // SymPy: x*x**2 -> x**3 ; x*x -> x**2
    assert_eq!(s(&(&x() * &pow(&x(), &n(2)))), "x^3");
    assert_eq!(&x() * &x(), pow(&x(), &n(2)));
}

#[test]
fn equal_base_half_powers() {
    // SymPy: sqrt(x)*sqrt(x) -> x
    assert_eq!(&sqrt(&x()) * &sqrt(&x()), x());
}

#[test]
fn equal_base_cancel_to_one() {
    // SymPy: x**2 * x**-2 -> 1 ; x/x -> 1
    assert_eq!(&pow(&x(), &n(2)) * &pow(&x(), &n(-2)), n(1));
    assert_eq!(&x() / &x(), n(1));
}

#[test]
fn equal_base_symbolic_exponents() {
    // SymPy: x**a * x**b -> x**(a + b)
    let e = &pow(&x(), &Expr::sym("a")) * &pow(&x(), &Expr::sym("b"));
    assert_eq!(s(&e), "x^(a + b)");
}

// ---------------------------------------------------------------- powers

#[test]
fn pow_of_pow_integer() {
    // SymPy: (x**a)**2 -> x**(2*a) ; (x**3)**2 -> x**6
    assert_eq!(s(&pow(&pow(&x(), &Expr::sym("a")), &n(2))), "x^(2*a)");
    assert_eq!(pow(&pow(&x(), &n(3)), &n(2)), pow(&x(), &n(6)));
}

#[test]
fn pow_of_pow_non_integer_stays() {
    // SymPy: (x**2)**Rational(1,2) -> sqrt(x**2) (unchanged)
    assert_eq!(s(&sqrt(&pow(&x(), &n(2)))), "(x^2)^(1/2)");
    // but sqrt(x)^2 has an integer outer exponent: SymPy sqrt(x)**2 -> x
    assert_eq!(pow(&sqrt(&x()), &n(2)), x());
}

#[test]
fn pow_distributes_integer() {
    // SymPy: (2*x*y)**3 -> 8*x**3*y**3 ; (2*x)**-1 -> 1/(2*x)
    let b = &(&n(2) * &x()) * &y();
    assert_eq!(s(&pow(&b, &n(3))), "8*x^3*y^3");
    assert_eq!(s(&pow(&(&n(2) * &x()), &n(-1))), "1/(2*x)");
}

#[test]
fn pow_non_integer_does_not_distribute() {
    // SymPy: sqrt(x*y) stays sqrt(x*y)
    assert_eq!(s(&sqrt(&(&x() * &y()))), "(x*y)^(1/2)");
}

#[test]
fn pow_identities() {
    // SymPy: x**0 -> 1 ; x**1 -> x ; 1**x -> 1 ; 0**Rational(1,2) -> 0
    assert_eq!(pow(&x(), &n(0)), n(1));
    assert_eq!(pow(&x(), &n(1)), x());
    assert_eq!(pow(&n(1), &x()), n(1));
    assert_eq!(sqrt(&n(0)), n(0));
}

#[test]
fn pow_zero_exponent_edge_cases() {
    // MATLAB doubles: NaN^0 = 1, Inf^0 = 1 (SymPy: nan**0 -> 1, oo**0 -> 1)
    assert_eq!(pow(&Expr::nan(), &n(0)), n(1));
    assert_eq!(pow(&Expr::inf(), &n(0)), n(1));
}

#[test]
fn rational_power_cube_root() {
    // SymPy: Integer(8)**Rational(1,3) -> 2 ; Integer(9)**Rational(1,3) stays 3**(2/3) (we keep 9^(1/3))
    assert_eq!(pow(&n(8), &q(1, 3)), n(2));
    assert_eq!(s(&pow(&n(9), &q(1, 3))), "9^(1/3)");
}

#[test]
fn rational_power_of_fraction() {
    // SymPy: Rational(4,9)**Rational(1,2) -> 2/3
    assert_eq!(sqrt(&q(4, 9)), q(2, 3));
}

#[test]
fn rational_power_of_non_square_fraction() {
    // SymPy: sqrt(Rational(2,3)) -> sqrt(6)/3 ; sqrt(Rational(1,2)) -> sqrt(2)/2 ;
    // Rational(1,4)**Rational(1,3) -> 2**(1/3)/2
    assert_eq!(s(&sqrt(&q(2, 3))), "6^(1/2)/3");
    assert_eq!(s(&sqrt(&q(1, 2))), "2^(1/2)/2");
    assert_eq!(s(&pow(&q(1, 4), &q(1, 3))), "2^(1/3)/2");
    // SymPy: Rational(-1,2)**Rational(1,2) -> sqrt(2)*I/2
    assert_eq!(s(&sqrt(&q(-1, 2))), "(2^(1/2)*1i)/2");
}

#[test]
fn rational_power_extracts_square() {
    // SymPy: sqrt(12) -> 2*sqrt(3) ; sqrt(72) -> 6*sqrt(2)
    assert_eq!(s(&sqrt(&n(12))), "2*3^(1/2)");
    assert_eq!(s(&sqrt(&n(72))), "6*2^(1/2)");
}

#[test]
fn rational_power_large_prime() {
    // SymPy: sqrt(4*10007) -> 2*sqrt(10007) ; sqrt(2*1000003**2) -> 1000003*sqrt(2)
    assert_eq!(s(&sqrt(&n(4 * 10007))), "2*10007^(1/2)");
    assert_eq!(s(&sqrt(&n(2 * 1_000_003 * 1_000_003))), "1000003*2^(1/2)");
}

#[test]
fn rational_power_negative_base() {
    // SymPy: sqrt(-4) -> 2*I ; sqrt(-2) -> sqrt(2)*I ; Integer(-8)**Rational(1,3) -> 2*(-1)**(1/3)
    assert_eq!(sqrt(&n(-4)), Expr::complex(0, 2));
    assert_eq!(s(&sqrt(&n(-4))), "2i");
    assert_eq!(s(&sqrt(&n(-2))), "2^(1/2)*1i");
    assert_eq!(s(&pow(&n(-8), &q(1, 3))), "2*(-1)^(1/3)");
}

#[test]
fn rational_power_exponent_above_one_or_negative() {
    // SymPy: Integer(2)**Rational(3,2) -> 2*sqrt(2) ; Integer(2)**Rational(-1,2) -> sqrt(2)/2
    assert_eq!(s(&pow(&n(2), &q(3, 2))), "2*2^(1/2)");
    assert_eq!(s(&pow(&n(2), &q(-1, 2))), "2^(1/2)/2");
}

#[test]
fn sqrt2_times_sqrt2() {
    // SymPy: sqrt(2)*sqrt(2) -> 2 ; sqrt(2)*sqrt(2)*sqrt(2) -> 2*sqrt(2)
    assert_eq!(&sqrt(&n(2)) * &sqrt(&n(2)), n(2));
    let t = &(&sqrt(&n(2)) * &sqrt(&n(2))) * &sqrt(&n(2));
    assert_eq!(s(&t), "2*2^(1/2)");
}

#[test]
fn numeric_root_coefficient_stays_separate() {
    // SymPy: 2*sqrt(2) stays 2*sqrt(2) (not 2**(3/2))
    let e = &n(2) * &sqrt(&n(2));
    assert_eq!(e, pow(&n(2), &q(3, 2)));
    assert_eq!(s(&e), "2*2^(1/2)");
}

#[test]
fn e_power_is_exp() {
    // SymPy: E**x -> exp(x) ; E**1 -> E
    assert_eq!(pow(&Expr::e(), &x()), Expr::func(Func::Exp, vec![x()]));
    assert_eq!(s(&pow(&Expr::e(), &x())), "exp(x)");
    assert_eq!(s(&pow(&Expr::e(), &n(1))), "exp(1)");
    assert_eq!(s(&Expr::e()), "exp(1)");
}

// ---------------------------------------------------------------- zero, Inf, NaN

#[test]
fn zero_times_x() {
    // SymPy: 0*x -> 0 ; 0*oo -> nan
    assert_eq!(&n(0) * &x(), n(0));
    assert_eq!(&n(0) * &Expr::inf(), Expr::nan());
}

#[test]
fn inf_nan_sum_table() {
    // SymPy: oo - oo -> nan ; 2 + oo -> oo ; nan + x -> nan ; oo + oo -> oo
    let inf = Expr::inf();
    assert_eq!(&inf - &inf, Expr::nan());
    assert_eq!(&n(2) + &inf, inf);
    assert_eq!(&Expr::nan() + &x(), Expr::nan());
    assert_eq!(&inf + &inf, inf);
    assert_eq!(s(&(&Expr::neg_inf() - &n(5))), "-Inf");
}

#[test]
fn inf_plus_symbol_stays() {
    // SymPy: x + oo -> x + oo (unevaluated)
    let e = &x() + &Expr::inf();
    assert!(matches!(e.node(), Node::Add(_)));
    assert_eq!(s(&e), "x + Inf");
    assert_eq!(s(&(&x() - &Expr::inf())), "x - Inf");
}

#[test]
fn inf_nan_product_table() {
    // SymPy: -1*oo -> -oo ; oo*oo -> oo ; oo*(-2) -> -oo ; nan*x -> nan ; (-oo)*(-oo) -> oo
    let inf = Expr::inf();
    assert_eq!(-&inf, Expr::neg_inf());
    assert_eq!(&inf * &inf, inf);
    assert_eq!(&inf * &n(-2), Expr::neg_inf());
    assert_eq!(&Expr::nan() * &x(), Expr::nan());
    assert_eq!(&Expr::neg_inf() * &Expr::neg_inf(), inf);
}

#[test]
fn inf_like_terms() {
    // SymPy: x*oo - x*oo -> nan ; x*oo + x*oo -> oo*x ; 2*x*oo -> oo*x
    let xi = &x() * &Expr::inf();
    assert_eq!(&xi - &xi, Expr::nan());
    assert_eq!(&xi + &xi, xi);
    assert_eq!(&(&n(2) * &x()) * &Expr::inf(), xi);
    assert_eq!(s(&xi), "Inf*x");
}

#[test]
fn division_by_zero_table() {
    // MATLAB doubles: 1/0 = Inf, -1/0 = -Inf, 0/0 = NaN, Inf/Inf = NaN
    assert_eq!(&n(1) / &n(0), Expr::inf());
    assert_eq!(&n(-1) / &n(0), Expr::neg_inf());
    assert_eq!(&n(0) / &n(0), Expr::nan());
    assert_eq!(&Expr::inf() / &Expr::inf(), Expr::nan());
    assert_eq!(Expr::rational(3, 0), Expr::inf());
}

#[test]
fn inf_power_table() {
    // SymPy: oo**-1 -> 0 ; 2**oo -> oo ; Rational(1,2)**oo -> 0 ; (-oo)**3 -> -oo ; (-oo)**2 -> oo
    // 2**(-oo) -> 0 ; nan**2 -> nan
    assert_eq!(pow(&Expr::inf(), &n(-1)), n(0));
    assert_eq!(pow(&n(2), &Expr::inf()), Expr::inf());
    assert_eq!(pow(&q(1, 2), &Expr::inf()), n(0));
    assert_eq!(pow(&Expr::neg_inf(), &n(3)), Expr::neg_inf());
    assert_eq!(pow(&Expr::neg_inf(), &n(2)), Expr::inf());
    assert_eq!(pow(&n(2), &Expr::neg_inf()), n(0));
    assert_eq!(pow(&Expr::nan(), &n(2)), Expr::nan());
}

#[test]
fn inf_nan_display() {
    assert_eq!(s(&Expr::inf()), "Inf");
    assert_eq!(s(&Expr::neg_inf()), "-Inf");
    assert_eq!(s(&Expr::nan()), "NaN");
}

// ---------------------------------------------------------------- bounds

#[test]
fn bound_huge_exponent() {
    // 2^(10^9): exponent above Limits::max_pow_exp
    let r = try_pow(&n(2), &n(1_000_000_000), &Limits::default());
    assert_eq!(r, Err(SymError::ExponentTooLarge { limit: 100_000 }));
    assert!(r.unwrap_err().to_string().contains("100000"));
    // infallible form keeps the unevaluated power
    assert_eq!(s(&pow(&n(2), &n(1_000_000_000))), "2^1000000000");
}

#[test]
fn bound_number_bits() {
    let lim = Limits {
        max_bits: 1000,
        ..Limits::default()
    };
    assert_eq!(
        try_pow(&n(3), &n(5000), &lim),
        Err(SymError::NumberTooLarge { limit_bits: 1000 })
    );
    // trivial bases never hit the bound
    assert_eq!(try_pow(&n(-1), &n(1_000_000_001), &lim), Ok(n(-1)));
    assert_eq!(try_pow(&n(0), &n(1_000_000_000), &lim), Ok(n(0)));
}

#[test]
fn bound_symbolic_exponent_is_fine() {
    // x^(10^9) is just a tree
    assert_eq!(s(&pow(&x(), &n(1_000_000_000))), "x^1000000000");
}

fn deep_chain(depth: usize) -> Expr {
    let mut e = x();
    for _ in 0..depth {
        e = Expr::func(Func::Sin, vec![e]);
    }
    e
}

#[test]
fn deep_nesting_iterative_walks() {
    // 10^5 nested sin: build, compare, hash, order, print and drop without stack overflow.
    let a = deep_chain(100_000);
    let b = deep_chain(100_000);
    assert_eq!(a.depth(), 100_001);
    assert_eq!(a, b);
    assert_eq!(a.hash_value(), b.hash_value());
    assert_eq!(a.cmp(&b), std::cmp::Ordering::Equal);
    let c = deep_chain(99_999);
    assert_ne!(a, c);
    assert_eq!(c.cmp(&a), std::cmp::Ordering::Less);
    let text = s(&a);
    assert_eq!(text.len(), 100_000 * 5 + 1);
    assert!(text.starts_with("sin(sin(") && text.contains("(x))") && text.ends_with(")))"));
    drop(a);
    drop(b);
}

#[test]
fn deep_nesting_pow_chain_drops() {
    // ((x + 1)^2 + 1)^2 ... 10^5 levels through the canonical constructors.
    let mut e = x();
    for _ in 0..100_000 {
        e = pow(&(&e + &n(1)), &n(2));
    }
    assert!(e.depth() > 100_000);
    let t = s(&e);
    assert!(t.ends_with(" + 1)^2"));
}

#[test]
fn bound_node_count() {
    let lim = Limits {
        max_nodes: 1000,
        ..Limits::default()
    };
    let big = deep_chain(2000);
    assert_eq!(
        try_add(&big, &n(1), &lim),
        Err(SymError::TooManyNodes { limit: 1000 })
    );
    assert_eq!(
        try_mul(&big, &x(), &lim),
        Err(SymError::TooManyNodes { limit: 1000 })
    );
    assert!(try_add(&deep_chain(10), &n(1), &lim).is_ok());
}

// ---------------------------------------------------------------- order, hash, eq

#[test]
fn ordering_three_build_orders() {
    // x^2 + 2*x + 1 built in three orders -> same Expr and text (SymPy: x**2 + 2*x + 1)
    let x2 = pow(&x(), &n(2));
    let tx = &n(2) * &x();
    let a = add_all(&[x2.clone(), tx.clone(), n(1)]);
    let b = add_all(&[n(1), x2.clone(), tx.clone()]);
    let c = &(&tx + &n(1)) + &x2;
    assert_eq!(a, b);
    assert_eq!(b, c);
    assert_eq!(s(&a), "x^2 + 2*x + 1");
    assert_eq!(s(&b), s(&c));
}

#[test]
fn ordering_products_commute() {
    let a = Expr::sym("a");
    let b = Expr::sym("b");
    let c = Expr::sym("c");
    let p1 = &(&a * &b) * &c;
    let p2 = &(&c * &a) * &b;
    let p3 = &b * &(&c * &a);
    assert_eq!(p1, p2);
    assert_eq!(p2, p3);
    assert_eq!(s(&p3), "a*b*c");
}

#[test]
fn hash_eq_consistency() {
    let e1 = &(&x() * &y()) + &n(3);
    let e2 = &n(3) + &(&y() * &x());
    assert_eq!(e1, e2);
    assert_eq!(e1.hash_value(), e2.hash_value());
    let mut set = HashSet::new();
    set.insert(e1.clone());
    set.insert(e2.clone());
    set.insert(&x() + &y());
    assert_eq!(set.len(), 2);
    assert!(set.contains(&(&n(3) + &(&x() * &y()))));
    assert_ne!(x(), y());
    assert_ne!(Expr::sym("x").hash_value(), Expr::sym("y").hash_value());
}

#[test]
fn total_order_is_consistent() {
    let mut v = vec![
        x(),
        n(2),
        Expr::pi(),
        &x() + &n(1),
        pow(&x(), &n(2)),
        Expr::call("sin", vec![x()]),
        &n(2) * &y(),
        q(1, 3),
    ];
    let mut w = v.clone();
    w.reverse();
    v.sort();
    w.sort();
    assert_eq!(v, w);
    for i in 0..v.len() {
        for j in 0..v.len() {
            assert_eq!(v[i].cmp(&v[j]) == std::cmp::Ordering::Equal, v[i] == v[j]);
            assert_eq!(v[i].cmp(&v[j]), v[j].cmp(&v[i]).reverse());
        }
    }
}

#[test]
fn hand_built_degenerate_nodes_do_not_panic() {
    assert_eq!(s(&Expr::from_node(Node::Add(vec![]))), "0");
    assert_eq!(s(&Expr::from_node(Node::Mul(vec![]))), "1");
    assert_eq!(s(&Expr::from_node(Node::Mul(vec![n(2)]))), "2");
}

#[test]
fn order_same_for_shallow_and_deep_paths() {
    // Trees deeper than the recursive fast path must order exactly like shallow ones would.
    let wrap = |mut e: Expr, k: usize| {
        for _ in 0..k {
            e = Expr::call("f", vec![e]);
        }
        e
    };
    for k in [1usize, 23, 24, 25, 40] {
        let a = wrap(&x() + &n(1), k);
        let b = wrap(&x() + &n(2), k);
        let c = wrap(pow(&x(), &n(2)), k);
        assert_eq!(a.cmp(&b), std::cmp::Ordering::Less, "{k}");
        assert_eq!(b.cmp(&a), std::cmp::Ordering::Greater, "{k}");
        // Pow sorts before Add (kind order) at any depth
        assert_eq!(c.cmp(&a), std::cmp::Ordering::Less, "{k}");
    }
}

#[test]
fn func_names_round_trip() {
    for name in [
        "sin",
        "acsch",
        "exp",
        "log",
        "nchoosek",
        "heaviside",
        "dirac",
        "fix",
    ] {
        let f = Func::from_name(name);
        assert!(!f.is_named(), "{name}");
        assert_eq!(f.name(), name);
    }
    assert_eq!(Func::from_name("f"), Func::Named("f".into()));
    assert_eq!(Func::from_name("sqrt"), Func::Named("sqrt".into()));
}

// ---------------------------------------------------------------- printer shapes

#[test]
fn print_quadratic() {
    // SymPy: (x+1)**2 expanded -> x**2 + 2*x + 1
    let e = add_all(&[n(1), &n(2) * &x(), pow(&x(), &n(2))]);
    assert_eq!(s(&e), "x^2 + 2*x + 1");
}

#[test]
fn print_two_variable_square() {
    // SymPy: expand((x+y)**2) -> x**2 + 2*x*y + y**2
    let e = add_all(&[pow(&y(), &n(2)), &(&n(2) * &x()) * &y(), pow(&x(), &n(2))]);
    assert_eq!(s(&e), "x^2 + 2*x*y + y^2");
}

#[test]
fn print_negative_terms_use_minus() {
    assert_eq!(s(&(&x() - &n(1))), "x - 1");
    let e = &pow(&x(), &n(2)) - &(&(&n(2) * &x()) * &y());
    assert_eq!(s(&e), "x^2 - 2*x*y");
    assert_eq!(s(&(&n(1) - &x())), "1 - x");
    assert_eq!(s(&(&-&x() - &n(1))), "- x - 1");
    assert_eq!(s(&(&x() - &q(1, 3))), "x - 1/3");
}

#[test]
fn print_quotients() {
    assert_eq!(s(&(&x() / &n(2))), "x/2");
    assert_eq!(s(&-&x()), "-x");
    assert_eq!(s(&(&(&n(2) * &x()) / &n(3))), "(2*x)/3");
    assert_eq!(s(&(&pow(&x(), &n(2)) / &n(2))), "x^2/2");
    assert_eq!(s(&(&n(1) / &(&x() + &n(1)))), "1/(x + 1)");
    assert_eq!(s(&(&n(-1) / &(&x() + &n(1)))), "-1/(x + 1)");
    assert_eq!(s(&pow(&x(), &n(-2))), "1/x^2");
    assert_eq!(s(&(&x() / &(&n(2) * &y()))), "x/(2*y)");
    assert_eq!(s(&(&-&x() / &n(2))), "-x/2");
    assert_eq!(s(&(&(&n(-2) * &x()) / &n(3))), "-(2*x)/3");
}

#[test]
fn print_powers() {
    assert_eq!(s(&sqrt(&n(2))), "2^(1/2)");
    assert_eq!(s(&sqrt(&x())), "x^(1/2)");
    assert_eq!(s(&pow(&(&x() + &n(1)), &n(2))), "(x + 1)^2");
    assert_eq!(s(&pow(&x(), &(&y() + &n(1)))), "x^(y + 1)");
    assert_eq!(s(&pow(&x(), &q(-1, 2))), "1/x^(1/2)");
    assert_eq!(s(&pow(&x(), &y())), "x^y");
}

#[test]
fn print_constants() {
    assert_eq!(s(&(&Expr::pi() / &n(2))), "pi/2");
    assert_eq!(s(&(&(&n(3) * &Expr::pi()) / &n(4))), "(3*pi)/4");
    assert_eq!(s(&Expr::func(Func::Exp, vec![x()])), "exp(x)");
}

#[test]
fn print_functions() {
    let sin = Expr::call("sin", vec![x()]);
    assert_eq!(s(&pow(&sin, &n(2))), "sin(x)^2");
    assert_eq!(s(&Expr::call("f", vec![x()])), "f(x)");
    assert_eq!(
        s(&Expr::call(
            "nchoosek",
            vec![Expr::sym("n"), Expr::sym("k")]
        )),
        "nchoosek(n, k)"
    );
}

#[test]
fn print_products() {
    assert_eq!(
        s(&mul_all(&[Expr::sym("c"), Expr::sym("b"), Expr::sym("a")])),
        "a*b*c"
    );
    assert_eq!(s(&(&x() * &pow(&y(), &n(2)))), "x*y^2");
    assert_eq!(s(&(&x() * &Expr::i())), "x*1i");
    assert_eq!(s(&(&-&n(1) * &(&x() + &n(1)))), "-(x + 1)");
    // pure imaginary coefficients: sign and denominator like real ones, `|p|i` last
    assert_eq!(s(&(&x() * &Expr::complex(0, 2))), "x*2i");
    assert_eq!(s(&(&x() / &Expr::complex(0, 2))), "-(x*1i)/2");
    assert_eq!(s(&(&y() + &(&x() / &Expr::complex(0, 2)))), "y - (x*1i)/2");
    assert_eq!(s(&(&x() * &Expr::complex(3, 2))), "x*(3 + 2i)");
}

#[test]
fn print_relations_and_logic() {
    assert_eq!(s(&Expr::rel(RelOp::Eq, &x(), &n(1))), "x == 1");
    assert_eq!(s(&Expr::rel(RelOp::Lt, &x(), &n(2))), "x < 2");
    let a = Expr::rel(RelOp::Lt, &x(), &n(2));
    let b = Expr::rel(RelOp::Gt, &y(), &n(1));
    assert_eq!(
        s(&Expr::logic(LogicOp::And, vec![a.clone(), b])),
        "x < 2 & y > 1"
    );
    assert_eq!(s(&Expr::logic(LogicOp::Not, vec![a])), "~(x < 2)");
    assert_eq!(s(&Expr::boolean(true)), "symtrue");
}

#[test]
fn print_term_order_nonpolynomial_after() {
    // degree first; sin(x) and exp(x) (degree 0, non-polynomial) after x
    let sin = Expr::call("sin", vec![x()]);
    let ex = pow(&Expr::e(), &x());
    assert_eq!(s(&add_all(&[sin.clone(), x()])), "x + sin(x)");
    assert_eq!(s(&add_all(&[ex, pow(&x(), &n(2))])), "x^2 + exp(x)");
    assert_eq!(s(&add_all(&[n(3), sin, x()])), "x + sin(x) + 3");
    let cos2 = pow(&Expr::call("cos", vec![x()]), &n(2));
    let sin2 = pow(&Expr::call("sin", vec![x()]), &n(2));
    assert_eq!(s(&(&sin2 + &cos2)), "cos(x)^2 + sin(x)^2");
}

#[test]
fn print_complex_terms_in_sums() {
    assert_eq!(s(&(&x() + &Expr::complex(3, 2))), "x + 3 + 2i");
    assert_eq!(s(&(&x() + &Expr::complex(-3, 2))), "x - 3 + 2i");
}

#[test]
fn print_reverse_variable_order() {
    // ties by variable name: a before b at equal degree
    let e = add_all(&[Expr::sym("b"), Expr::sym("a")]);
    assert_eq!(s(&e), "a + b");
    let e = add_all(&[x(), pow(&x(), &n(3)), pow(&y(), &n(2))]);
    assert_eq!(s(&e), "x^3 + y^2 + x");
}

// ---------------------------------------------------------------- c1 review fixes

#[test]
fn gcd_of_two_zeros_is_zero() {
    // SymPy: gcd(0, 0) -> 0
    assert_eq!(gcd_int(&num(0), &num(0)), Some(num(0)));
    assert_eq!(gcd_int(&num(0), &num(-6)), Some(num(6)));
}

#[test]
fn merged_unit_coefficient_on_sum_key_flattens() {
    // SymPy: 2*(x + y) - (x + y) + x -> 2*x + y
    let xy = add(&x(), &y());
    let r = add_all(&[mul(&n(2), &xy), mul(&n(-1), &xy), x()]);
    if let Node::Add(v) = r.node() {
        assert!(
            v.iter().all(|t| !matches!(t.node(), Node::Add(_))),
            "nested Add: {}",
            s(&r)
        );
    }
    assert_eq!(s(&r), "2*x + y");
}

#[test]
fn merged_power_regroups_with_new_base() {
    // SymPy: x * sqrt(x**2) * sqrt(x**2) -> x**3
    let r = sqrt(&pow(&x(), &n(2)));
    assert_eq!(mul_all(&[x(), r.clone(), r.clone()]), pow(&x(), &n(3)));
    assert_eq!(mul(&mul(&x(), &r), &r), pow(&x(), &n(3)));
}

#[test]
fn inf_plus_imaginary_keeps_imaginary_part() {
    // MATLAB doubles: Inf + 1i = Inf + 1i (the real Inf does not absorb the imaginary part)
    assert_eq!(s(&add(&Expr::inf(), &Expr::i())), "Inf + 1i");
    assert_eq!(s(&add(&Expr::inf(), &n(3))), "Inf");
}

#[test]
fn children_of_pow_and_rel() {
    let p = pow(&x(), &n(2));
    let c: Vec<&Expr> = p.node().children().collect();
    assert_eq!(c, vec![&x(), &n(2)]);
    let r = Expr::rel(RelOp::Eq, &x(), &y());
    assert_eq!(r.node().children().count(), 2);
}
