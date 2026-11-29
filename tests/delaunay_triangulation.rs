//! The unit square and its centre give four triangles. Their circumcentres
//! are the four side midpoints, which bound the central Voronoi cell.
use matrust::{
    Array, Engine, Matrix,
    plot::{LinePattern, PlotKind},
};

const SQUARE: &str = "p=[0 0; 1 0; 1 1; 0 1; 0.5 0.5]; x=p(:,1); y=p(:,2);";

fn eval(e: &mut Engine, script: &str) {
    e.execute(script)
        .unwrap_or_else(|error| panic!("{script}: {error}"));
}

fn matrix(e: &Engine, name: &str) -> Matrix {
    match e.array(name) {
        Some(Array::Numeric(m)) => m,
        other => panic!("{name}: expected a numeric matrix, found {other:?}"),
    }
}

#[test]
fn delaunay_triangulation_properties_and_indexing() {
    let mut e = Engine::default();
    eval(&mut e, SQUARE);
    eval(
        &mut e,
        "
        dt = delaunayTriangulation(p);
        from_vectors = delaunayTriangulation(x.', y);
        assert(strcmp(class(dt), 'delaunayTriangulation'));
        assert(isobject(dt) && isa(dt, 'triangulation') && ~isa(dt, 'handle'));
        assert(isprop(dt, 'Points') && ~isprop(dt, 'Missing'));
        assert(isequal(dt.Points, p) && isempty(dt.Constraints));
        t = dt.ConnectivityList;
        assert(isequal(sortrows(sort(t,2)), [1 2 5; 1 4 5; 2 3 5; 3 4 5]));
        assert(isequal(sortrows(sort(from_vectors.ConnectivityList,2)), sortrows(sort(t,2))));
        assert(isequal(dt(2:end, [3 1]), t(2:end, [3 1])));
        assert(isequal(dt.ConnectivityList(1,:), dt(1,:)));
        assert(isequal(dt(:), t(:)));
        assert(isequal(size(dt), [4 3]) && size(dt,2)==3 && size(dt,3)==1);
        [r,c,z] = size(dt); assert(isequal([r c z], [4 3 1]));
        s = struct('Option',dt); assert(isequal(s.Option(:,2), t(:,2)));
        copy = dt; q = copy.Points; q(1,1) = 10;
        assert(isequal(copy.Points, p));
        duplicates = delaunayTriangulation([p(1,:); p; p(3,:)]);
        assert(isequal(duplicates.Points, p));
        assert(isequal(sortrows(sort(duplicates.ConnectivityList,2)), sortrows(sort(t,2))));
    ",
    );
    for (source, expected) in [
        ("copy.Points = [1 2]", "read-only"),
        ("dt(1,1) = 2", "Indexed assignment"),
        ("delaunayTriangulation(zeros(4,4))", "N-by-2 or N-by-3"),
        ("delaunayTriangulation([1 Inf; 2 3])", "finite"),
        ("delaunayTriangulation([0 1], [0 1 0])", "same number"),
        ("delaunayTriangulation(zeros(200001,2))", "200000"),
    ] {
        let error = e.execute(source).unwrap_err();
        assert!(error.contains(expected), "{source}: {error}");
    }
}

#[test]
fn delaunay_triangulation_queries_use_connectivity_ids_and_vertex_order() {
    let mut e = Engine::default();
    eval(&mut e, SQUARE);
    eval(
        &mut e,
        "
        dt = delaunayTriangulation(p);
        t = dt.ConnectivityList;
        q = [.5 .125; .875 .5; 3 3; .5 .5; .25 .25; .5 0; NaN 0];
        [id,b] = pointLocation(dt, q);
        assert(isequaln(id, pointLocation(dt, q)));
        [dotid,dotb] = dt.pointLocation(q);
        assert(isequaln(id,dotid) && isequaln(b,dotb));
        assert(isequal(size(id), [7 1]) && isequal(size(b), [7 3]));
        assert(isnan(id(3)) && all(isnan(b(3,:))) && isnan(id(7)));
        assert(isequal(sort(t(id(1),:)), [1 2 5]));
        assert(isequal(sort(t(id(2),:)), [2 3 5]));
        assert(isequal(sort(b(1,:)), [.25 .375 .375]));
        assert(isequal(sort(b(2,:)), [.25 .375 .375]));
        assert(id(4) == size(t,1) && isequal(sort(b(4,:)), [0 0 1]));
        assert(id(5) == max(find(any(t==1,2))) && isequal(sort(b(5,:)), [0 .5 .5]));
        assert(isequal(sort(t(id(6),:)), [1 2 5]) && isequal(sort(b(6,:)), [0 .5 .5]));
        assert(isequal(b(1,:)*p(t(id(1),:),:), q(1,:)));
        assert(isequal(b(2,:)*p(t(id(2),:),:), q(2,:)));
        [v,d] = nearestNeighbor(dt, [.125 .25; .5 .5; 2 2; .5 0; NaN 0]);
        assert(isequaln(v,[1;5;3;1;NaN]));
        assert(max(abs(d(1:4) - [sqrt(5)/8;0;sqrt(2);.5])) < 1e-14 && isnan(d(5)));
        assert(nearestNeighbor(dt, [.5 .5]) == 5);
        [empty_id,empty_b] = pointLocation(dt, zeros(0,2));
        assert(isequal(size(empty_id), [0 1]) && isequal(size(empty_b), [0 3]));
        line_dt = delaunayTriangulation([0 0; 1 0; 2 0]);
        assert(isequal(size(line_dt), [0 3]) && isnan(pointLocation(line_dt, [1 0])));
        assert(nearestNeighbor(line_dt, [1 0]) == 2);
    ",
    );
}

#[test]
fn delaunay_triangulation_edges_neighbors_and_hull() {
    let mut e = Engine::default();
    eval(&mut e, SQUARE);
    eval(
        &mut e,
        "
        dt = delaunayTriangulation(p);
        t = dt.ConnectivityList;
        es = edges(dt);
        assert(isequal(sortrows(sort(es,2)), [1 2; 1 4; 1 5; 2 3; 2 5; 3 4; 3 5; 4 5]));
        n = neighbors(dt);
        [h,a] = convexHull(dt);
        assert(isequal(h, [1;2;3;4;1]) && a==1);
        [h2,a2] = dt.convexHull();
        assert(isequal(h,h2) && a==a2);
        % A collinear vertex on the boundary also belongs to the hull cycle.
        h3 = convexHull(delaunayTriangulation([p; .5 0]));
        assert(isequal(h3, [1;6;2;3;4;1]));
    ",
    );
    let (t, n) = (matrix(&e, "t"), matrix(&e, "n"));
    assert_eq!((n.rows(), n.cols()), (4, 3));
    for i in 0..4 {
        for j in 0..3 {
            let across = n.get(i, j);
            let edge = [t.get(i, (j + 1) % 3), t.get(i, (j + 2) % 3)];
            if edge.contains(&5.) {
                assert!(across.is_finite());
                let other = across as usize - 1;
                assert_ne!(i, other);
                let slot = (0..3).find(|&k| !edge.contains(&t.get(other, k))).unwrap();
                assert_eq!(n.get(other, slot), (i + 1) as f64);
                assert!(edge.contains(&t.get(other, (slot + 1) % 3)));
                assert!(edge.contains(&t.get(other, (slot + 2) % 3)));
            } else {
                assert!(across.is_nan());
            }
        }
    }
}

fn segment_set(segments: impl IntoIterator<Item = [[f64; 2]; 2]>) -> Vec<[[i32; 2]; 2]> {
    let mut segments: Vec<_> = segments
        .into_iter()
        .map(|segment| {
            let mut segment = segment.map(|p| {
                p.map(|v| {
                    assert!(v.is_finite() && v * 2. == (v * 2.).round(), "{v}");
                    (v * 2.) as i32
                })
            });
            segment.sort_unstable();
            segment
        })
        .collect();
    segments.sort_unstable();
    segments
}

#[test]
fn delaunay_triangulation_voronoi_finite_edges_and_plot() {
    let mut e = Engine::default();
    eval(&mut e, SQUARE);
    eval(
        &mut e,
        "[vx,vy]=voronoi(x,y); [v,c]=voronoin(p);
        assert(all(isinf(v(1,:))) && isequal(size(c), [5 1]));
        assert(isequal(sortrows(v(c{5},:)), [0 .5; .5 0; .5 1; 1 .5]));
        assert(any(c{1}==1) && any(c{2}==1) && any(c{3}==1) && any(c{4}==1));
    ",
    );
    assert!(e.figure.is_none());
    let (vx, vy) = (matrix(&e, "vx"), matrix(&e, "vy"));
    assert_eq!((vx.rows(), vx.cols(), vy.rows(), vy.cols()), (2, 4, 2, 4));
    // Doubled coordinates make the set comparison exact and independent of order.
    let expected = vec![
        [[0, 1], [1, 0]],
        [[0, 1], [1, 2]],
        [[1, 0], [2, 1]],
        [[1, 2], [2, 1]],
    ];
    assert_eq!(
        segment_set((0..4).map(|j| [0, 1].map(|i| [vx.get(i, j), vy.get(i, j)]))),
        expected
    );
    eval(&mut e, "voronoi(x,y);");
    let figure = e.figure.as_ref().unwrap();
    assert_eq!(figure.series.len(), 2);
    assert_eq!(figure.series[0].kind, PlotKind::Line);
    assert!(figure.series[0].markers);
    assert_eq!(figure.series[0].points.len(), 5);
    let path = &figure.series[1];
    assert_eq!(path.kind, PlotKind::Line);
    assert_eq!(path.pattern, LinePattern::Solid);
    assert_eq!(path.points.len(), 12);
    let (segments, remainder) = path.points.dense().unwrap().as_chunks::<3>();
    assert!(remainder.is_empty());
    assert_eq!(
        segment_set(segments.iter().map(|chunk| {
            assert!(chunk[2].iter().all(|x| x.is_nan()));
            [chunk[0], chunk[1]]
        })),
        expected
    );
    eval(&mut e, "hold on; h=voronoi(x,y); assert(numel(h)==2);");
    let figure = e.figure.as_ref().unwrap();
    assert_eq!(figure.series.len(), 4);
    assert!(figure.hold);
}

#[test]
fn delaunay_triangulation_voronoi_skips_cocircular_diagonals_and_hull_rays() {
    let mut e = Engine::default();
    eval(
        &mut e,
        "
        [vx,vy] = voronoi([0 1 1 0], [0 0 1 1]);
        assert(isequal(size(vx), [2 0]) && isequal(size(vy), [2 0]));
        [tx,ty] = voronoi([0 1 0], [0 0 1]);
        assert(isequal(size(tx), [2 0]) && isequal(size(ty), [2 0]));
        voronoi([0 1 1 0], [0 0 1 1]);
    ",
    );
    assert_eq!(e.figure.as_ref().unwrap().series[0].points.len(), 4);
}

#[test]
fn delaunay_triangulation_ordered_grid_reuses_retired_triangles() {
    let mut e = Engine::default();
    eval(
        &mut e,
        "
        [x,y] = meshgrid(1:100);
        dt = delaunayTriangulation(x(:), y(:));
        assert(isequal(size(dt), [19602 3]));
        [h,a] = convexHull(dt);
        assert(length(h)==397 && a==9801);
        [vx,vy] = voronoi(x(:),y(:));
        assert(isequal(size(vx), [2 19404]) && isequal(size(vy), [2 19404]));
    ",
    );
}

/// An interior point splits an asymmetric triangle into three faces; the
/// attachments are the ConnectivityList rows that contain each vertex.
#[test]
fn delaunay_triangulation_vertex_attachments_follow_connectivity_rows() {
    let mut e = Engine::default();
    eval(
        &mut e,
        "
        dt = delaunayTriangulation([0 0; 4 0; 1 3; 1.5 1]);
        t = dt.ConnectivityList;
        C = vertexAttachments(dt);
        assert(iscell(C) && isequal(size(C), [4 1]) && isequal(size(t), [3 3]));
        assert(isequal(C, dt.vertexAttachments()));
        assert(numel(C{4}) == 3 && numel(C{1}) == 2);
        for v = 1:4
            assert(isequal(C{v}, find(any(t == v, 2)).'));
        end
        joined = [C{4} C{1}];
        rows = t(joined, :);
    ",
    );
    let t = matrix(&e, "t");
    let joined = matrix(&e, "joined");
    let rows = matrix(&e, "rows");
    // Independent oracle: scan the stored rows for each vertex.
    let attached = |v: f64| -> Vec<f64> {
        (0..t.rows())
            .filter(|&i| (0..3).any(|k| t.get(i, k) == v))
            .map(|i| (i + 1) as f64)
            .collect()
    };
    for v in 1..=4 {
        let Some(Array::Cell(c)) = e.array("C") else {
            panic!("C is not a cell")
        };
        let Array::Numeric(m) = c.get_linear(v - 1).unwrap().as_ref() else {
            panic!("C{{{v}}} is not numeric")
        };
        assert_eq!(m.rows(), 1);
        let ids: Vec<f64> = (0..m.cols()).map(|j| m.get(0, j)).collect();
        assert_eq!(ids, attached(v as f64), "vertex {v}");
        let expected = if v == 4 { 3 } else { 2 };
        assert_eq!(ids.len(), expected, "vertex {v}");
    }
    let mut expected = attached(4.);
    expected.extend(attached(1.));
    assert_eq!((joined.rows(), joined.cols()), (1, 5));
    let ids: Vec<f64> = (0..5).map(|j| joined.get(0, j)).collect();
    assert_eq!(ids, expected);
    // Both faces at vertex 1 also touch vertex 4, so they occur twice.
    for id in attached(1.) {
        assert_eq!(ids.iter().filter(|&&x| x == id).count(), 2);
    }
    assert_eq!((rows.rows(), rows.cols()), (5, 3));
    for (r, id) in ids.iter().enumerate() {
        for k in 0..3 {
            assert_eq!(rows.get(r, k), t.get(*id as usize - 1, k));
        }
    }
    let error = e.execute("vertexAttachments(dt, 1)").unwrap_err();
    assert!(error.contains("not supported"), "{error}");
}
#[test]
fn explicit_boundary_and_circumcenters() {
    let mut e = Engine::default();
    // Unit square split along its diagonal; centers and radii follow directly
    // from the perpendicular bisectors of the right triangles.
    e.execute("tr=triangulation([1 2 3;1 3 4],[0 0;1 0;1 1;0 1]); [f,p]=freeBoundary(tr); assert(isequal(size(f),[4 2])); assert(isequal(p,[0 0;1 0;1 1;0 1])); assert(all(f(:,2)==f([2:4 1],1))); [c,r]=circumcenter(tr,1); assert(norm(c-[0.5 0.5])<1e-12); assert(abs(r-sqrt(0.5))<1e-12); dt=delaunayTriangulation([0 0;1 0;1 1;0 1]); [fd,pd]=freeBoundary(dt); assert(size(fd,1)==4 && size(pd,1)==4);").unwrap();
    e.execute("tr3=triangulation([1 2 3 4],[0 0 0;1 0 0;0 1 0;0 0 1]); [c3,r3]=circumcenter(tr3); assert(norm(c3-[.5 .5 .5])<1e-12); assert(abs(r3-sqrt(3)/2)<1e-12); f3=freeBoundary(tr3); assert(isequal(size(f3),[4 3]));").unwrap();
    assert!(e.execute("circumcenter(tr,99);").is_err());
    assert!(e.execute("freeBoundary(tr,1);").is_err());
    assert!(e.execute("circumcenter([0 0;1 0;0 1],[1 2 3]);").is_err());
}

fn orient3d_pos(a: [f64; 3], b: [f64; 3], c: [f64; 3], d: [f64; 3]) -> f64 {
    let c3 = |p: [f64; 3]| robust::Coord3D {
        x: p[0],
        y: p[1],
        z: p[2],
    };
    -robust::orient3d(c3(a), c3(b), c3(c), c3(d))
}

fn insphere_pos(a: [f64; 3], b: [f64; 3], c: [f64; 3], d: [f64; 3], e: [f64; 3]) -> f64 {
    let c3 = |p: [f64; 3]| robust::Coord3D {
        x: p[0],
        y: p[1],
        z: p[2],
    };
    -robust::insphere(c3(a), c3(b), c3(c), c3(d), c3(e))
}

#[test]
fn delaunay3_random_500_empty_circumsphere_and_volume() {
    let mut e = Engine::default();
    eval(
        &mut e,
        "
        rng(42);
        P = rand(500, 3);
        dt = delaunayTriangulation(P);
        T = dt.ConnectivityList;
        [~, Vhull] = convhulln(P);
        [K, Vdt] = convexHull(dt);
        [F, Pf] = freeBoundary(dt);
        assert(isequal(size(dt), [size(T, 1), 4]));
        assert(isequal(dt.Points, P));
        assert(size(K, 2) == 3 && size(F, 2) == 3 && size(Pf, 2) == 3);
        assert(abs(Vdt - Vhull) <= 1e-12 * Vhull);
        T_fn = delaunay(P);
        T_xyz = delaunay(P(:,1), P(:,2), P(:,3));
        T_n = delaunayn(P);
        assert(isequal(size(T_fn), size(T)) && isequal(size(T_xyz), size(T)) && isequal(size(T_n), size(T)));
    ",
    );
    let p = matrix(&e, "P");
    let t = matrix(&e, "T");
    let vhull = matrix(&e, "Vhull").get(0, 0);
    let pts: Vec<[f64; 3]> = (0..p.rows())
        .map(|i| [p.get(i, 0), p.get(i, 1), p.get(i, 2)])
        .collect();
    assert!(t.rows() > 500, "expected > 500 tets, got {}", t.rows());
    let mut total_vol6 = 0.0;
    for r in 0..t.rows() {
        let idx = [0, 1, 2, 3].map(|c| t.get(r, c) as usize - 1);
        let [a, b, c, d] = idx.map(|i| pts[i]);
        let vol6 = orient3d_pos(a, b, c, d);
        assert!(vol6 > 0.0, "tet {r} has non-positive 6*vol = {vol6}");
        total_vol6 += vol6;
        for (q_idx, &q) in pts.iter().enumerate() {
            if idx.contains(&q_idx) {
                continue;
            }
            let s = insphere_pos(a, b, c, d, q);
            assert!(
                s <= 0.0,
                "tet {r} violates empty circumsphere for point {q_idx}: insphere = {s}"
            );
        }
    }
    let total_vol = total_vol6 / 6.0;
    assert!(
        (total_vol - vhull).abs() <= 1e-12 * vhull,
        "total_vol={total_vol}, vhull={vhull}"
    );
}

#[test]
fn delaunay3_degenerate_grid_duplicates_and_coplanar() {
    let mut e = Engine::default();
    eval(
        &mut e,
        "
        [X, Y, Z] = ndgrid(0:2, 0:2, 0:2);
        P = [X(:), Y(:), Z(:)];
        dt = delaunayTriangulation(P);
        T = dt.ConnectivityList;
        assert(size(P, 1) == 27 && size(T, 2) == 4 && size(T, 1) > 0);
        [~, V] = convexHull(dt);
        assert(abs(V - 8) < 1e-12);
    ",
    );
    let p = matrix(&e, "P");
    let t = matrix(&e, "T");
    let pts: Vec<[f64; 3]> = (0..p.rows())
        .map(|i| [p.get(i, 0), p.get(i, 1), p.get(i, 2)])
        .collect();
    let mut vol6_sum = 0.0;
    for r in 0..t.rows() {
        let idx = [0, 1, 2, 3].map(|c| t.get(r, c) as usize - 1);
        let [a, b, c, d] = idx.map(|i| pts[i]);
        let v6 = orient3d_pos(a, b, c, d);
        assert!(v6 > 0.0, "grid tet {r} has non-positive 6*vol = {v6}");
        vol6_sum += v6;
        for (q_idx, &q) in pts.iter().enumerate() {
            if !idx.contains(&q_idx) {
                assert!(
                    insphere_pos(a, b, c, d, q) <= 0.0,
                    "grid tet {r} violates empty circumsphere for {q_idx}"
                );
            }
        }
    }
    assert!(
        (vol6_sum / 6.0 - 8.0).abs() < 1e-12,
        "vol = {}",
        vol6_sum / 6.0
    );

    // Duplicates -> warning + unique Points in first-occurrence order.
    eval(
        &mut e,
        "
        lastwarn('');
        Pdup = [0 0 0; 1 0 0; 0 1 0; 0 0 1; 1 0 0; 0 0 0];
        dt_dup = delaunayTriangulation(Pdup);
        [wmsg, wid] = lastwarn();
        assert(strcmp(wid, 'MATLAB:delaunayTriangulation:DupPtsWarnId'));
        assert(strcmp(wmsg, 'Duplicate data points have been detected and removed.'));
        assert(isequal(dt_dup.Points, Pdup(1:4, :)));
        assert(isequal(size(dt_dup.ConnectivityList), [1 4]));
    ",
    );

    // Coplanar input -> empty ConnectivityList and NaN pointLocation.
    eval(
        &mut e,
        "
        dt_flat = delaunayTriangulation([0 0 0; 1 0 0; 0 1 0; 1 1 0]);
        assert(isequal(size(dt_flat.ConnectivityList), [0 4]));
        assert(isnan(pointLocation(dt_flat, [0.25 0.25 0])));
    ",
    );
}

#[test]
#[allow(clippy::needless_range_loop)]
fn delaunay3_nearest_neighbor_and_point_location() {
    let mut e = Engine::default();
    eval(
        &mut e,
        "
        rng(7);
        P = rand(120, 3);
        Q = rand(200, 3) * 1.4 - 0.2;
        dt = delaunayTriangulation(P);
        [nn_id, nn_d] = dt.nearestNeighbor(Q);
        [pl_id, pl_b] = dt.pointLocation(Q);
        T = dt.ConnectivityList;
        [out_id, out_b] = dt.pointLocation([5 5 5; -2 -2 -2; NaN 0 0]);
        assert(all(isnan(out_id)) && all(isnan(out_b(:))));
    ",
    );
    let p = matrix(&e, "P");
    let q = matrix(&e, "Q");
    let t = matrix(&e, "T");
    let nn_id = matrix(&e, "nn_id");
    let nn_d = matrix(&e, "nn_d");
    let pl_id = matrix(&e, "pl_id");
    let pl_b = matrix(&e, "pl_b");

    // Verify nearestNeighbor against brute force on all 200 queries.
    for i in 0..q.rows() {
        let qp = [q.get(i, 0), q.get(i, 1), q.get(i, 2)];
        let mut best_idx = 0usize;
        let mut best_d2 = f64::INFINITY;
        for j in 0..p.rows() {
            let dx = p.get(j, 0) - qp[0];
            let dy = p.get(j, 1) - qp[1];
            let dz = p.get(j, 2) - qp[2];
            let d2 = dx * dx + dy * dy + dz * dz;
            if d2 < best_d2 {
                best_d2 = d2;
                best_idx = j;
            }
        }
        assert_eq!(nn_id.get(i, 0) as usize, best_idx + 1, "query {i}");
        assert!(
            (nn_d.get(i, 0) - best_d2.sqrt()).abs() < 1e-13,
            "query {i} dist"
        );
    }

    // Verify pointLocation barycentric reconstruction for all located points.
    let mut inside_count = 0usize;
    let mut outside_count = 0usize;
    for i in 0..q.rows() {
        let id = pl_id.get(i, 0);
        if id.is_nan() {
            outside_count += 1;
            for c in 0..4 {
                assert!(pl_b.get(i, c).is_nan());
            }
            continue;
        }
        inside_count += 1;
        let tid = id as usize - 1;
        let mut sum_b = 0.0;
        let mut recon = [0.0; 3];
        for c in 0..4 {
            let w = pl_b.get(i, c);
            assert!((-1e-12..=1.0 + 1e-12).contains(&w), "query {i} bary {w}");
            sum_b += w;
            let v = t.get(tid, c) as usize - 1;
            for a in 0..3 {
                recon[a] += w * p.get(v, a);
            }
        }
        assert!((sum_b - 1.0).abs() < 1e-12);
        for a in 0..3 {
            assert!((recon[a] - q.get(i, a)).abs() < 1e-12);
        }
    }
    assert!(inside_count > 30 && outside_count > 30);
}
