use matrust::Engine;

// MATLAB `switch` doc: a numeric case matches when `case_expression == switch_expression`,
// so integer, single and double values compare by value across classes. ifem getL2error.m
// switches a double `Nu` against `NE = NP2 - N`, where NP2 = max(uint32 elem2dof).
#[test]
fn switch_matches_integer_and_single_cases_by_value() {
    let mut e = Engine::default();
    e.execute(
        "Nu=3136; N=1089; NE=uint32(4225)-N; q=0;
         switch Nu, case N, q=1; case NE, q=3; end; assert(q==3);
         switch uint32(5), case 4, q=4; case 5, q=5; end; assert(q==5);
         switch int8(-2), case int16(-2), q=6; otherwise, q=0; end; assert(q==6);
         switch single(2.5), case 2.5, q=7; otherwise, q=0; end; assert(q==7);
         switch 7, case {int32(1), uint8(7)}, q=8; otherwise, q=0; end; assert(q==8);
         switch uint8(97), case 'a', q=9; otherwise, q=0; end; assert(q==9);
         switch int64(9007199254740993), case int64(9007199254740992), q=0; otherwise, q=10; end; assert(q==10);
         switch uint16(3), case 4, q=0; otherwise, q=11; end; assert(q==11);",
    )
    .unwrap();
}

#[test]
fn switch_rejects_nonscalar_integer_subject() {
    let mut e = Engine::default();
    let err = e
        .execute("switch uint8([1 2]), case 1, end")
        .unwrap_err()
        .to_string();
    assert!(err.contains("SWITCH expression must be a scalar"), "{err}");
}

// MATLAB has no 32-argument cap on function declarations (optimTraj's
// fiveLinkBiped autoGen_dynSs.m declares 36 inputs).
#[test]
fn function_with_36_inputs_is_callable() {
    let names: Vec<String> = (1..=36).map(|i| format!("a{i}")).collect();
    // 10 outputs like autoGen_dynSs; one statement still assigns at most 32.
    let outs: Vec<String> = (1..=10).map(|i| format!("o{i}")).collect();
    let body: Vec<String> = (1..=10)
        .map(|i| format!("o{i}=a{i};"))
        .chain(["o10=a36;".to_string()])
        .collect();
    let args: Vec<String> = (1..=36).map(|i| i.to_string()).collect();
    let source = format!(
        "[{outs}]=f({args}); assert(o1==1 && o10==36 && n==36);\n\
         function [{outs}]=f({names})\n{body}\nn=nargin; assignin('caller','n',n);\nend",
        outs = outs.join(","),
        args = args.join(","),
        names = names.join(","),
        body = body.join(" "),
    );
    let mut e = Engine::default();
    e.execute(&source).unwrap();
}

#[test]
fn function_declaration_still_bounds_argument_count() {
    let names: Vec<String> = (1..=4097).map(|i| format!("a{i}")).collect();
    let source = format!("function f({})\nend", names.join(","));
    let mut e = Engine::default();
    let err = e.execute(&source).unwrap_err().to_string();
    assert!(
        err.contains("A function supports at most 4096 inputs"),
        "{err}"
    );
}
