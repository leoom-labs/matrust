use matrust::Engine;

// ifem tool/showsolution.m:50 draws with a ROW Z (u') and column X, Y, then passes
// patch Name,Value pairs (MATLAB trisurf: "trisurf(...,Name,Value) sets patch properties").
const MESH: &str =
    "node=[0 0;1 0;1 1;0 1;0.5 0.5]; elem=[1 2 5;2 3 5;3 4 5;4 1 5]; u=[0 1 2 3 4]';";

#[test]
fn trisurf_showsolution_call_keeps_interp_face_and_edge_colors() {
    let mut e = Engine::default();
    e.execute(&format!(
        "{MESH} h = trisurf(elem, node(:,1), node(:,2), u', 'FaceColor', 'interp', 'EdgeColor', 'interp');
         assert(isequal(get(h,'FaceColor'), 'interp'));
         assert(isequal(get(h,'EdgeColor'), 'interp'));
         assert(isequal(get(h,'Faces'), elem));
         assert(isequal(get(h,'Vertices'), [node u]));
         assert(isequal(get(h,'FaceVertexCData'), u));"
    ))
    .unwrap();
}

#[test]
fn trisurf_row_and_column_z_give_equal_vertex_data() {
    let mut e = Engine::default();
    e.execute(&format!(
        "{MESH} h1 = trisurf(elem, node(:,1), node(:,2), u', 'FaceColor', 'flat');
         v1 = get(h1,'Vertices'); c1 = get(h1,'FaceVertexCData'); close all;
         h2 = trisurf(elem, node(:,1), node(:,2), u, 'FaceColor', 'flat');
         assert(isequal(v1, get(h2,'Vertices'))); assert(isequal(c1, get(h2,'FaceVertexCData')));
         assert(isequal(get(h2,'FaceColor'), 'flat'));"
    ))
    .unwrap();
}

#[test]
fn trisurf_applies_line_and_alpha_properties_like_set() {
    let mut e = Engine::default();
    e.execute(&format!(
        "{MESH} h = trisurf(elem, node(:,1), node(:,2), u, 'FaceColor', [1 0 0], 'EdgeColor', 'none', \
         'LineStyle', '--', 'FaceAlpha', 0.5, 'EdgeAlpha', 0.25);
         assert(isequal(get(h,'FaceColor'), [1 0 0])); assert(isequal(get(h,'EdgeColor'), 'none'));
         assert(isequal(get(h,'LineStyle'), '--'));
         assert(get(h,'FaceAlpha') == 0.5); assert(get(h,'EdgeAlpha') == 0.25);
         g = trisurf(elem, node(:,1), node(:,2), u, 'FaceColor', 'none');
         assert(isequal(get(g,'FaceColor'), 'none'));"
    ))
    .unwrap();
}

#[test]
fn trimesh_and_tetramesh_accept_edge_color() {
    let mut e = Engine::default();
    e.execute(&format!(
        "{MESH} h = trimesh(elem, node(:,1), node(:,2), u', 'EdgeColor', 'k');
         assert(isequal(get(h,'EdgeColor'), [0 0 0])); assert(isequal(get(h,'FaceColor'), 'none'));
         g = trimesh(elem, node(:,1), node(:,2), u, 'EdgeColor', 'interp');
         assert(isequal(get(g,'EdgeColor'), 'interp'));
         t = tetramesh([1 2 3 4], [0 0 0;1 0 0;0 1 0;0 0 1], 'FaceAlpha', 0.3, 'EdgeColor', [0 0 1]);
         assert(get(t,'FaceAlpha') == 0.3); assert(isequal(get(t,'EdgeColor'), [0 0 1]));"
    ))
    .unwrap();
}

#[test]
fn tetramesh_accepts_tetrahedron_colors() {
    let mut e = Engine::default();
    e.execute("h=tetramesh([1 2 3 4; 2 3 4 5], [0 0 0;1 0 0;0 1 0;0 0 1;1 1 1], [2;7], 'EdgeColor','k'); c=get(h,'FaceVertexCData'); assert(isequal(c,[2;2;2;2;7;7;7;7])); colormap(jet);").unwrap();
    assert!(e.execute("tetramesh([1 2 3 4],ones(4,3),[1 2]);").is_err());
}

#[test]
fn spy_draws_nonzeros_and_getframe_rejects_bad_handles() {
    let mut e = Engine::default();
    e.execute("f=figure('Position',[10 10 200 160]); h=spy(sparse([1 3],[2 1],[1 2],3,2)); assert(isequal(get(h,'XData'),[1 2])); assert(isequal(get(h,'YData'),[3 1])); assert(strcmp(get(get(gca,'XLabel'),'String'),'nz = 2'));").unwrap();
    e.execute("h=spy([0 1;2 0],8); assert(get(h,'MarkerSize')==8); spy([0 1;2 0],'rx');")
        .unwrap();
    e.execute("h=spy(eye(2),'r'); assert(strcmp(get(h,'Marker'),'.')); assert(strcmp(get(h,'LineStyle'),'none'));").unwrap();
    assert!(e.execute("spy(ones(2),-1);").is_err());
    let err = e.execute("getframe(123);").unwrap_err();
    assert!(err.contains("expected a figure or axes handle"), "{err}");
}

#[cfg(feature = "plot-export")]
#[test]
fn spy_and_getframe_capture_plot() {
    let mut e = Engine::default();
    e.execute("f=figure('Position',[10 10 200 160]); spy(sparse([1 3],[2 1],[1 2],3,2)); F(1)=getframe(f); F(2)=getframe(f); assert(isa(F(2).cdata,'uint8')); assert(isequal(size(F(2).cdata),[160 200 3])); assert(isempty(F(1).colormap));").unwrap();
    e.execute("a=getframe(gca); b=getframe; assert(isequal(size(a.cdata),size(b.cdata))); assert(size(a.cdata,1)<160 && size(a.cdata,2)<200);").unwrap();
}

#[test]
fn trisurf_rejects_odd_pairs_and_unknown_properties_without_drawing() {
    let mut e = Engine::default();
    e.execute(&format!(
        "{MESH} trisurf(elem, node(:,1), node(:,2), u); n = numel(get(gca,'Children'));"
    ))
    .unwrap();
    let err = e
        .execute("hold on; trisurf(elem, node(:,1), node(:,2), u, 'FaceColor')")
        .unwrap_err()
        .to_string();
    assert!(err.contains("Name, Value pairs"), "{err}");
    let err = e
        .execute("trisurf(elem, node(:,1), node(:,2), u, 'NoSuchProperty', 1)")
        .unwrap_err()
        .to_string();
    assert!(!err.is_empty());
    let err = e
        .execute("trisurf(elem, node(:,1), node(:,2), u, 'FaceAlpha', 2)")
        .unwrap_err()
        .to_string();
    assert!(err.contains("FaceAlpha"), "{err}");
    e.execute("assert(numel(get(gca,'Children')) == n)")
        .unwrap();
    let err = e
        .execute("trisurf(elem, node(:,1), node(:,2))")
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("Use trisurf(T,X,Y,Z) or trisurf(T,X,Y,Z,C)"),
        "{err}"
    );
}

// ifem tool/showboundary3.m:95 calls `cameratoolbar;`; MatRust has no camera toolbar.
#[test]
fn cameratoolbar_is_a_no_op() {
    let mut e = Engine::default();
    e.execute(
        "cameratoolbar; cameratoolbar('show'); cameratoolbar('hide'); cameratoolbar('SetMode','orbit');
         cameratoolbar show
         h = cameratoolbar; assert(isequal(h, [])); assert(isa(h,'double'));",
    )
    .unwrap();
}

#[test]
fn trisurf_indexed_200k_shared_grid_fits_budget_and_over_budget_errors() {
    let mut e = Engine::default();
    e.execute(
        "n = 318; [I, J] = ndgrid(1:n-1, 1:n-1); k = I(:) + (J(:) - 1) * n;
         T = [k k+1 k+n; k+1 k+n+1 k+n]; [X, Y] = meshgrid(1:n); Z = X + Y;
         h = trisurf(T, X(:), Y(:), Z(:)', 'FaceColor', 'interp', 'EdgeColor', 'interp');
         assert(isequal(size(get(h, 'Faces')), [200978 3]));
         assert(isequal(size(get(h, 'Vertices')), [101124 3]));",
    )
    .unwrap();
    let cost = e.figure.as_ref().unwrap().geometry_ledger().unwrap().cost();
    let expected_bytes = 200_978 * 3 * 8 + 101_124 * 3 * 8 + 101_124 * 8 + 2 * 101_124 * 3;
    assert_eq!(cost.general_faces(), 200_978);
    assert_eq!(cost.retained_bytes(), expected_bytes);

    // An over-budget indexed mesh still errors against the unchanged budget cap.
    let mut over = Engine::default();
    over.execute("v = (1:1000000)'; T = [1 2 3; 2 3 4];")
        .unwrap();
    let err = over
        .execute("trisurf(T, v, v, v, 'FaceColor', 'interp', 'EdgeColor', 'interp')")
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("Geometry exceeds the retained/expanded resource budget limits"),
        "{err}"
    );
}

#[test]
fn trisurf_closed_octahedron_shared_vertices() {
    use std::collections::HashMap;
    let mut vertices = vec![
        [1., 0., 0.],
        [-1., 0., 0.],
        [0., 1., 0.],
        [0., -1., 0.],
        [0., 0., 1.],
        [0., 0., -1.],
    ];
    let mut faces = vec![
        [0, 2, 4],
        [2, 1, 4],
        [1, 3, 4],
        [3, 0, 4],
        [2, 0, 5],
        [1, 2, 5],
        [3, 1, 5],
        [0, 3, 5],
    ];
    // The same connectivity also accepts a larger table with unused vertices.
    let mut unused = Engine::default();
    unused.execute("v=[1 0 0;0 1 0;0 0 1; zeros(1000,3)]; h=trisurf([1 2 3],v(:,1),v(:,2),v(:,3)); assert(size(h.Vertices,1)==1003);").unwrap();
    for level in 0..=4 {
        let v = vertices
            .iter()
            .map(|p| format!("{} {} {}", p[0], p[1], p[2]))
            .collect::<Vec<_>>()
            .join(";");
        let f = faces
            .iter()
            .map(|p| format!("{} {} {}", p[0] + 1, p[1] + 1, p[2] + 1))
            .collect::<Vec<_>>()
            .join(";");
        let mut e = Engine::default();
        e.execute(&format!("v=[{v}]; t=[{f}]; h=trisurf(t,v(:,1),v(:,2),v(:,3)); assert(isequal(get(h,'Faces'),t));"))
            .unwrap_or_else(|err| panic!("level {level}, V={}, F={}: {err}", vertices.len(), faces.len()));
        if level == 4 {
            assert_eq!((vertices.len(), faces.len()), (1026, 2048));
            break;
        }
        let mut edges = HashMap::new();
        let mut next = Vec::new();
        for [a, b, c] in faces {
            let mut midpoint = |x: usize, y: usize| {
                let key = (x.min(y), x.max(y));
                *edges.entry(key).or_insert_with(|| {
                    let p = std::array::from_fn(|i| (vertices[x][i] + vertices[y][i]) * 0.5);
                    vertices.push(p);
                    vertices.len() - 1
                })
            };
            let ab = midpoint(a, b);
            let bc = midpoint(b, c);
            let ca = midpoint(c, a);
            next.extend([[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]]);
        }
        faces = next;
    }
}
