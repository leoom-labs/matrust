//! Strings in the calls of everyday functions. The expected values follow the
//! public documentation pages of the functions; numbers and splits are checked
//! by hand or with Python.
use matrust::{Array, Engine};

fn run(code: &str) -> Engine {
    let mut e = Engine::default();
    e.execute(code)
        .unwrap_or_else(|err| panic!("{code}: {err}"));
    e
}
/// Runs `code`; every statement `assert(...)` in it has to hold.
fn holds(code: &str) {
    run(code);
}
fn refused(code: &str, words: &str) {
    let mut e = run(r#"x=["a" "b"];"#);
    let err = e.execute(code).unwrap_err();
    assert!(err.contains(words), "{code}: {err}");
    assert!(
        !err.contains("not support string arrays yet"),
        "{code}: {err}"
    );
}

#[test]
fn class_questions_answer_no_for_string_arrays() {
    for name in [
        "isnumeric",
        "islogical",
        "isstruct",
        "isfloat",
        "isinteger",
        "iscellstr",
        "is_function_handle",
        "isjava",
        "isenum",
        "isobject",
        "isdistributed",
        "iscategorical",
        "isdatetime",
        "isduration",
        "iscalendarduration",
        "istable",
        "istimetable",
        "issparse",
        "isvarname",
    ] {
        holds(&format!(
            r#"for v={{["a" "b"],strings(0,1),string(missing)}}; r={name}(v{{1}}); assert(isequal(r,false)&&islogical(r)); end; f=@{name}; assert(~f(["a";"b"]));"#
        ));
    }
    holds(
        r#"x=["a1" "b";"c" missing]; assert(isequal(isletter(x),false(2,2))); assert(isequal(ishandle(x),false(2,2))); assert(isequal(isgraphics(x),false(2,2)));"#,
    );
    holds(
        r#"r=isstrprop(["a1" "b c"],'alpha'); assert(iscell(r)&&isequal(r,{logical([1 0]),logical([1 0 1])}));"#,
    );
}

#[test]
fn comparisons_go_through_string_arrays() {
    holds(
        r#"x=["a" "B";"c" missing];
        assert(isequal(strcmp(x,"a"),logical([1 0;0 0]))); assert(isequal(strcmp('a',x),logical([1 0;0 0])));
        assert(isequal(strcmpi(x,"b"),logical([0 1;0 0])));
        assert(isequal(strcmp(x,x),logical([1 1;1 0])));
        assert(isequal(strcmp(["a" "b"],{'a','c'}),logical([1 0])));
        assert(isequal(strcmp({'a','c'},["a" "b"]),logical([1 0])));
        assert(isequal(strcmp({"a","c"},["a" "b"]),logical([1 0])));
        assert(isequal(strncmp(["abc" "abd" "x"],"abz",2),logical([1 1 0])));
        assert(isequal(strncmpi(["ABc" "abd" "x"],{'abz'},2),logical([1 1 0])));
        assert(isequal(strcmp(x,1),false(2,2))); assert(isequal(strcmp(string(missing),string(missing)),false));
        r=strcmp("a","a"); assert(r&&isscalar(r));"#,
    );
    refused(r#"strcmp(x,["a" "b" "c"])"#, "same size");
    holds(
        r#"x=["a" "b"]; assert(isequal(eq(x,"a"),x=="a")); assert(isequal(ne(x,"a"),x~="a")); assert(isequal(lt(x,"b"),x<"b"));
        assert(isequal(ge(x,'b'),x>="b")); assert(isequal(plus(x,1),["a1" "b1"])); f=@plus; assert(isequal(f("n",x),["na" "nb"]));"#,
    );
}

#[test]
fn code_and_formats_may_be_strings() {
    holds(
        r#"eval("a=1;"); assert(a==1); eval("nosuchfunction_q(1);","b=2;"); assert(b==2); evalin("base","c=3;"); assert(c==3);
        t=evalc("disp(5)"); assert(ischar(t)&&contains(t,'5')); assignin("base","d",["p" "q"]); assert(isequal(d,["p" "q"]));
        assert(isequal(sscanf("1 2 3","%f"),[1;2;3])); assert(isequal(sscanf('4,5',"%d,%d"),[4;5]));"#,
    );
    refused("eval(x)", "eval takes one text at a time");
}

#[test]
fn values_pass_through_unchanged() {
    holds(
        r#"x=["a" "b"]; assert(isequal(feval(@numel,x),2)); assert(isequal(feval('upper',x),["A" "B"])); assert(isequal(feval(@(s)s+"1",x),["a1" "b1"]));
        [p,q]=deal(x); assert(isequal(p,x)&&isequal(q,x)); assert(isequal(squeeze(x),x)); assert(isequal(transpose(x),x')); assert(isequal(ctranspose(x),["a";"b"]));
        [b,n]=shiftdim(x); assert(isequal(b,["a";"b"])&&n==1); assert(isequal(ipermute(x,[2 1]),["a";"b"]));
        c=mat2cell(["a" "b" "c"],1,[1 2]); assert(isequal(c,{"a",["b" "c"]}));"#,
    );
}

#[test]
fn string_arrays_convert() {
    holds(
        r#"c=num2cell(["a" "b";"c" missing]); assert(isequal(size(c),[2 2])&&isstring(c{1,2})&&c{2,1}=="c"&&ismissing(c{2,2}));
        c=num2cell("ab"); assert(isequal(c,{"ab"})); c=num2cell(["a" "b";"c" "d"],1); assert(isequal(c,{["a";"c"],["b";"d"]}));
        assert(isequal(hex2dec(["FF" "10"]),[255 16])); assert(isequal(hex2dec({'FF','10'}),[255;16])); assert(isequal(bin2dec(["101";"11"]),[5;3]));
        assert(isequal(base2dec(["zz" "11"],36),[1295 37])); assert(isequal(hex2num(["400921fb54442d18" "3ff"]),[pi 1]));"#,
    );
    refused(
        "int32(x)",
        "int32 takes numeric, logical or character arrays",
    );
    refused("mat2str(x)", "mat2str takes numeric or logical arrays");
}

#[test]
fn text_is_cut_string_by_string() {
    holds(
        r#"[t,r]=strtok(["one two" "three";missing "a b c"]); assert(isequal(t([1 3 4]),["one" "three" "a"])&&ismissing(t(2)));
        assert(isequal(r([1 3 4]),[" two" "" " b c"])&&ismissing(r(2))); t=strtok("a b"); assert(isstring(t)&&t=="a"); t=strtok('a b'); assert(ischar(t));
        t=strtok(["a,b" "c;d"],",;"); assert(isequal(t,["a" "c"])); t=strtok('a,b',","); assert(ischar(t)&&strcmp(t,'a'));
        [p,n,e]=fileparts(["d/f.txt" "g.m"]); assert(isequal(p,["d" ""])&&isequal(n,["f" "g"])&&isequal(e,[".txt" ".m"])); [p,n]=fileparts({'d/f.txt','g.m'}); assert(isequal(p,{'d',''})&&isequal(n,{'f','g'}));
        assert(isequal(deblank(["a  " "b"]),["a" "b"])); assert(isequal(strjust(["a " " b"],'right'),[" a" " b"])); assert(isequal(regexptranslate('escape',["a.b" "c"]),["a\.b" "c"]));
        assert(isequal(regexptranslate("wildcard","*.m"),".*\.m")); s=regexptranslate("wildcard",'*.m'); assert(ischar(s));
        k=strfind(["abab" "x"],'ab'); assert(iscell(k)&&isequal(k{1},[1 3])&&isempty(k{2}));"#,
    );
}

#[test]
fn text_is_split_and_joined_at_several_delimiters() {
    // Python: re.split('[,;]', 'a,b;c') and re.split('ab|a', 'xaby') agree.
    holds(
        r#"assert(isequal(split("a,b;c",[",",";"]),["a";"b";"c"])); assert(isequal(split("a,b;c",{',',';'}),["a";"b";"c"]));
        c=split('a,b;c',[","  ";"]); assert(iscell(c)&&isequal(c,{'a';'b';'c'}));
        assert(isequal(split("xaby",["ab" "a"]),["x";"y"])); assert(isequal(split("xaby",["a" "ab"]),["x";"by"]));
        s=strsplit("a b"); assert(isstring(s)&&isequal(s,["a" "b"])); s=strsplit("a,b;c",{',',';'}); assert(isequal(s,["a" "b" "c"]));
        s=strsplit("a,b;c",["," ";"]); assert(isequal(s,["a" "b" "c"])); s=strsplit('a,b;c',["," ";"]); assert(iscell(s)&&isequal(s,{'a','b','c'}));
        assert(isequal(strjoin(["a" "b" "c"],[", " "\n"]),"a, b\nc")); s=strjoin({'a','b','c'},{'-','+'}); assert(ischar(s)&&strcmp(s,'a-b+c'));
        assert(isequal(strjoin(["a" "b"],"-"),"a-b"));"#,
    );
    refused(
        r#"strjoin(["a" "b" "c"],["," ";" "."])"#,
        "one fewer element",
    );
    refused(r#"split("a",strings(1,0))"#, "delimiters is empty");
}

#[test]
fn paths_and_texts_are_put_together() {
    holds(
        r#"p=fullfile("d",["a" "b"]); assert(isstring(p)&&isequal(size(p),[1 2])&&endsWith(p(2),"b")&&startsWith(p(1),"d"));
        assert(isstring(fullfile("d",'f.txt'))); assert(ischar(fullfile('d','f.txt'))); assert(iscell(fullfile('d',{'a','b'})));
        assert(isequal(append(["a" "b"],"1"),["a1" "b1"])); s=append('a','b'); assert(ischar(s)&&strcmp(s,'ab')); s=append({'a','b'},'c'); assert(isequal(s,{'ac','bc'}));
        assert(ismissing(append("a",missing+"")));"#,
    );
    refused(r#"fullfile(x,["a" "b" "c"])"#, "same size");
}

#[test]
fn lists_of_names_may_be_string_arrays() {
    holds(
        r#"s=cell2struct({1;2},["p" "q"],1); assert(s.p==1&&s.q==2);
        v=validatestring("app",["apple" "banana"]); assert(isstring(v)&&v=="apple"); v=validatestring("app",{'apple','banana'}); assert(ischar(v));
        validateattributes(["a" "b"],"string",{"nonempty"}); validateattributes(3,["numeric" "char"],{'positive'});
        n=genvarname(["a b" "a b"]); assert(isstring(n)&&n(1)~=n(2)&&all(arrayfun(@isvarname,n)));"#,
    );
    refused(
        "validateattributes(x,{'numeric'},{})",
        "its type was string",
    );
}

#[test]
fn orderfields_follows_a_structure_a_list_or_positions() {
    holds(
        r#"s=struct('b',1,'C',2,'a',3); [t,p]=orderfields(s); assert(isequal(fieldnames(t),{'C';'a';'b'})&&isequal(p,[2;3;1])&&t.b==1);
        t=orderfields(s,["a" "b" "C"]); assert(isequal(fieldnames(t),{'a';'b';'C'})&&t.a==3); t=orderfields(s,{'a','b','C'}); assert(isequal(fieldnames(t),{'a';'b';'C'}));
        [t,p]=orderfields(s,struct('a',0,'C',0,'b',0)); assert(isequal(fieldnames(t),{'a';'C';'b'})&&isequal(p,[3;2;1]));
        t=orderfields(s,[3 1 2]); assert(isequal(fieldnames(t),{'a';'b';'C'})); r=orderfields([s s],[3 1 2]); assert(isequal(size(r),[1 2])&&r(2).C==2);"#,
    );
    for order in [
        r#"["a" "b"]"#,
        r#"["a" "b" "z"]"#,
        "[1 1 2]",
        "[0 1 2]",
        "struct('a',1)",
    ] {
        let mut e = run("s=struct('b',1,'C',2,'a',3);");
        let err = e.execute(&format!("orderfields(s,{order})")).unwrap_err();
        assert!(
            err.contains("every field of the structure exactly once"),
            "{order}: {err}"
        );
    }
}

#[test]
fn dates_are_read_from_string_arrays() {
    // Python: date(2024,3,1).toordinal() + 366 is 739312, a Friday.
    holds(
        r#"d=datenum(["2024-03-01" "2024-03-02"],'yyyy-mm-dd'); assert(isequal(d,[739312;739313])); v=datevec(["2024-03-01";"2024-03-02"],'yyyy-mm-dd'); assert(isequal(v(:,1:3),[2024 3 1;2024 3 2]));
        v=datevec(["2024-03-01" "2024-03-02"]); assert(isequal(v(:,3),[1;2])); assert(isequal(weekday(["2024-03-01" "2024-03-02"]),[6;7])); assert(isequal(datenum({'2024-03-01','2024-03-02'}),[739312;739313]));"#,
    );
}

#[test]
fn legends_and_labels_take_strings() {
    let e = run(
        r#"figure; plot([1 2;2 3]); lg=legend({"u","v"}); a=lg.String; lg.String=["p" "q"]; b=lg.String; legend(["r" "s"],"Location","best"); c=lg.String;
        h=xline([1 2],'--',["low" "high"]); t={h.Label}; k=xline(1.5,'-',["two" "lines"]); m=k.Label; y=yline(1,"r","one"); n=y.Label;"#,
    );
    for (name, expected) in [
        ("a", ["u", "v"]),
        ("b", ["p", "q"]),
        ("c", ["r", "s"]),
        ("t", ["low", "high"]),
    ] {
        let Array::Cell(list) = e.array(name).unwrap() else {
            panic!("{name}: expected a cell array")
        };
        for (k, expected) in expected.iter().enumerate() {
            let Array::Character(text) = list.get_linear(k).unwrap().as_ref() else {
                panic!("{name}: expected characters")
            };
            assert_eq!(
                text.to_utf8(&e.cancellation()).unwrap(),
                *expected,
                "{name}"
            );
        }
    }
    refused("plot(1:3); xline([1 2 3],'-',x)", "one label");
}

/// The drawing of the current figure.
fn drawn(code: &str) -> String {
    run(code).figure.as_ref().unwrap().svg()
}

#[test]
fn figures_show_the_names_given_as_strings() {
    let svg = drawn(r#"xline(1,'-',["upper" "lower"]);"#);
    let (upper, lower) = (svg.find(">upper</tspan>"), svg.find(">lower</tspan>"));
    assert!(upper.is_some() && upper < lower, "one label in two lines");
    let svg = drawn(r#"annotation("textbox",[.1 .1 .5 .5],"String",["first" "second"]);"#);
    assert!(svg.contains(">first</text>") && svg.contains(">second</text>"));
    for (code, axis) in [
        (r#"bar(["new" "old"],[3 5]);"#, "X"),
        (r#"barh({'new','old'},[3 5]);"#, "Y"),
        (r#"boxplot([1 2;3 4;5 9],"Labels",["new" "old"]);"#, "X"),
        (r#"boxplot([1;2;3;4],["new";"new";"old";"old"]);"#, "X"),
    ] {
        holds(&format!(
            "{code} assert(isequal(reshape(cellstr(get(gca,'{axis}TickLabel')),1,[]),{{'new','old'}})); assert(isequal(get(gca,'{axis}Tick'),[1 2]));"
        ));
        let svg = drawn(code);
        assert!(svg.contains(">new<") && svg.contains(">old<"), "{code}");
    }
    holds(
        r#"p=pie([1 2],["one" "two"]); assert(numel(p)==4); h=heatmap(["a" "b"],"x",[1 2]); assert(isequal(get(h,'ColorData'),[1 2]));"#,
    );
    refused(r#"bar(["a" "a"],[1 2])"#, "must be unique");
    refused(
        r#"boxplot([1 2;3 4],"Labels",["a" "b" "c"])"#,
        "one label per box",
    );
}

#[test]
fn symbolic_text_may_be_a_list() {
    holds(
        r#"s=str2sym(["x+1" "y^2"]); assert(isequal(size(s),[1 2])); syms x y; assert(isequal(s,[x+1 y^2])); assert(isequal(str2sym({'x';'y'}),[x;y])); assert(isequal(str2sym("x+1"),x+1));"#,
    );
}

#[test]
fn ismissing_takes_other_indicators() {
    holds(
        r#"x=["a" "n/a" missing]; assert(isequal(ismissing(x,"n/a"),logical([0 1 0]))); assert(isequal(ismissing(x,["n/a" missing]),logical([0 1 1])));
        assert(isequal(ismissing({'a','n/a'},'n/a'),logical([0 1]))); assert(isequal(ismissing([1 NaN -99],[-99 0]),logical([0 0 1])));"#,
    );
    refused(r#"ismissing(x,1)"#, "class of the input");
}

#[test]
fn refusals_say_what_the_function_takes() {
    for (call, words) in [
        ("nnz(x)", "nnz takes numeric or logical arrays, not strings"),
        ("max(x)", "max takes numeric or logical arrays, not strings"),
        ("isnan(x)", "ismissing(...) finds missing strings"),
        ("isspace(x)", "isspace takes characters or one string"),
        ("fieldnames(x)", "fieldnames takes a structure or an object"),
        ("cell2mat(x)", "num2cell(...) makes one"),
        ("nosuchfunction_q(x)", "nosuchfunction_q"),
    ] {
        refused(call, words);
    }
}

#[test]
fn a_missing_string_is_never_read_as_text() {
    for call in [
        "eval(m)",
        r#"cell2struct({1;2},["p" m],1)"#,
        r#"strsplit("a b",["," m])"#,
        "legend(m)",
    ] {
        let mut e = run("m=string(missing); plot(1:2);");
        let err = e.execute(call).unwrap_err();
        assert!(
            err.contains("missing") || err.contains("takes"),
            "{call}: {err}"
        );
    }
}

#[test]
fn a_matrix_of_strings_is_written_as_text() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("names.csv");
    let mut e = Engine::default();
    e.execute(&format!(
        "writematrix([\"a\" \"b,c\";missing \"d\"],'{}');",
        path.display()
    ))
    .unwrap();
    let text = std::fs::read_to_string(&path)
        .unwrap()
        .replace("\r\n", "\n");
    assert_eq!(text, "a,\"b,c\"\n,d\n");
}
