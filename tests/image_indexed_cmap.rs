//! cmpermute, cmunique, imapprox and rgbplot.
//! Expected values: bash tool/ref-python.sh tool/refs/image/image_indexed_cmap.py
//! (NumPy fancy indexing for cmpermute, numpy.unique(axis=0, return_inverse=True)
//! for cmunique, NumPy argmin nearest colour for imapprox with a map). The random
//! cmpermute form and the n/tol forms of imapprox are checked by invariants
//! (ind2rgb round trip, reproducibility after rng(0), documented error bounds).
//! rgbplot colours: the documented red, green and blue ([1 0 0], [0 1 0], [0 0 1]).
use matrust::Engine;

const MAP6: &str = "[0 0 0;1 0 0;0 1 0;0 0 1;1 1 0;0.5 0.5 0.5]";
const X45: &str = "[1 2 3 4 5;6 1 2 3 4;5 6 1 2 3;4 5 6 1 2]";
const MAPD: &str = "[1 0 0;0 0 1;0 1 0;0.5 0.5 0.5;0 0 1;1 1 1;1 0 0;0 1 0;0.25 0 1]";
const XD: &str = "[1 2 3 7;8 5 1 4;6 6 2 3]";
const RGB: &str = "uint8(cat(3,[255 0 255 10;0 255 10 0;255 10 0 255],[0 0 0 20;0 0 20 128;0 20 0 0],[0 255 0 30;255 0 30 64;0 30 255 0]))";
const GRAY: &str = "uint16([0 65535 300;300 0 1000;65535 1000 300])";
const BIG: &str = "cat(3,mod(K*5,289)/288,(288-K)/288,mod(K*7,289)/288)";
const INMAP: &str = "[0 0 0;1 1 1;1 0 0;0 0.6 0.6]";

fn engine() -> Engine {
    let mut e = Engine::default();
    e.execute(&format!(
        "map = {MAP6}; X = {X45}; mapd = {MAPD}; XD = {XD}; RGB = {RGB}; G = {GRAY}; K = reshape(0:288,17,17); BIG = {BIG}; inmap = {INMAP};"
    ))
    .unwrap();
    e
}
fn eval(e: &mut Engine, source: &str) -> Vec<f64> {
    e.execute(&format!("zz__ = double({source});"))
        .unwrap_or_else(|err| panic!("{source}\n{err}"));
    e.variables["zz__"].data().to_vec()
}
fn run(e: &mut Engine, source: &str) {
    e.execute(source)
        .unwrap_or_else(|err| panic!("{source}\n{err}"));
}
fn truth(e: &mut Engine, source: &str) -> bool {
    run(e, &format!("zt__ = {source};"));
    eval(e, "all(logical(zt__(:)))") == [1.]
}
fn class(e: &mut Engine, source: &str) -> String {
    e.execute(&format!("zz__ = double(class({source}));"))
        .unwrap();
    e.variables["zz__"]
        .data()
        .iter()
        .map(|&c| char::from_u32(c as u32).unwrap())
        .collect()
}
fn close(actual: &[f64], expected: &[f64], tolerance: f64) {
    assert_eq!(actual.len(), expected.len(), "{actual:?}");
    for (i, (&x, &y)) in actual.iter().zip(expected).enumerate() {
        assert!(
            (x - y).abs() <= tolerance,
            "at {i}: got {x:.17}, expected {y:.17}"
        );
    }
}
fn error(source: &str) -> String {
    let mut e = engine();
    e.execute(source).unwrap_err()
}

#[test]
fn cmpermute_index_form_matches_numpy_indexing() {
    let mut e = engine();
    run(&mut e, "[Y, m2] = cmpermute(X, map, [4 6 1 3 2 5]);");
    close(&eval(&mut e, "Y"), CMPERMUTE_Y, 0.);
    close(&eval(&mut e, "m2"), CMPERMUTE_MAP, 0.);
    assert_eq!(class(&mut e, "Y"), "double");
    assert_eq!(eval(&mut e, "size(m2)"), [6., 3.]);
    // Zero-based uint8 input keeps its class.
    run(
        &mut e,
        "[Y8, m8] = cmpermute(uint8(X - 1), map, [4;6;1;3;2;5]);",
    );
    close(&eval(&mut e, "Y8"), CMPERMUTE_Y_UINT8, 0.);
    close(&eval(&mut e, "m8"), CMPERMUTE_MAP, 0.);
    assert_eq!(class(&mut e, "Y8"), "uint8");
    // The image is unchanged.
    assert!(truth(&mut e, "isequal(ind2rgb(Y, m2), ind2rgb(X, map))"));
    assert!(truth(&mut e, "isequal(ind2rgb(Y8, m8), ind2rgb(X, map))"));
    // One output.
    close(
        &eval(&mut e, "cmpermute(X, map, [4 6 1 3 2 5])"),
        CMPERMUTE_Y,
        0.,
    );
}

#[test]
fn cmpermute_random_form_is_consistent_and_reproducible() {
    let mut e = engine();
    run(
        &mut e,
        "rng(0); [Y1, m1] = cmpermute(X, map); rng(0); [Y2, m2] = cmpermute(X, map); [Y3, m3] = cmpermute(X, map);",
    );
    assert!(truth(&mut e, "isequal(ind2rgb(Y1, m1), ind2rgb(X, map))"));
    assert!(truth(&mut e, "isequal(sortrows(m1), sortrows(map))"));
    assert!(truth(&mut e, "isequal(Y1, Y2) && isequal(m1, m2)"));
    assert!(truth(&mut e, "isequal(ind2rgb(Y3, m3), ind2rgb(X, map))"));
    // The order comes from randperm on the same stream.
    run(&mut e, "rng(0); p = randperm(6);");
    assert!(truth(&mut e, "isequal(m1, map(p, :))"));
}

#[test]
fn cmunique_indexed_matches_numpy_unique_rows() {
    let mut e = engine();
    run(&mut e, "[Y, m] = cmunique(XD, mapd);");
    close(&eval(&mut e, "Y"), CMUNIQUE_XMAP_Y, 0.);
    close(&eval(&mut e, "m"), CMUNIQUE_XMAP_MAP, 0.);
    assert_eq!(class(&mut e, "Y"), "uint8");
    // Duplicates (rows 1/7, 3/8) merge and unused row 9 is dropped.
    assert_eq!(eval(&mut e, "size(m)"), [5., 3.]);
    assert!(truth(&mut e, "isequal(ind2rgb(Y, m), ind2rgb(XD, mapd))"));
    // Zero-based uint8 X gives the same result.
    run(&mut e, "[Y8, m8] = cmunique(uint8(XD - 1), mapd);");
    assert!(truth(&mut e, "isequal(Y8, Y) && isequal(m8, m)"));
}

#[test]
fn cmunique_truecolor_and_grayscale_match_numpy_unique() {
    let mut e = engine();
    run(&mut e, "[Y, m] = cmunique(RGB);");
    close(&eval(&mut e, "Y"), CMUNIQUE_RGB_Y, 0.);
    close(&eval(&mut e, "m"), CMUNIQUE_RGB_MAP, 1e-15);
    assert_eq!(class(&mut e, "Y"), "uint8");
    assert_eq!(class(&mut e, "m"), "double");
    assert!(truth(
        &mut e,
        "max(max(max(abs(ind2rgb(Y, m) - im2double(RGB))))) < 1e-15"
    ));
    run(&mut e, "[Yg, mg] = cmunique(G);");
    close(&eval(&mut e, "Yg"), CMUNIQUE_GRAY_Y, 0.);
    close(&eval(&mut e, "mg"), CMUNIQUE_GRAY_MAP, 1e-15);
    // More than 256 colours: one-based double indices.
    run(&mut e, "[Yb, mb] = cmunique(BIG);");
    assert_eq!(class(&mut e, "Yb"), "double");
    assert_eq!(eval(&mut e, "size(mb)"), [289., 3.]);
    close(&eval(&mut e, "Yb"), CMUNIQUE_BIG_Y, 0.);
    assert!(truth(&mut e, "isequal(ind2rgb(Yb, mb), BIG)"));
    assert!(truth(&mut e, "issorted(mb, 'rows')"));
}

#[test]
fn imapprox_map_form_matches_numpy_nearest_colour() {
    let mut e = engine();
    run(&mut e, "[Y, m] = imapprox(X, map, inmap, 'nodither');");
    close(&eval(&mut e, "Y"), IMAPPROX_INMAP_Y, 0.);
    assert!(truth(&mut e, "isequal(m, inmap)"));
    assert_eq!(class(&mut e, "Y"), "uint8");
    // The image's own colormap reproduces it exactly, dithered or not.
    run(
        &mut e,
        "[Y1, m1] = imapprox(X, map, map); [Y2, m2] = imapprox(X, map, map, 'nodither');",
    );
    assert!(truth(
        &mut e,
        "isequal(double(Y1) + 1, X) && isequal(m1, map)"
    ));
    assert!(truth(
        &mut e,
        "isequal(double(Y2) + 1, X) && isequal(m2, map)"
    ));
}

#[test]
fn imapprox_count_and_tolerance_round_trip_errors_are_bounded() {
    let mut e = engine();
    // n at least the number of distinct colours: exact.
    run(&mut e, "[Y, m] = imapprox(X, map, 6);");
    assert!(truth(&mut e, "isequal(ind2rgb(Y, m), ind2rgb(X, map))"));
    // Fewer colours: at most n entries, every pixel within the RGB cube diagonal.
    run(
        &mut e,
        "[Y, m] = imapprox(X, map, 3, 'nodither'); D = ind2rgb(Y, m) - ind2rgb(X, map);",
    );
    assert!(eval(&mut e, "size(m, 1)")[0] <= 3.);
    assert!(eval(&mut e, "max(sqrt(sum(D.^2, 3)), [], 'all')")[0] < 3f64.sqrt());
    // Uniform quantization, tol = 0.5: levels 0, 0.5, 1 -> error <= 0.25 per channel.
    run(
        &mut e,
        "[Y, m] = imapprox(X, map, 0.5, 'nodither'); D = ind2rgb(Y, m) - ind2rgb(X, map);",
    );
    assert!(eval(&mut e, "max(abs(D), [], 'all')")[0] <= 0.25 + 1e-12);
    assert!(eval(&mut e, "size(m, 1)")[0] <= 27.);
    // One output.
    assert_eq!(eval(&mut e, "size(imapprox(X, map, 2))"), [4., 5.]);
}

#[test]
fn rgbplot_draws_three_lines_in_red_green_blue() {
    let mut e = engine();
    run(
        &mut e,
        "figure; cm = [0 0.5 1;0.25 0.5 0.75;1 0 0.5]; rgbplot(cm); c = get(gca, 'Children');",
    );
    assert_eq!(eval(&mut e, "numel(c)"), [3.]);
    // Children list the newest object first: blue, green, red.
    let colours = [[0., 0., 1.], [0., 1., 0.], [1., 0., 0.]];
    for (k, colour) in colours.iter().enumerate() {
        let i = k + 1;
        assert!(truth(
            &mut e,
            &format!("strcmp(get(c({i}), 'Type'), 'line')")
        ));
        close(&eval(&mut e, &format!("get(c({i}), 'Color')")), colour, 0.);
        close(
            &eval(&mut e, &format!("get(c({i}), 'XData')")),
            &[1., 2., 3.],
            0.,
        );
        let col = 3 - k;
        assert!(truth(
            &mut e,
            &format!("isequal(get(c({i}), 'YData'), cm(:, {col})')")
        ));
    }
}

#[test]
fn indexed_colormap_errors() {
    assert!(error("rgbplot(ones(3, 2))").contains("M-by-3"));
    assert!(error("rgbplot(ones(3, 3, 2))").contains("M-by-3"));
    assert!(error("rgbplot({1, 2, 3})").contains("M-by-3"));
    let message = error("h = rgbplot(gray(4));");
    assert!(message.contains("does not return a value"), "{message}");
    assert!(error("rgbplot()").contains("rgbplot"));
    assert!(error("cmpermute(X, map, [1 2 3])").contains("one entry per colormap row"));
    assert!(error("cmpermute(X, map, [1 1 2 3 4 5])").contains("permutation"));
    assert!(error("cmpermute(X, map, [0 1 2 3 4 5])").contains("permutation"));
    assert!(error("cmpermute(X + 1, map, 1:6)").contains("not a valid row"));
    assert!(error("cmpermute(X)").contains("not enough"));
    assert!(error("cmpermute(X, [1 0])").contains("c-by-3"));
    assert!(error("cmpermute(X, [2 0 0;0 0 0])").contains("[0, 1]"));
    assert!(error("[a, b, c] = cmpermute(X, map);").contains("too many output"));
    assert!(error("cmunique(X, map, 1)").contains("too many input"));
    assert!(error("cmunique(X - 1, map)").contains("not a valid row"));
    assert!(error("cmunique(int32(X))").contains("int32"));
    assert!(error("cmunique([0 2])").contains("[0, 1]"));
    assert!(error("cmunique(ones(2, 2, 2))").contains("truecolor"));
    assert!(error("imapprox(X, map)").contains("not enough"));
    assert!(error("imapprox(X, map, 2, 'fast')").contains("dither"));
    assert!(error("imapprox(X * 2, map, 2)").contains("not a valid row"));
}

const CMPERMUTE_Y: &[f64] = &[
    3., 2., 6., 1., 5., 3., 2., 6., 4., 5., 3., 2., 1., 4., 5., 3., 6., 1., 4., 5.,
];
const CMPERMUTE_MAP: &[f64] = &[
    0., 0.5, 0., 0., 1., 1., 0., 0.5, 0., 1., 0., 1., 1., 0.5, 0., 0., 0., 0.,
];
const CMPERMUTE_Y_UINT8: &[f64] = &[
    2., 1., 5., 0., 4., 2., 1., 5., 3., 4., 2., 1., 0., 3., 4., 2., 5., 0., 3., 4.,
];
const CMUNIQUE_XMAP_Y: &[f64] = &[3., 1., 4., 0., 0., 4., 1., 3., 0., 3., 2., 1.];
const CMUNIQUE_XMAP_MAP: &[f64] = &[
    0., 0., 0.5, 1., 1., 0., 1., 0.5, 0., 1., 1., 0., 0.5, 0., 1.,
];
const CMUNIQUE_RGB_Y: &[f64] = &[3., 0., 3., 0., 3., 2., 3., 2., 0., 2., 1., 3.];
const CMUNIQUE_RGB_MAP: &[f64] = &[
    0.,
    0.,
    0.0392156862745098,
    1.,
    0.,
    0.5019607843137255,
    0.0784313725490196,
    0.,
    1.,
    0.25098039215686274,
    0.11764705882352941,
    0.,
];
const CMUNIQUE_GRAY_Y: &[f64] = &[0., 1., 3., 3., 0., 2., 1., 2., 1.];
const CMUNIQUE_GRAY_MAP: &[f64] = &[
    0.,
    0.004577706569008927,
    0.015259021896696421,
    1.,
    0.,
    0.004577706569008927,
    0.015259021896696421,
    1.,
    0.,
    0.004577706569008927,
    0.015259021896696421,
    1.,
];
const CMUNIQUE_BIG_Y: &[f64] = &[
    1., 6., 11., 16., 21., 26., 31., 36., 41., 46., 51., 56., 61., 66., 71., 76., 81., 86., 91.,
    96., 101., 106., 111., 116., 121., 126., 131., 136., 141., 146., 151., 156., 161., 166., 171.,
    176., 181., 186., 191., 196., 201., 206., 211., 216., 221., 226., 231., 236., 241., 246., 251.,
    256., 261., 266., 271., 276., 281., 286., 2., 7., 12., 17., 22., 27., 32., 37., 42., 47., 52.,
    57., 62., 67., 72., 77., 82., 87., 92., 97., 102., 107., 112., 117., 122., 127., 132., 137.,
    142., 147., 152., 157., 162., 167., 172., 177., 182., 187., 192., 197., 202., 207., 212., 217.,
    222., 227., 232., 237., 242., 247., 252., 257., 262., 267., 272., 277., 282., 287., 3., 8.,
    13., 18., 23., 28., 33., 38., 43., 48., 53., 58., 63., 68., 73., 78., 83., 88., 93., 98., 103.,
    108., 113., 118., 123., 128., 133., 138., 143., 148., 153., 158., 163., 168., 173., 178., 183.,
    188., 193., 198., 203., 208., 213., 218., 223., 228., 233., 238., 243., 248., 253., 258., 263.,
    268., 273., 278., 283., 288., 4., 9., 14., 19., 24., 29., 34., 39., 44., 49., 54., 59., 64.,
    69., 74., 79., 84., 89., 94., 99., 104., 109., 114., 119., 124., 129., 134., 139., 144., 149.,
    154., 159., 164., 169., 174., 179., 184., 189., 194., 199., 204., 209., 214., 219., 224., 229.,
    234., 239., 244., 249., 254., 259., 264., 269., 274., 279., 284., 289., 5., 10., 15., 20., 25.,
    30., 35., 40., 45., 50., 55., 60., 65., 70., 75., 80., 85., 90., 95., 100., 105., 110., 115.,
    120., 125., 130., 135., 140., 145., 150., 155., 160., 165., 170., 175., 180., 185., 190., 195.,
    200., 205., 210., 215., 220., 225., 230., 235., 240., 245., 250., 255., 260., 265., 270., 275.,
    280., 285.,
];
const IMAPPROX_INMAP_Y: &[f64] = &[
    0., 3., 1., 3., 2., 0., 3., 1., 3., 2., 0., 3., 3., 3., 2., 0., 1., 3., 3., 2.,
];
