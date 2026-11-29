use matrust::Engine;

// MATLAB: a field assignment to a 0x0 double [] makes it a 1x1 struct. ifem
// fem/mfemoption.m starts `option.elemType = 'RT0'` on an `option = []` default.
#[test]
fn field_assignment_on_empty_double_makes_struct() {
    let mut e = Engine::default();
    e.execute(
        "o = mfemopt([]); assert(isstruct(o) && strcmp(o.elemType,'RT0') && o.maxIt==4);
         x = []; x.a.b = 3; assert(isstruct(x) && x.a.b==3);
         y = []; y(2).f = 1; assert(isequal(size(y),[1 2]) && isempty(y(1).f) && y(2).f==1);
         s = setfield([], 'g', 5); assert(isstruct(s) && s.g==5);
         s = setfield([], 'a', 'b', 7); assert(s.a.b==7);
         function option = mfemopt(option)
         if ~isfield(option,'elemType'), option.elemType = 'RT0'; end
         if ~isfield(option,'maxIt'), option.maxIt = 4; end
         end",
    )
    .unwrap();
}

#[test]
fn field_assignment_on_nonempty_numeric_still_errors() {
    for src in [
        "x = int8([1 2]); x.f = 1;",
        "x = 5; x.f = 1;",
        "x = zeros(1,0); x.f = 1;",
    ] {
        let mut e = Engine::default();
        let err = e.execute(src).unwrap_err().to_string();
        assert!(
            err.contains("Scalar structure required for this assignment"),
            "{src}: {err}"
        );
    }
}

// MATLAB: brace assignment to [] or an undefined variable makes a cell, also the
// nested `X{k}(i,j) = v` form, and an index past the end grows the cell.
// gpstuff gp/gp_g.m:272 `DKffc{inp}(ind_Ddim==0,ind_Ddim==0) = DKffa{inp};` (DKffc undefined).
#[test]
fn brace_assignment_on_empty_or_undefined_makes_cell() {
    let mut e = Engine::default();
    e.execute(
        "z = []; z{2} = 5; assert(iscell(z) && isequal(size(z),[1 2]) && z{2}==5 && isempty(z{1}));
         w = []; w{1}(2,2) = 4; assert(iscell(w) && isequal(w{1},[0 0;0 4]));
         v = []; v{2}.f = 3; assert(iscell(v) && isequal(size(v),[1 2]) && v{2}.f==3);
         u{3}(2) = 7; assert(iscell(u) && isequal(size(u),[1 3]) && isequal(u{3},[0 7]));
         c = {1}; c{3}(2) = 5; assert(isequal(size(c),[1 3]) && isequal(c{3},[0 5]) && c{1}==1);
         c = {1}; c{2,2}.f = 6; assert(isequal(size(c),[2 2]) && c{2,2}.f==6);
         c = {1}; c{1}(2) = 5; assert(isequal(c{1},[1 5]));
         e1 = []; e1{1} = []; assert(iscell(e1) && isequal(size(e1),[1 1]) && isempty(e1{1}));
         s.c = []; s.c{2} = 1; assert(iscell(s.c) && s.c{2}==1);
         a = {eye(2), 2*eye(2)}; m = logical([1 1 0]);
         for inp = 1:2, D{inp}(m,m) = a{inp}; end
         assert(isequal(size(D),[1 2]) && isequal(D{2}, 2*eye(2)));",
    )
    .unwrap();
}

#[test]
fn brace_assignment_on_nonempty_numeric_still_errors() {
    let mut e = Engine::default();
    let err = e.execute("x = 5; x{1} = 1;").unwrap_err().to_string();
    assert!(
        err.contains("Curly assignment requires a cell array"),
        "{err}"
    );
    let mut e = Engine::default();
    let err = e.execute("x = 5; x{1}(2) = 1;").unwrap_err().to_string();
    assert!(
        err.contains("Cell contents reference from a non-cell array object"),
        "{err}"
    );
}

// MATLAB text(x,y,C) with vector x,y and a char matrix C: one text object per row.
// ifem tool/findelem.m:77 passes int2str(range) for a column range.
#[test]
fn text_char_matrix_makes_one_object_per_row() {
    let mut e = Engine::default();
    e.execute(
        "figure('Visible','off');
         t = text([1;2;3], [1;1;1], int2str((1:3)'), 'Fontsize', 12, 'FontWeight', 'bold', 'Color', 'k');
         assert(isequal(size(t), [3 1]));
         assert(strcmp(get(t(1),'String'),'1') && strcmp(get(t(2),'String'),'2') && strcmp(get(t(3),'String'),'3'));
         assert(strcmp(get(t(3),'FontWeight'),'bold') && get(t(2),'FontSize')==12);
         p = get(t(3),'Position'); assert(p(1)==3 && p(2)==1);
         t2 = text([1 2], 0, string({'a','b'})); assert(numel(t2)==2 && strcmp(get(t2(2),'String'),'b'));
         t3 = text(0.5, [1 2 3], ['ab';'cd';'ef']); assert(numel(t3)==3 && strcmp(get(t3(2),'String'),'cd'));
         p = get(t3(3),'Position'); assert(p(1)==0.5 && p(2)==3);",
    )
    .unwrap();
}

#[test]
fn text_char_matrix_row_count_mismatch_errors() {
    let mut e = Engine::default();
    let err = e
        .execute("figure('Visible','off'); text([1 2 3], [1 2 3], ['ab';'cd'])")
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("one character row or string per point"),
        "{err}"
    );
}
