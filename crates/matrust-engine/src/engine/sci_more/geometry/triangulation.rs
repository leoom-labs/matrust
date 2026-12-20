//! The immutable 2-D and 3-D triangulation object and finite dual edges for voronoi.
use super::delaunay3::{Delaunay3, KdTree3, P3, first_occurrences3};
use super::{
    Delaunay, P, Tri, circumcenter, connectivity, connectivity4, first_occurrences, incircle,
    orient,
};
use super::{MAX_POINTS, sc2_num, triangle_order_key};
use crate::engine::objects::{self, ObjExtMethod, ObjectState};
use crate::engine::{Engine, Execution, Value};
use crate::{Array, CellArray, LogicalMatrix, Matrix, Result};
use std::sync::{Arc, OnceLock};

pub(in crate::engine) const CLASS: &str = "delaunayTriangulation";
pub(in crate::engine) const PROPERTIES: [&str; 3] = ["Points", "ConnectivityList", "Constraints"];
pub(in crate::engine) const METHODS: [&str; 8] = [
    "pointLocation",
    "nearestNeighbor",
    "edges",
    "neighbors",
    "convexHull",
    "vertexAttachments",
    "freeBoundary",
    "circumcenter",
];

pub(in crate::engine) fn has_multiple_outputs(name: &str) -> bool {
    matches!(
        name,
        "pointLocation" | "nearestNeighbor" | "convexHull" | "freeBoundary" | "circumcenter"
    )
}

pub(in crate::engine) fn method_outputs(
    engine: &mut Engine,
    receiver: &Value,
    name: &str,
    args: &[crate::syntax::Expr],
    count: usize,
    out: &mut Execution,
) -> Result<Option<Vec<Value>>> {
    if count > 1
        && has_multiple_outputs(name)
        && let Some(dt) = triangulation_value(engine, receiver)
    {
        let args = engine.function_arguments(args, None, out)?;
        let values = dt.call(engine, name, &args, count)?;
        engine.charge_function_outputs(&values)?;
        return Ok(Some(values));
    }
    Ok(None)
}

pub(in crate::engine) struct Triangulation {
    explicit: bool,
    pub(in crate::engine) points: Matrix,
    pub(in crate::engine) connectivity: Matrix,
    mesh: Option<Delaunay>,
    mesh3: Option<Delaunay3>,
    kdtree3: OnceLock<KdTree3>,
    real_count: usize,
    last_incident: Vec<usize>,
}

const DUP_PTS_WARN_ID: &str = "MATLAB:delaunayTriangulation:DupPtsWarnId";
const DUP_PTS_WARN_MSG: &str = "Duplicate data points have been detected and removed.";

impl Triangulation {
    pub(in crate::engine) fn explicit(e: &mut Engine, args: &[Value]) -> Result<Self> {
        let [t, p] = args else {
            return Err("triangulation: expected connectivity and points".into());
        };
        let connectivity = real_coordinates(e, "triangulation", t)?;
        let points = real_coordinates(e, "triangulation", p)?;
        if !matches!(points.cols(), 2 | 3)
            || connectivity.cols() != points.cols() + 1
            || points.rows() > MAX_POINTS
            || connectivity.rows() > MAX_POINTS * 6
        {
            return Err(
                "triangulation: expected triangles in 2-D or tetrahedra in 3-D within size limits"
                    .into(),
            );
        }
        for &v in connectivity.data() {
            if !v.is_finite() || v.fract() != 0. || v < 1. || v > points.rows() as f64 {
                return Err("triangulation: invalid vertex index".into());
            }
        }
        if points.data().iter().any(|v| !v.is_finite()) {
            return Err("triangulation: points must be finite".into());
        }
        Ok(Self {
            explicit: true,
            real_count: connectivity.rows(),
            points,
            connectivity,
            mesh: None,
            mesh3: None,
            kdtree3: OnceLock::new(),
            last_incident: Vec::new(),
        })
    }
    pub(in crate::engine) fn new(
        e: &mut Engine,
        args: &[Value],
        out: &mut Execution,
    ) -> Result<Self> {
        let points = match args {
            [] => Matrix::filled(0, 2, 0.)?,
            [p] => points_matrix_2or3(e, CLASS, p)?,
            [x, y] => coordinate_vectors(e, CLASS, x, y)?,
            [x, y, z] => coordinate_vectors3(e, CLASS, x, y, z)?,
            _ => return Err(format!("{CLASS}: expected P, (x, y), or (x, y, z)")),
        };
        if points.cols() == 3 {
            return Self::new_3d(e, points, out);
        }
        let sites = finite_sites(e, CLASS, &points)?;
        let (unique, _) = first_occurrences(&sites);
        let (points, sites, order) = if unique.len() == sites.len() {
            (points, sites, unique)
        } else {
            emit_dup_warning(e, out)?;
            let sites: Vec<_> = unique.into_iter().map(|i| sites[i]).collect();
            let data = (0..2).flat_map(|axis| sites.iter().map(move |p| p[axis]));
            let points = Matrix::from_column_vec(sites.len(), 2, data.collect())?;
            let order = (0..sites.len()).collect();
            (points, sites, order)
        };
        let mesh = build(e, sites, &order)?;
        let (mesh, real_count) = match mesh {
            Some(d) => {
                let (d, count) = compact(e, d)?;
                (Some(d), count)
            }
            None => (None, 0),
        };
        let real = mesh.as_ref().map_or(&[][..], |d| &d.tris[..real_count]);
        let connectivity = connectivity(real_count, real.iter().map(|t| t.v))?;
        // Shared edges and vertices select the largest incident triangle ID.
        let mut last_incident = vec![0; points.rows()];
        for (id, tri) in real.iter().enumerate() {
            e.sc2_poll(id)?;
            for i in tri.v {
                last_incident[i] = id;
            }
        }
        Ok(Self {
            explicit: false,
            points,
            connectivity,
            mesh,
            mesh3: None,
            kdtree3: OnceLock::new(),
            real_count,
            last_incident,
        })
    }

    fn new_3d(e: &mut Engine, points: Matrix, out: &mut Execution) -> Result<Self> {
        let sites = finite_sites3(e, CLASS, &points)?;
        let (unique, _) = first_occurrences3(&sites);
        let (points, sites, order) = if unique.len() == sites.len() {
            (points, sites, unique)
        } else {
            emit_dup_warning(e, out)?;
            let sites: Vec<P3> = unique.into_iter().map(|i| sites[i]).collect();
            let data = (0..3).flat_map(|axis| sites.iter().map(move |p| p[axis]));
            let points = Matrix::from_column_vec(sites.len(), 3, data.collect())?;
            let order = (0..sites.len()).collect();
            (points, sites, order)
        };
        let mesh3 = build3(e, sites, &order)?;
        let real_count = mesh3.as_ref().map_or(0, |d| d.real_count);
        let connectivity = match &mesh3 {
            Some(d) => connectivity4(real_count, d.real_tets().iter().map(|t| t.v))?,
            None => Matrix::filled(0, 4, 0.)?,
        };
        let mut last_incident = vec![0; points.rows()];
        if let Some(d) = &mesh3 {
            for (id, tet) in d.real_tets().iter().enumerate() {
                e.sc2_poll(id)?;
                for i in tet.v {
                    last_incident[i as usize] = id;
                }
            }
        }
        Ok(Self {
            explicit: false,
            points,
            connectivity,
            mesh: None,
            mesh3,
            kdtree3: OnceLock::new(),
            real_count,
            last_incident,
        })
    }

    pub(in crate::engine) fn class(&self) -> &'static str {
        if self.explicit {
            "triangulation"
        } else {
            CLASS
        }
    }

    pub(in crate::engine) fn bytes(&self) -> usize {
        size_of::<Self>()
            + size_of::<f64>() * (self.points.len() + self.connectivity.len())
            + size_of::<usize>() * self.last_incident.capacity()
            + self.mesh.as_ref().map_or(0, |d| {
                size_of::<P>() * d.pts.capacity()
                    + size_of::<Tri>() * d.tris.capacity()
                    + size_of::<bool>() * d.alive.capacity()
            })
            + self.mesh3.as_ref().map_or(0, Delaunay3::bytes)
            + self.kdtree3.get().map_or(0, KdTree3::bytes)
    }

    pub(in crate::engine) fn property(&self, name: &str) -> Result<Value> {
        let matrix = match name {
            "Points" => self.points.clone(),
            "ConnectivityList" => self.connectivity.clone(),
            "Constraints" => Matrix::filled(0, 0, 0.)?,
            _ => return Err(format!("{CLASS} has no property '{name}'")),
        };
        Ok(Value::Matrix(matrix))
    }

    pub(in crate::engine) fn body(&self) -> String {
        format!(
            "  {CLASS} with properties:\n\n             Points: [{}x{} double]\n   ConnectivityList: [{}x{} double]\n        Constraints: []\n",
            self.points.rows(),
            self.points.cols(),
            self.real_count,
            self.connectivity.cols()
        )
    }

    pub(in crate::engine) fn call(
        &self,
        e: &mut Engine,
        name: &str,
        args: &[Value],
        count: usize,
    ) -> Result<Vec<Value>> {
        if count > if has_multiple_outputs(name) { 2 } else { 1 } {
            return Err("Too many output arguments.".into());
        }
        if matches!(name, "pointLocation" | "nearestNeighbor") {
            let dim = self.points.cols();
            let q = match args {
                [q] => points_matrix_dim(e, name, q, dim)?,
                [x, y] if dim == 2 => coordinate_vectors(e, name, x, y)?,
                [x, y, z] if dim == 3 => coordinate_vectors3(e, name, x, y, z)?,
                _ => {
                    return Err(format!("{name}: expected an N-by-{dim} query matrix"));
                }
            };
            return if name == "pointLocation" {
                if dim == 3 {
                    self.point_location_3d(e, &q, count)
                } else {
                    self.point_location(e, &q, count)
                }
            } else if dim == 3 {
                self.nearest_neighbor_3d(e, &q, count)
            } else {
                self.nearest_neighbor(e, &q, count)
            };
        }
        if name == "circumcenter" {
            return self.centers(e, args, count);
        }
        if name == "freeBoundary" {
            if !args.is_empty() {
                return Err("freeBoundary: expected only a triangulation".into());
            }
            return self.boundary(e, count);
        }
        if !args.is_empty() {
            if name == "vertexAttachments" {
                return Err(format!("{name}: a vertex ID list is not supported yet"));
            }
            return Err(format!("{name}: expected only a triangulation"));
        }
        match name {
            "edges" => Ok(vec![self.edges(e)?]),
            "neighbors" => Ok(vec![self.neighbors(e)?]),
            "convexHull" => self.hull(e, count),
            "vertexAttachments" => Ok(vec![self.vertex_attachments(e)?]),
            _ => unreachable!("checked by METHODS"),
        }
    }

    #[allow(clippy::needless_range_loop)]
    fn centers(&self, e: &Engine, args: &[Value], count: usize) -> Result<Vec<Value>> {
        let ids: Vec<usize> = match args {
            [] => (0..self.connectivity.rows()).collect(),
            [v] => {
                let m = real_coordinates(e, "circumcenter", v)?;
                let mut ids = Vec::with_capacity(m.len());
                for &id in m.data() {
                    if !id.is_finite()
                        || id.fract() != 0.
                        || id < 1.
                        || id > self.connectivity.rows() as f64
                    {
                        return Err("circumcenter: invalid simplex ID".into());
                    }
                    ids.push(id as usize - 1);
                }
                ids
            }
            _ => return Err("circumcenter: expected a triangulation and optional IDs".into()),
        };
        let dim = self.points.cols();
        e.preflight_elements(ids.len() * (dim + 1))?;
        let mut centers = vec![0.; ids.len() * dim];
        let mut radii = vec![0.; ids.len()];
        for (i, &id) in ids.iter().enumerate() {
            e.sc2_poll(i)?;
            let origin = self.connectivity.get(id, 0) as usize - 1;
            let mut a = [[0.; 4]; 3];
            for r in 0..dim {
                let vertex = self.connectivity.get(id, r + 1) as usize - 1;
                for c in 0..dim {
                    let d = self.points.get(vertex, c) - self.points.get(origin, c);
                    a[r][c] = 2. * d;
                    a[r][dim] += d * d;
                }
            }
            for c in 0..dim {
                let pivot = (c..dim)
                    .max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs()))
                    .unwrap();
                a.swap(c, pivot);
                if a[c][c] == 0. {
                    return Err("circumcenter: degenerate simplex".into());
                }
                for r in c + 1..dim {
                    let factor = a[r][c] / a[c][c];
                    for k in c..=dim {
                        a[r][k] -= factor * a[c][k];
                    }
                }
            }
            let mut delta = [0.; 3];
            for r in (0..dim).rev() {
                delta[r] =
                    (a[r][dim] - (r + 1..dim).map(|k| a[r][k] * delta[k]).sum::<f64>()) / a[r][r];
            }
            for c in 0..dim {
                centers[c * ids.len() + i] = self.points.get(origin, c) + delta[c];
            }
            radii[i] = delta[..dim].iter().map(|d| d * d).sum::<f64>().sqrt();
        }
        let mut result = vec![sc2_num(ids.len(), dim, centers)?];
        if count > 1 {
            result.push(sc2_num(ids.len(), 1, radii)?);
        }
        Ok(result)
    }

    fn boundary(&self, e: &Engine, count: usize) -> Result<Vec<Value>> {
        use std::collections::BTreeMap;
        let dim = self.points.cols();
        e.preflight_elements(self.connectivity.rows().saturating_mul((dim + 1) * dim * 2))?;
        let mut facets: BTreeMap<Vec<usize>, (usize, Vec<usize>)> = BTreeMap::new();
        for row in 0..self.connectivity.rows() {
            e.sc2_poll(row)?;
            let ids: Vec<usize> = (0..=dim)
                .map(|c| self.connectivity.get(row, c) as usize)
                .collect();
            for omit in 0..=dim {
                let mut face: Vec<_> = ids
                    .iter()
                    .enumerate()
                    .filter_map(|(i, &v)| (i != omit).then_some(v))
                    .collect();
                if omit % 2 == 1 {
                    face.swap(0, 1);
                }
                let mut key = face.clone();
                key.sort_unstable();
                let entry = facets.entry(key).or_insert((0, face));
                entry.0 += 1;
            }
        }
        let mut faces: Vec<Vec<usize>> = facets
            .into_values()
            .filter_map(|(n, f)| (n == 1).then_some(f))
            .collect();
        if dim == 2 {
            // Chain edges into loops, reversing individual edges when necessary.
            for i in 1..faces.len() {
                let last = faces[i - 1][1];
                if let Some(j) = (i..faces.len()).find(|&j| faces[j].contains(&last)) {
                    faces.swap(i, j);
                    if faces[i][1] == last {
                        faces[i].swap(0, 1);
                    }
                }
            }
        }
        let mut used: Vec<usize> = faces.iter().flatten().copied().collect();
        used.sort_unstable();
        used.dedup();
        e.preflight_elements(faces.len() * dim + if count > 1 { used.len() * dim } else { 0 })?;
        let data = (0..dim)
            .flat_map(|c| faces.iter().map(move |f| f[c]))
            .map(|id| {
                if count > 1 {
                    (used.binary_search(&id).unwrap() + 1) as f64
                } else {
                    id as f64
                }
            })
            .collect();
        let mut result = vec![sc2_num(faces.len(), dim, data)?];
        if count > 1 {
            let data = (0..dim)
                .flat_map(|c| used.iter().map(move |&id| self.points.get(id - 1, c)))
                .collect();
            result.push(sc2_num(used.len(), dim, data)?);
        }
        Ok(result)
    }

    fn point_location(&self, e: &mut Engine, q: &Matrix, count: usize) -> Result<Vec<Value>> {
        let n = q.rows();
        e.sc2_pairs(self.real_count, n)?;
        let width = if count == 2 { 3 } else { 0 };
        e.preflight_elements(n * (1 + width))?;
        let mut ids = vec![f64::NAN; n];
        let mut bary = vec![f64::NAN; n * width];
        if let Some(d) = &self.mesh {
            for (i, p) in matrix_points(q).enumerate() {
                e.sc2_poll(i)?;
                if p.iter().any(|x| !x.is_finite()) {
                    continue;
                }
                let mut t = d.locate(p);
                if d.is_ghost(t) {
                    continue;
                }
                let [a, b, c] = d.tris[t].v.map(|v| d.pts[v]);
                let sides = [orient(b, c, p), orient(c, a, p), orient(a, b, p)];
                if !sides.iter().all(|s| *s >= 0.) {
                    continue;
                }
                if let Some(k) = sides.iter().position(|s| *s == 0.) {
                    let j = (k + 1) % 3;
                    let l = (k + 2) % 3;
                    let neighbor = d.tris[t].n[k];
                    t = if sides[j] == 0. {
                        self.last_incident[d.tris[t].v[l]]
                    } else if sides[l] == 0. {
                        self.last_incident[d.tris[t].v[j]]
                    } else if neighbor < self.real_count {
                        t.max(neighbor)
                    } else {
                        t
                    };
                }
                ids[i] = (t + 1) as f64;
                if width != 0 {
                    let [a, b, c] = d.tris[t].v.map(|v| d.pts[v]);
                    let area = orient(a, b, c);
                    bary[i] = orient(b, c, p) / area;
                    bary[n + i] = orient(c, a, p) / area;
                    bary[2 * n + i] = orient(a, b, p) / area;
                }
            }
        }
        query_outputs(ids, bary, width)
    }

    fn nearest_neighbor(&self, e: &mut Engine, q: &Matrix, count: usize) -> Result<Vec<Value>> {
        let n = q.rows();
        e.sc2_pairs(self.points.rows(), n)?;
        let width = usize::from(count == 2);
        e.preflight_elements(n * (1 + width))?;
        let mut ids = vec![f64::NAN; n];
        let mut distances = vec![f64::NAN; n * width];
        if !self.points.is_empty() {
            for (i, q) in matrix_points(q).enumerate() {
                e.sc2_poll(i)?;
                if q.iter().any(|x| !x.is_finite()) {
                    continue;
                }
                let mut best = (0, f64::INFINITY);
                for (j, p) in matrix_points(&self.points).enumerate() {
                    e.sc2_poll(j)?;
                    let d = (p[0] - q[0]).hypot(p[1] - q[1]);
                    if d < best.1 {
                        best = (j, d);
                    }
                }
                ids[i] = (best.0 + 1) as f64;
                if width != 0 {
                    distances[i] = best.1;
                }
            }
        }
        query_outputs(ids, distances, width)
    }

    fn point_location_3d(&self, e: &mut Engine, q: &Matrix, count: usize) -> Result<Vec<Value>> {
        let n = q.rows();
        let width = if count == 2 { 4 } else { 0 };
        e.preflight_elements(n * (1 + width))?;
        e.charge(n.saturating_mul(16))?;
        let mut ids = vec![f64::NAN; n];
        let mut bary = vec![f64::NAN; n * width];
        if let Some(d) = &self.mesh3 {
            for (i, p) in matrix_points3(q).enumerate() {
                e.sc2_poll(i)?;
                if p.iter().any(|x| !x.is_finite()) {
                    continue;
                }
                let t = d.locate(p);
                if d.is_ghost(t) || !d.contains(t, p) {
                    continue;
                }
                ids[i] = (t + 1) as f64;
                if width != 0 {
                    let b = d.barycentric(t, p);
                    for k in 0..4 {
                        bary[k * n + i] = b[k];
                    }
                }
            }
        }
        query_outputs(ids, bary, width)
    }

    fn nearest_neighbor_3d(&self, e: &mut Engine, q: &Matrix, count: usize) -> Result<Vec<Value>> {
        let n = q.rows();
        let width = usize::from(count == 2);
        e.preflight_elements(n * (1 + width))?;
        e.charge(n.saturating_mul(16))?;
        let mut ids = vec![f64::NAN; n];
        let mut distances = vec![f64::NAN; n * width];
        if !self.points.is_empty() {
            let tree = self.kdtree3.get_or_init(|| {
                if let Some(d) = &self.mesh3 {
                    KdTree3::build(&d.pts)
                } else {
                    let pts: Vec<P3> = matrix_points3(&self.points).collect();
                    KdTree3::build(&pts)
                }
            });
            for (i, p) in matrix_points3(q).enumerate() {
                e.sc2_poll(i)?;
                if p.iter().any(|x| !x.is_finite()) {
                    continue;
                }
                if let Some((idx, dist)) = tree.nearest(p) {
                    ids[i] = (idx + 1) as f64;
                    if width != 0 {
                        distances[i] = dist;
                    }
                }
            }
        }
        query_outputs(ids, distances, width)
    }

    fn edges(&self, e: &mut Engine) -> Result<Value> {
        if let Some(d) = &self.mesh3 {
            let mut edges = Vec::with_capacity(self.real_count * 6);
            for (i, t) in d.real_tets().iter().enumerate() {
                e.sc2_poll(i)?;
                let v = t.v;
                for (a, b) in [
                    (v[0], v[1]),
                    (v[0], v[2]),
                    (v[0], v[3]),
                    (v[1], v[2]),
                    (v[1], v[3]),
                    (v[2], v[3]),
                ] {
                    edges.push([a.min(b) as usize, a.max(b) as usize]);
                }
            }
            edges.sort_unstable();
            edges.dedup();
            e.preflight_elements(2 * edges.len())?;
            let cols = (0..2).flat_map(|k| edges.iter().map(move |edge| (edge[k] + 1) as f64));
            return sc2_num(edges.len(), 2, cols.collect());
        }
        let Some(d) = &self.mesh else {
            return sc2_num(0, 2, Vec::new());
        };
        // Each interior edge belongs to two triangles; visit it from only one.
        let boundary = d.tris.len() - self.real_count;
        let n = (3 * self.real_count + boundary) / 2;
        e.preflight_elements(4 * n)?;
        let mut edges = Vec::with_capacity(n);
        for (i, t) in d.tris[..self.real_count].iter().enumerate() {
            e.sc2_poll(i)?;
            for k in 0..3 {
                if t.n[k] > i {
                    let a = t.v[(k + 1) % 3];
                    let b = t.v[(k + 2) % 3];
                    edges.push([a.min(b), a.max(b)]);
                }
            }
        }
        edges.sort_unstable();
        e.check_cancel()?;
        let cols = (0..2).flat_map(|k| edges.iter().map(move |edge| (edge[k] + 1) as f64));
        sc2_num(edges.len(), 2, cols.collect())
    }

    fn neighbors(&self, e: &mut Engine) -> Result<Value> {
        if let Some(d) = &self.mesh3 {
            e.preflight_elements(4 * self.real_count)?;
            let mut data = Vec::with_capacity(4 * self.real_count);
            for k in 0..4 {
                for (i, t) in d.real_tets().iter().enumerate() {
                    e.sc2_poll(i)?;
                    let nb = t.n[k] as usize;
                    data.push(if nb < self.real_count {
                        (nb + 1) as f64
                    } else {
                        f64::NAN
                    });
                }
            }
            return sc2_num(self.real_count, 4, data);
        }
        let Some(d) = &self.mesh else {
            return sc2_num(0, self.connectivity.cols(), Vec::new());
        };
        e.preflight_elements(3 * self.real_count)?;
        let mut data = Vec::with_capacity(3 * self.real_count);
        for k in 0..3 {
            for (i, t) in d.tris[..self.real_count].iter().enumerate() {
                e.sc2_poll(i)?;
                data.push(if t.n[k] < self.real_count {
                    (t.n[k] + 1) as f64
                } else {
                    f64::NAN
                });
            }
        }
        sc2_num(self.real_count, 3, data)
    }

    /// One cell per vertex: the ascending ConnectivityList rows that use it.
    fn vertex_attachments(&self, e: &mut Engine) -> Result<Value> {
        let n = self.points.rows();
        let m = self.real_count;
        let cols = self.connectivity.cols();
        e.preflight_elements(cols * m + n)?;
        let rows = |k: usize| (0..m).map(move |i| self.connectivity.get(i, k) as usize - 1);
        let mut counts = vec![0usize; n];
        for k in 0..cols {
            for (i, v) in rows(k).enumerate() {
                e.sc2_poll(i)?;
                counts[v] += 1;
            }
        }
        let mut faces: Vec<Vec<f64>> = counts.iter().map(|&c| Vec::with_capacity(c)).collect();
        // Row-major over the stored rows keeps each list ascending.
        for i in 0..m {
            e.sc2_poll(i)?;
            for k in 0..cols {
                faces[self.connectivity.get(i, k) as usize - 1].push((i + 1) as f64);
            }
        }
        let mut cells = Vec::with_capacity(n);
        for (i, ids) in faces.into_iter().enumerate() {
            e.sc2_poll(i)?;
            cells.push(Arc::new(Array::Numeric(Matrix::from_column_vec(
                1,
                ids.len(),
                ids,
            )?)));
        }
        Ok(Value::Container(Array::Cell(CellArray::from_shared(
            n, 1, cells, &e.cancel,
        )?)))
    }

    fn hull(&self, e: &mut Engine, count: usize) -> Result<Vec<Value>> {
        if self.points.cols() == 3 {
            let mut tris: Vec<[usize; 3]> = Vec::new();
            let mut volume = 0.0;
            if let Some(d) = &self.mesh3 {
                let ghosts = d.ghost_tets();
                e.preflight_elements(3 * ghosts.len())?;
                tris.reserve(ghosts.len());
                for (i, g) in ghosts.iter().enumerate() {
                    e.sc2_poll(i)?;
                    let mut f = [g.v[0] as usize, g.v[1] as usize, g.v[2] as usize];
                    let k = (0..3).min_by_key(|&k| f[k]).unwrap();
                    f.rotate_left(k);
                    tris.push(f);
                }
                tris.sort_unstable();
                if count == 2 {
                    volume = d.total_volume();
                }
            }
            let m = tris.len();
            let data = (0..3)
                .flat_map(|c| tris.iter().map(move |f| (f[c] + 1) as f64))
                .collect();
            let mut values = vec![sc2_num(m, 3, data)?];
            if count == 2 {
                values.push(Value::Matrix(Matrix::scalar(volume)));
            }
            return Ok(values);
        }
        let mut area = 0.;
        let mut ring = Vec::new();
        if let Some(d) = &self.mesh {
            let ghosts = &d.tris[self.real_count..];
            e.preflight_elements(d.pts.len() + ghosts.len() + 1)?;
            let mut next = vec![0; d.pts.len()];
            let mut start = d.pts.len();
            for (i, t) in ghosts.iter().enumerate() {
                e.sc2_poll(i)?;
                let [b, a, _] = t.v;
                next[a] = b;
                start = start.min(a);
            }
            ring.reserve_exact(ghosts.len() + 1);
            let mut a = start;
            for i in 0..ghosts.len() {
                e.sc2_poll(i)?;
                ring.push((a + 1) as f64);
                let b = next[a];
                if count == 2 {
                    area += orient(d.pts[start], d.pts[a], d.pts[b]) / 2.;
                }
                a = b;
            }
            ring.push((start + 1) as f64);
        }
        let mut values = vec![sc2_num(ring.len(), 1, ring)?];
        if count == 2 {
            values.push(Value::Matrix(Matrix::scalar(area)));
        }
        Ok(values)
    }
}

fn real_coordinates(e: &Engine, name: &str, input: &Value) -> Result<Matrix> {
    if input.is_nd()
        || !matches!(
            input,
            Value::Matrix(_) | Value::Logical(_) | Value::Container(Array::Typed(_))
        )
    {
        return Err(format!("{name}: coordinates must be real numeric arrays"));
    }
    input.clone().matrix(&e.cancel)
}

fn emit_dup_warning(e: &mut Engine, out: &mut Execution) -> Result<()> {
    let args = [DUP_PTS_WARN_ID, "%s", DUP_PTS_WARN_MSG]
        .map(|s| Value::Text(s.into()))
        .to_vec();
    e.call("warning", args, out).map(drop)
}

fn points_matrix_2or3(e: &Engine, name: &str, input: &Value) -> Result<Matrix> {
    let (rows, cols) = input.shape(&e.cancel)?;
    if rows > MAX_POINTS {
        return Err(format!("{name}: at most {MAX_POINTS} points are supported"));
    }
    if !matches!(cols, 2 | 3) && (rows, cols) != (0, 0) {
        return Err(format!("{name}: expected an N-by-2 or N-by-3 point matrix"));
    }
    e.preflight_elements(rows * cols)?;
    let points = real_coordinates(e, name, input)?;
    if cols == 0 {
        Matrix::filled(0, 2, 0.)
    } else {
        Ok(points)
    }
}

fn points_matrix_dim(e: &Engine, name: &str, input: &Value, dim: usize) -> Result<Matrix> {
    let (rows, cols) = input.shape(&e.cancel)?;
    if rows > MAX_POINTS {
        return Err(format!("{name}: at most {MAX_POINTS} points are supported"));
    }
    if cols != dim && (rows, cols) != (0, 0) {
        return Err(format!("{name}: expected an N-by-{dim} point matrix"));
    }
    e.preflight_elements(rows * cols)?;
    let points = real_coordinates(e, name, input)?;
    if cols == 0 {
        Matrix::filled(0, dim, 0.)
    } else {
        Ok(points)
    }
}

fn coordinate_vectors(e: &Engine, name: &str, x: &Value, y: &Value) -> Result<Matrix> {
    let lengths = [x, y].map(|v| -> Result<usize> {
        let (rows, cols) = v.shape(&e.cancel)?;
        if rows.min(cols) > 1 {
            return Err(format!("{name}: x and y must be vectors"));
        }
        Ok(rows * cols)
    });
    let [nx, ny] = lengths;
    let (nx, ny) = (nx?, ny?);
    if nx != ny {
        return Err(format!(
            "{name}: x and y must have the same number of points"
        ));
    }
    if nx > MAX_POINTS {
        return Err(format!("{name}: at most {MAX_POINTS} points are supported"));
    }
    e.preflight_elements(2 * nx)?;
    let x = real_coordinates(e, name, x)?;
    let y = real_coordinates(e, name, y)?;
    Matrix::from_column_vec(nx, 2, x.data().iter().chain(y.data()).copied().collect())
}

fn coordinate_vectors3(e: &Engine, name: &str, x: &Value, y: &Value, z: &Value) -> Result<Matrix> {
    let lengths = [x, y, z].map(|v| -> Result<usize> {
        let (rows, cols) = v.shape(&e.cancel)?;
        if rows.min(cols) > 1 {
            return Err(format!("{name}: x, y, and z must be vectors"));
        }
        Ok(rows * cols)
    });
    let [nx, ny, nz] = lengths;
    let (nx, ny, nz) = (nx?, ny?, nz?);
    if nx != ny || nx != nz {
        return Err(format!(
            "{name}: x, y, and z must have the same number of points"
        ));
    }
    if nx > MAX_POINTS {
        return Err(format!("{name}: at most {MAX_POINTS} points are supported"));
    }
    e.preflight_elements(3 * nx)?;
    let x = real_coordinates(e, name, x)?;
    let y = real_coordinates(e, name, y)?;
    let z = real_coordinates(e, name, z)?;
    Matrix::from_column_vec(
        nx,
        3,
        x.data()
            .iter()
            .chain(y.data())
            .chain(z.data())
            .copied()
            .collect(),
    )
}

fn matrix_points(m: &Matrix) -> impl Iterator<Item = P> + '_ {
    let (x, y) = m.data().split_at(m.rows());
    x.iter().zip(y).map(|(&x, &y)| [x, y])
}

fn matrix_points3(m: &Matrix) -> impl Iterator<Item = P3> + '_ {
    let r = m.rows();
    let d = m.data();
    (0..r).map(move |i| [d[i], d[r + i], d[2 * r + i]])
}

fn finite_sites(e: &Engine, name: &str, points: &Matrix) -> Result<Vec<P>> {
    // Sites, the duplicate map and first-occurrence indices.
    e.preflight_elements(10 * points.rows())?;
    matrix_points(points)
        .enumerate()
        .map(|(i, p)| {
            e.sc2_poll(i)?;
            if p.iter().any(|x| !x.is_finite()) {
                return Err(format!("{name}: data points must be finite"));
            }
            Ok(p)
        })
        .collect()
}

fn finite_sites3(e: &Engine, name: &str, points: &Matrix) -> Result<Vec<P3>> {
    e.preflight_elements(12 * points.rows())?;
    matrix_points3(points)
        .enumerate()
        .map(|(i, p)| {
            e.sc2_poll(i)?;
            if p.iter().any(|x| !x.is_finite()) {
                return Err(format!("{name}: data points must be finite"));
            }
            Ok(p)
        })
        .collect()
}

fn build3(e: &mut Engine, pts: Vec<P3>, order: &[usize]) -> Result<Option<Delaunay3>> {
    let scratch = 16 * pts.len();
    e.preflight_elements(scratch)?;
    e.charge(12 * pts.len())?;
    let memory = crate::engine::limits::memory_units(&e.limits);
    let evaluation = e.limits.evaluation_units.map_or(usize::MAX, |limit| {
        limit.saturating_sub(e.evaluated_elements)
    });
    let budget = memory.min(evaluation).saturating_sub(scratch) / 16;
    let arena_limit = (16 * order.len().max(1)).min(budget).max(16);
    Delaunay3::build_bounded(pts, order, e, arena_limit)
}

fn build(e: &mut Engine, pts: Vec<P>, order: &[usize]) -> Result<Option<Delaunay>> {
    // The bounded kernel recycles the cavity; the live mesh, including the
    // triangles at infinity, contains at most twice the number of sites.
    let scratch = 12 * pts.len();
    e.preflight_elements(scratch)?;
    e.charge(8 * pts.len())?;
    let memory = crate::engine::limits::memory_units(&e.limits);
    let evaluation = e.limits.evaluation_units.map_or(usize::MAX, |limit| {
        limit.saturating_sub(e.evaluated_elements)
    });
    // Allow for capacity growth and the cavity's temporary edge tables.
    let budget = memory.min(evaluation).saturating_sub(scratch) / 32;
    let arena_limit = (2 * order.len()).min(budget);
    Delaunay::build_bounded(pts, order, e, arena_limit)
}

fn compact(e: &Engine, mut d: Delaunay) -> Result<(Delaunay, usize)> {
    let active = d.alive.iter().filter(|&&alive| alive).count();
    e.preflight_elements(d.tris.len() + 8 * active)?;
    let mut real = Vec::with_capacity(active);
    let mut ghosts = Vec::new();
    for t in 0..d.tris.len() {
        e.sc2_poll(t)?;
        if d.alive[t] {
            if d.is_ghost(t) {
                ghosts.push(t);
            } else {
                real.push(t);
            }
        }
    }
    real.sort_unstable_by_key(|&t| triangle_order_key(d.tris[t].v));
    let mut ids = vec![0; d.tris.len()];
    for (new, &old) in real.iter().chain(&ghosts).enumerate() {
        e.sc2_poll(new)?;
        ids[old] = new;
    }
    let mut tris = Vec::with_capacity(active);
    for (new, &old) in real.iter().chain(&ghosts).enumerate() {
        e.sc2_poll(new)?;
        let mut tri = d.tris[old].clone();
        tri.n = tri.n.map(|n| ids[n]);
        if new < real.len() {
            let k = (0..3).min_by_key(|&k| tri.v[k]).expect("three vertices");
            tri.v.rotate_left(k);
            tri.n.rotate_left(k);
        }
        tris.push(tri);
    }
    d.last = ids[d.last];
    d.tris = tris;
    d.alive = vec![true; active];
    Ok((d, real.len()))
}

fn query_outputs(ids: Vec<f64>, extra: Vec<f64>, width: usize) -> Result<Vec<Value>> {
    let n = ids.len();
    let mut out = vec![sc2_num(n, 1, ids)?];
    if width != 0 {
        out.push(sc2_num(n, width, extra)?);
    }
    Ok(out)
}

pub(in crate::engine) fn voronoi(
    e: &mut Engine,
    args: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    let [x, y] = args else {
        return Err("voronoi: expected x and y coordinate vectors".into());
    };
    let points = coordinate_vectors(e, "voronoi", x, y)?;
    let sites = finite_sites(e, "voronoi", &points)?;
    let (order, _) = first_occurrences(&sites);
    let segments = match build(e, sites, &order)? {
        Some(d) => finite_segments(e, &d)?,
        None => Vec::new(),
    };
    let plotted = count < 2;
    let width = if plotted { 3 } else { 2 };
    let samples = width * segments.len();
    if plotted && samples + points.rows() > crate::plot::MAX_POINTS {
        return Err("voronoi: plot exceeds the point limit".into());
    }
    e.preflight_elements(2 * samples)?;
    let axis_values = |axis| -> Vec<f64> {
        let mut data = Vec::with_capacity(samples);
        for [a, b] in &segments {
            data.extend([a[axis], b[axis]]);
            if plotted {
                data.push(f64::NAN);
            }
        }
        data
    };
    if !plotted {
        return Ok(vec![
            sc2_num(2, segments.len(), axis_values(0))?,
            sc2_num(2, segments.len(), axis_values(1))?,
        ]);
    }
    let sites = points.rows();
    let result = e.call(
        "plot",
        vec![
            Value::Matrix(Matrix::from_column_slice(
                sites,
                1,
                &points.data()[..sites],
            )?),
            Value::Matrix(Matrix::from_column_slice(
                sites,
                1,
                &points.data()[sites..],
            )?),
            Value::Text(".".into()),
            sc2_num(samples, 1, axis_values(0))?,
            sc2_num(samples, 1, axis_values(1))?,
            Value::Text("-".into()),
        ],
        out,
    )?;
    Ok(if count == 0 { Vec::new() } else { vec![result] })
}

fn finite_segments(e: &Engine, d: &Delaunay) -> Result<Vec<[P; 2]>> {
    let active = d.alive.iter().filter(|&&alive| alive).count();
    e.preflight_elements(2 * d.tris.len() + 6 * active)?;
    let mut centers = vec![[f64::NAN; 2]; d.tris.len()];
    for (i, t) in d.tris.iter().enumerate() {
        e.sc2_poll(i)?;
        if d.alive[i] && !d.is_ghost(i) {
            let [a, b, c] = t.v.map(|v| d.pts[v]);
            centers[i] = circumcenter(a, b, c);
        }
    }
    let mut segments = Vec::new();
    for (i, t) in d.tris.iter().enumerate() {
        e.sc2_poll(i)?;
        if !d.alive[i] || d.is_ghost(i) {
            continue;
        }
        for n in t.n {
            if n <= i || d.is_ghost(n) || centers[i] == centers[n] {
                continue;
            }
            let [a, b, c] = t.v.map(|v| d.pts[v]);
            let other = d.tris[n]
                .v
                .iter()
                .find(|v| !t.v.contains(v))
                .expect("opposite vertex");
            // A co-circular diagonal has a single dual vertex, even if the
            // two floating-point circumcenter computations round differently.
            if incircle(a, b, c, d.pts[*other]) != 0.
                && centers[i].iter().chain(&centers[n]).all(|x| x.is_finite())
            {
                segments.push([centers[i], centers[n]]);
            }
        }
    }
    Ok(segments)
}

/// A new `triangulation(...)` or `delaunayTriangulation(...)` object.
pub(in crate::engine) fn object_new(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    let tr = if name == "triangulation" {
        Triangulation::explicit(e, args)?
    } else {
        Triangulation::new(e, args, out)?
    };
    objects::obj_new_ext(e, Box::new(Arc::new(tr)))
}

/// The triangulation an evaluated argument holds, if any.
pub(in crate::engine) fn triangulation_value(
    e: &Engine,
    value: &Value,
) -> Option<Arc<Triangulation>> {
    objects::obj_ext::<Arc<Triangulation>>(e, value).cloned()
}

impl ObjectState for Arc<Triangulation> {
    fn class_name(&self) -> &'static str {
        Triangulation::class(self)
    }
    fn bytes(&self) -> usize {
        Triangulation::bytes(self)
    }
    fn clone_box(&self) -> Box<dyn ObjectState> {
        Box::new(self.clone())
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
    fn dims(&self) -> Option<(usize, usize)> {
        Some((self.connectivity.rows(), self.connectivity.cols()))
    }
    fn property(&self, _e: &Engine, name: &str) -> Result<Value> {
        Triangulation::property(self, name)
    }
    fn methods(&self) -> Option<&'static [&'static str]> {
        Some(&METHODS)
    }
    fn method(&self) -> Option<ObjExtMethod> {
        Some(object_method)
    }
    fn index_source(&self) -> Option<Value> {
        Some(Value::Matrix(self.connectivity.clone()))
    }
    fn assign_rejected(&self, name: &str) -> Option<String> {
        Some(format!(
            "delaunayTriangulation property '{name}' is read-only"
        ))
    }
    fn body(&self, _e: &Engine) -> String {
        Triangulation::body(self)
    }
    fn value_class(&self) -> Option<&'static str> {
        Some(Triangulation::class(self))
    }
}

fn object_method(
    e: &mut Engine,
    this: &Value,
    id: u64,
    name: &str,
    rest: &[Value],
    _out: &mut Execution,
) -> Result<Option<Option<Value>>> {
    let Some(dt) = objects::obj_ext_any::<Arc<Triangulation>>(e, id) else {
        return Ok(None);
    };
    match name {
        name if METHODS.contains(&name) => {
            let dt = dt.clone();
            dt.call(e, name, rest, 1).map(|mut v| Some(v.pop()))
        }
        "properties" | "fieldnames" => Ok(Some(Some(
            e.obj_names(&PROPERTIES.map(String::from))?.into(),
        ))),
        "isprop" | "isa" => {
            let [kind] = rest else {
                return Err(format!("{name}: expected an object and a name"));
            };
            let kind = e.text_value(kind.clone())?;
            let found = if name == "isprop" {
                PROPERTIES.contains(&kind.as_str())
            } else {
                kind == "triangulation" || kind == dt.class()
            };
            Ok(Some(Some(Value::Logical(LogicalMatrix::scalar(found)))))
        }
        "delete" | "eq" | "ne" => Err(e.obj_undefined(name, Some(this))),
        _ => Ok(None),
    }
}
