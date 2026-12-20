//! regionprops3: geometric and intensity measurements of 3-D regions,
//! implemented from the public MathWorks function page.
//! References: scikit-image regionprops (moments, ellipsoid axes), SciPy
//! ConvexHull (Qhull) for the voxel-centre hull, Lorensen & Cline marching
//! cubes (the GNU Octave table in volume/iso_table.rs) for SurfaceArea and
//! Slabaugh (1999) for the Euler-angle decomposition. Expected values:
//! tool/refs/image/regionprops3.py. Work is bounded and polls cancellation.
use super::image_basic::{self as basic, Img, Kind};
use super::{Engine, Execution, Value};
use crate::table_array::{TableArray, TableParts};
use crate::{Array, CellArray, LogicalMatrix, Matrix, NumericClass, Result, TypedArray};
use std::sync::Arc;

mod hull;
mod measure;

const NAME: &str = "regionprops3";
/// Largest label / object count accepted (rows of the output table).
const MAX_REGIONS: usize = 1 << 20;
/// Aggregate bounding-box work (voxels visited) for mask-based properties.
const MAX_BOX_WORK: usize = 1 << 30;

const SHAPE_PROPS: [&str; 18] = [
    "Volume",
    "Centroid",
    "BoundingBox",
    "SubarrayIdx",
    "Image",
    "EquivDiameter",
    "Extent",
    "VoxelIdxList",
    "VoxelList",
    "PrincipalAxisLength",
    "Orientation",
    "EigenVectors",
    "EigenValues",
    "ConvexHull",
    "ConvexImage",
    "ConvexVolume",
    "Solidity",
    "SurfaceArea",
];
const INTENSITY_PROPS: [&str; 5] = [
    "VoxelValues",
    "WeightedCentroid",
    "MeanIntensity",
    "MaxIntensity",
    "MinIntensity",
];

pub fn handles(name: &str) -> bool {
    name == NAME
}

pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    _out: &mut Execution,
) -> Result<Vec<Value>> {
    debug_assert_eq!(name, NAME);
    if count > 1 {
        return Err(format!("{NAME}: too many output arguments"));
    }
    e.check_cancel()?;
    let value = regionprops3(e, a)?;
    e.check_cancel()?;
    Ok(vec![value])
}

fn err<T>(msg: impl std::fmt::Display) -> Result<T> {
    Err(format!("{NAME}: {msg}"))
}

/// A column-major [rows cols pages] volume and its regions (ascending
/// linear voxel indices per region).
struct Regions {
    dims: [usize; 3],
    lists: Vec<Vec<usize>>,
}

fn regionprops3(e: &Engine, args: &[Value]) -> Result<Value> {
    if args.is_empty() {
        return err("not enough input arguments; expected regionprops3(BW|CC|L, [V,] properties)");
    }
    let regions = region_input(e, &args[0])?;
    let (intensity, rest) = match args.get(1) {
        Some(v) if !is_property_arg(e, v) => {
            let img = basic::image(e, NAME, v)?;
            if dims3(&v.dims())? != regions.dims {
                return err("V must be the same size as the label input");
            }
            if !matches!(img.kind, Kind::Double | Kind::Typed(_) | Kind::Logical) {
                return err("V must be numeric");
            }
            let typed = match v {
                Value::Container(Array::Typed(t)) => Some(t),
                _ => None,
            };
            (Some((img, typed)), &args[2..])
        }
        _ => (None, &args[1..]),
    };
    let props = property_names(e, rest, intensity.is_some())?;
    let (img, typed) = match &intensity {
        Some((img, typed)) => (Some(img), *typed),
        None => (None, None),
    };
    measure_all(e, &regions, img, typed, &props)
}

fn is_property_arg(e: &Engine, v: &Value) -> bool {
    basic::text(e, v).is_some()
        || matches!(
            v,
            Value::Container(Array::Cell(_)) | Value::Container(Array::Str(_))
        )
}

/// [rows cols pages] of a 2-D or 3-D size.
fn dims3(dims: &[usize]) -> Result<[usize; 3]> {
    match dims {
        [r, c] => Ok([*r, *c, 1]),
        [r, c, p] => Ok([*r, *c, *p]),
        _ => err(format!(
            "the input must be a 3-D volume, not a {}-D array",
            dims.len()
        )),
    }
}

fn region_input(e: &Engine, input: &Value) -> Result<Regions> {
    match input {
        Value::Container(Array::Struct(s)) => {
            let field = |name: &str| -> Result<Arc<Array>> {
                match s.field_index(name) {
                    Some(f) if s.len() == 1 => Ok(s.get(f, 0)?.clone()),
                    _ => err(format!(
                        "the connected components struct CC needs a {name} field"
                    )),
                }
            };
            let size = basic::numbers(&Value::Container(field("ImageSize")?.as_ref().clone()))
                .unwrap_or_default();
            if !(2..=3).contains(&size.len())
                || size
                    .iter()
                    .any(|&d| !(d.is_finite() && d >= 0. && d.fract() == 0.))
            {
                return err(
                    "CC.ImageSize must be a 2- or 3-element vector of nonnegative integers",
                );
            }
            let sz: Vec<usize> = size.iter().map(|&d| d as usize).collect();
            let dims = dims3(&sz)?;
            let total = dims
                .iter()
                .try_fold(1usize, |a, &b| a.checked_mul(b))
                .filter(|&t| t <= crate::matrix::MAX_ELEMENTS)
                .ok_or_else(|| format!("{NAME}: CC.ImageSize exceeds the element limit"))?;
            let list = field("PixelIdxList")?;
            let Array::Cell(cell) = list.as_ref() else {
                return err("CC.PixelIdxList must be a cell array");
            };
            if cell.len() > MAX_REGIONS {
                return err(format!("at most {MAX_REGIONS} regions are supported"));
            }
            let mut lists = Vec::with_capacity(cell.len());
            let mut total_idx = 0usize;
            for i in 0..cell.len() {
                e.check_cancel()?;
                let v = Value::Container(cell.get_linear(i)?.as_ref().clone());
                let nums = basic::numbers(&v)
                    .ok_or_else(|| format!("{NAME}: CC.PixelIdxList must hold index vectors"))?;
                total_idx = total_idx.saturating_add(nums.len());
                admit_scratch(e, total_idx, size_of::<usize>())?;
                let mut idx = Vec::with_capacity(nums.len());
                for x in nums {
                    if !(x >= 1. && x.fract() == 0. && x <= total as f64) {
                        return err("CC.PixelIdxList holds an index outside CC.ImageSize");
                    }
                    idx.push(x as usize - 1);
                }
                idx.sort_unstable();
                idx.dedup();
                lists.push(idx);
            }
            Ok(Regions { dims, lists })
        }
        Value::Logical(_) | Value::Container(Array::Logical(_)) => {
            let dims = dims3(&input.dims())?;
            let img = basic::image(e, NAME, input)?;
            let fg: Vec<bool> = img.data.iter().map(|&v| v != 0.).collect();
            let lists = label26(e, dims, &fg)?;
            Ok(Regions { dims, lists })
        }
        Value::Matrix(_)
        | Value::Container(Array::Numeric(_))
        | Value::Container(Array::Typed(_)) => {
            let dims = dims3(&input.dims())?;
            let img = basic::image(e, NAME, input)?;
            let mut max = 0usize;
            for &x in &img.data {
                if !(x >= 0. && x.fract() == 0.) {
                    return err("a label matrix L must hold nonnegative integers");
                }
                if x > MAX_REGIONS as f64 {
                    return err(format!("at most {MAX_REGIONS} regions are supported"));
                }
                max = max.max(x as usize);
            }
            let mut lists = vec![Vec::new(); max];
            for (i, &x) in img.data.iter().enumerate() {
                basic::poll(e, i)?;
                if x >= 1. {
                    lists[x as usize - 1].push(i);
                }
            }
            Ok(Regions { dims, lists })
        }
        Value::Complex(_) | Value::Container(Array::Complex(_)) => {
            err("complex inputs are not supported")
        }
        _ => err(
            "the first input must be a binary volume BW, a connected components struct CC or a label matrix L",
        ),
    }
}

/// 26-connected components, numbered in the linear order of each object's
/// first voxel (the bwconncomp numbering), each list ascending.
fn label26(e: &Engine, [r, c, p]: [usize; 3], fg: &[bool]) -> Result<Vec<Vec<usize>>> {
    let mut seen = vec![false; fg.len()];
    let mut lists = Vec::new();
    let mut stack = Vec::new();
    let mut visits = 0usize;
    for start in 0..fg.len() {
        if !fg[start] || seen[start] {
            continue;
        }
        if lists.len() >= MAX_REGIONS {
            return err(format!("at most {MAX_REGIONS} regions are supported"));
        }
        seen[start] = true;
        stack.push(start);
        let mut list = Vec::new();
        while let Some(q) = stack.pop() {
            visits += 1;
            basic::poll(e, visits)?;
            list.push(q);
            let (qr, qc, qp) = (q % r, (q / r) % c, q / (r * c));
            for dp in -1isize..=1 {
                let np = qp as isize + dp;
                if np < 0 || np >= p as isize {
                    continue;
                }
                for dc in -1isize..=1 {
                    let nc = qc as isize + dc;
                    if nc < 0 || nc >= c as isize {
                        continue;
                    }
                    for dr in -1isize..=1 {
                        let nr = qr as isize + dr;
                        if nr < 0 || nr >= r as isize {
                            continue;
                        }
                        let n = nr as usize + r * (nc as usize + c * np as usize);
                        if fg[n] && !seen[n] {
                            seen[n] = true;
                            stack.push(n);
                        }
                    }
                }
            }
        }
        list.sort_unstable();
        lists.push(list);
    }
    Ok(lists)
}

fn canonical(name: &str) -> Option<&'static str> {
    SHAPE_PROPS
        .iter()
        .chain(INTENSITY_PROPS.iter())
        .find(|p| p.eq_ignore_ascii_case(name))
        .copied()
}

fn property_names(e: &Engine, args: &[Value], has_v: bool) -> Result<Vec<&'static str>> {
    let mut names = Vec::new();
    for v in args {
        let list = basic::text_list(e, v).ok_or_else(|| {
            format!("{NAME}: properties must be character vectors, strings or a cell array of them")
        })?;
        names.extend(list);
    }
    let mut props: Vec<&'static str> = Vec::new();
    let push = |p: &'static str, props: &mut Vec<&'static str>| {
        if !props.contains(&p) {
            props.push(p);
        }
    };
    if names.is_empty() {
        names.push("basic".into());
    }
    for n in &names {
        if n.eq_ignore_ascii_case("all") {
            for p in SHAPE_PROPS {
                push(p, &mut props);
            }
            if has_v {
                for p in INTENSITY_PROPS {
                    push(p, &mut props);
                }
            }
        } else if n.eq_ignore_ascii_case("basic") {
            for p in ["Volume", "Centroid", "BoundingBox"] {
                push(p, &mut props);
            }
        } else if let Some(p) = canonical(n) {
            if INTENSITY_PROPS.contains(&p) && !has_v {
                return err(format!(
                    "the '{p}' property needs a volumetric intensity image: regionprops3(L, V, '{p}')"
                ));
            }
            push(p, &mut props);
        } else {
            return err(format!("unknown property '{n}'"));
        }
    }
    Ok(props)
}

/// One output variable under construction.
enum Column {
    /// n-by-width doubles, column-major.
    Num(usize, Vec<f64>),
    /// n-by-1 values of V's class.
    Class(Vec<f64>),
    /// n-by-1 exact integer values of V's class.
    ClassInt(NumericClass, Vec<i128>),
    Cell(Vec<Arc<Array>>),
}

fn row(values: &[f64]) -> Result<Array> {
    Ok(Array::Numeric(Matrix::from_column_vec(
        1,
        values.len(),
        values.to_vec(),
    )?))
}

fn matrix(rows: usize, cols: usize, data: Vec<f64>) -> Result<Array> {
    Ok(Array::Numeric(Matrix::from_column_vec(rows, cols, data)?))
}

/// Logical mask with [h w d] dims (2-D when d == 1; 0-by-0 when empty).
fn logical(e: &Engine, dims: [usize; 3], mask: &[bool]) -> Result<Array> {
    if mask.is_empty() {
        return Ok(Array::Logical(LogicalMatrix::from_column_vec(
            0,
            0,
            Vec::new(),
            &e.cancel,
        )?));
    }
    let bytes = mask.iter().map(|&b| u8::from(b)).collect();
    let m = LogicalMatrix::from_column_vec(dims[0], dims[1] * dims[2], bytes, &e.cancel)?;
    Ok(Array::Logical(if dims[2] > 1 {
        m.with_dims(&dims)?
    } else {
        m
    }))
}

/// Region bounding box: 0-based [min row, min col, min page] and extents.
#[derive(Clone, Copy)]
pub(super) struct BoxInfo {
    pub(super) min: [usize; 3],
    pub(super) size: [usize; 3],
}

impl BoxInfo {
    pub(super) fn len(&self) -> usize {
        self.size[0] * self.size[1] * self.size[2]
    }
    /// Box-local linear index of a global voxel.
    pub(super) fn local(&self, dims: [usize; 3], q: usize) -> usize {
        let (r, c, p) = (
            q % dims[0],
            (q / dims[0]) % dims[1],
            q / (dims[0] * dims[1]),
        );
        (r - self.min[0]) + self.size[0] * ((c - self.min[1]) + self.size[1] * (p - self.min[2]))
    }
}

fn bounds(dims: [usize; 3], list: &[usize]) -> BoxInfo {
    let mut lo = [usize::MAX; 3];
    let mut hi = [0usize; 3];
    for &q in list {
        let s = [
            q % dims[0],
            (q / dims[0]) % dims[1],
            q / (dims[0] * dims[1]),
        ];
        for k in 0..3 {
            lo[k] = lo[k].min(s[k]);
            hi[k] = hi[k].max(s[k]);
        }
    }
    if list.is_empty() {
        return BoxInfo {
            min: [0; 3],
            size: [0; 3],
        };
    }
    BoxInfo {
        min: lo,
        size: [hi[0] - lo[0] + 1, hi[1] - lo[1] + 1, hi[2] - lo[2] + 1],
    }
}

fn measure_all(
    e: &Engine,
    regions: &Regions,
    v: Option<&Img>,
    v_typed: Option<&TypedArray>,
    props: &[&'static str],
) -> Result<Value> {
    let n = regions.lists.len();
    let dims = regions.dims;
    let needs_mask = props.iter().any(|p| {
        matches!(
            *p,
            "Image" | "ConvexHull" | "ConvexImage" | "ConvexVolume" | "Solidity" | "SurfaceArea"
        )
    });
    let needs_hull = props.iter().any(|p| {
        matches!(
            *p,
            "ConvexHull" | "ConvexImage" | "ConvexVolume" | "Solidity"
        )
    });
    let needs_eigen = props.iter().any(|p| {
        matches!(
            *p,
            "PrincipalAxisLength" | "Orientation" | "EigenVectors" | "EigenValues"
        )
    });
    let needs_coords = needs_eigen
        || props
            .iter()
            .any(|p| matches!(*p, "Centroid" | "WeightedCentroid" | "VoxelList"));
    if needs_mask {
        let mut work = 0usize;
        for (i, list) in regions.lists.iter().enumerate() {
            basic::poll(e, i)?;
            let b = bounds(dims, list);
            let padded = (b.size[0] + 2) * (b.size[1] + 2) * (b.size[2] + 2);
            work = work.saturating_add(padded);
            if work > MAX_BOX_WORK {
                return err(format!(
                    "the bounding-box work of the requested properties exceeds the {MAX_BOX_WORK}-voxel limit; request fewer or smaller regions"
                ));
            }
        }
    }
    let width = |p: &str| match p {
        "Centroid" | "PrincipalAxisLength" | "Orientation" | "WeightedCentroid" => 3,
        "BoundingBox" => 6,
        _ => 1,
    };
    let mut columns: Vec<Column> = props
        .iter()
        .map(|p| match *p {
            "SubarrayIdx" | "Image" | "VoxelIdxList" | "VoxelList" | "EigenVectors"
            | "EigenValues" | "ConvexHull" | "ConvexImage" | "VoxelValues" => {
                Column::Cell(Vec::with_capacity(n))
            }
            "MaxIntensity" | "MinIntensity" => match v_typed {
                Some(t) if t.is_integer() => Column::ClassInt(t.class(), vec![0; n]),
                _ => Column::Class(vec![0.; n]),
            },
            p => Column::Num(width(p), vec![f64::NAN; n * width(p)]),
        })
        .collect();
    let crate_max = crate::matrix::MAX_ELEMENTS;
    let mut out_elements = 0usize;
    for (ri, list) in regions.lists.iter().enumerate() {
        e.check_cancel()?;
        let count = list.len() as f64;
        let b = bounds(dims, list);
        let coords: Vec<[f64; 3]> = if needs_coords && !list.is_empty() {
            admit_scratch(e, list.len(), size_of::<[f64; 3]>())?;
            list.iter()
                .map(|&q| {
                    let (r, c, p) = (
                        q % dims[0],
                        (q / dims[0]) % dims[1],
                        q / (dims[0] * dims[1]),
                    );
                    [(c + 1) as f64, (r + 1) as f64, (p + 1) as f64]
                })
                .collect()
        } else {
            Vec::new()
        };
        let centroid = if needs_coords {
            measure::mean(&coords)
        } else {
            [f64::NAN; 3]
        };
        let mask: Vec<bool> = if needs_mask && !list.is_empty() {
            let mut m = vec![false; b.len()];
            for &q in list {
                m[b.local(dims, q)] = true;
            }
            m
        } else {
            Vec::new()
        };
        let eigen = (needs_eigen && !list.is_empty()).then(|| measure::eigen(&coords, centroid));
        let convex = if needs_hull && !list.is_empty() {
            Some(hull::convex(e, dims, &b, &mask)?)
        } else {
            None
        };
        let values: Vec<f64> = match v {
            Some(img) => list.iter().map(|&q| img.data[q]).collect(),
            None => Vec::new(),
        };
        let bbox_vol = (b.size[0] * b.size[1] * b.size[2]) as f64;
        for (col, p) in columns.iter_mut().zip(props) {
            let scalar = |x: f64| vec![x];
            let nums: Option<Vec<f64>> = match *p {
                "Volume" => Some(scalar(count)),
                "Centroid" => (!list.is_empty()).then(|| centroid.to_vec()),
                "BoundingBox" => Some(if list.is_empty() {
                    vec![0.5, 0.5, 0.5, 0., 0., 0.]
                } else {
                    vec![
                        b.min[1] as f64 + 0.5,
                        b.min[0] as f64 + 0.5,
                        b.min[2] as f64 + 0.5,
                        b.size[1] as f64,
                        b.size[0] as f64,
                        b.size[2] as f64,
                    ]
                }),
                "EquivDiameter" => Some(scalar((6. * count / std::f64::consts::PI).cbrt())),
                "Extent" => Some(scalar(count / bbox_vol)),
                "PrincipalAxisLength" => eigen.as_ref().map(|g| g.lengths().to_vec()),
                "Orientation" => eigen.as_ref().map(|g| g.orientation().to_vec()),
                "ConvexVolume" => Some(scalar(convex.as_ref().map_or(0., |h| h.volume as f64))),
                "Solidity" => convex.as_ref().map(|h| scalar(count / h.volume as f64)),
                "SurfaceArea" => Some(scalar(if list.is_empty() {
                    0.
                } else {
                    measure::surface_area(e, b.size, &mask)?
                })),
                "WeightedCentroid" => {
                    (!list.is_empty()).then(|| measure::weighted(&coords, &values).to_vec())
                }
                "MeanIntensity" => {
                    (!list.is_empty()).then(|| scalar(values.iter().sum::<f64>() / count))
                }
                _ => None,
            };
            match col {
                Column::Num(w, data) => {
                    if let Some(x) = nums {
                        for (k, val) in x.into_iter().take(*w).enumerate() {
                            data[k * n + ri] = val;
                        }
                    }
                }
                Column::Class(data) => {
                    let img = v.expect("checked");
                    let max = *p == "MaxIntensity";
                    data[ri] = extremum(&values, max).unwrap_or(match img.kind {
                        Kind::Double | Kind::Typed(crate::NumericClass::Single) => f64::NAN,
                        _ => 0.,
                    });
                }
                Column::ClassInt(_, data) => {
                    let t = v_typed.expect("checked");
                    let max = *p == "MaxIntensity";
                    let iter = list.iter().map(|&q| t.int(q));
                    data[ri] = if max { iter.max() } else { iter.min() }.unwrap_or(0);
                }
                Column::Cell(cells) => {
                    let a = match *p {
                        "SubarrayIdx" => {
                            let mut parts = Vec::with_capacity(3);
                            for k in 0..3 {
                                let r: Vec<f64> =
                                    (0..b.size[k]).map(|i| (b.min[k] + i + 1) as f64).collect();
                                parts.push(Arc::new(row(&r)?));
                            }
                            Array::Cell(CellArray::from_shared(1, 3, parts, &e.cancel)?)
                        }
                        "Image" => logical(e, b.size, &mask)?,
                        "VoxelIdxList" => matrix(
                            list.len(),
                            1,
                            list.iter().map(|&q| (q + 1) as f64).collect(),
                        )?,
                        "VoxelList" => {
                            let mut d = Vec::with_capacity(3 * coords.len());
                            for k in 0..3 {
                                d.extend(coords.iter().map(|c| c[k]));
                            }
                            matrix(coords.len(), 3, d)?
                        }
                        "EigenVectors" => match &eigen {
                            Some(g) => matrix(3, 3, g.vectors_column_major().to_vec())?,
                            None => matrix(0, 0, Vec::new())?,
                        },
                        "EigenValues" => match &eigen {
                            Some(g) => matrix(3, 1, g.values.to_vec())?,
                            None => matrix(0, 0, Vec::new())?,
                        },
                        "ConvexHull" => match &convex {
                            Some(h) => {
                                let mut d = Vec::with_capacity(3 * h.vertices.len());
                                for k in 0..3 {
                                    d.extend(h.vertices.iter().map(|c| c[k] as f64));
                                }
                                matrix(h.vertices.len(), 3, d)?
                            }
                            None => matrix(0, 3, Vec::new())?,
                        },
                        "ConvexImage" => match &convex {
                            Some(h) => logical(e, b.size, &h.image)?,
                            None => logical(e, b.size, &[])?,
                        },
                        "VoxelValues" => {
                            if let Some(t) = v_typed {
                                Array::Typed(t.select_with_cancel(
                                    list.len(),
                                    1,
                                    list,
                                    &e.cancel,
                                )?)
                            } else {
                                let img = v.expect("checked");
                                array_of(
                                    e,
                                    Img {
                                        h: values.len(),
                                        w: 1,
                                        c: 1,
                                        kind: img.kind,
                                        data: values.clone(),
                                    },
                                )?
                            }
                        }
                        _ => unreachable!("checked property"),
                    };
                    out_elements = out_elements.saturating_add(a.len());
                    if out_elements > crate_max {
                        return err(format!("the output exceeds the {crate_max}-element limit"));
                    }
                    cells.push(Arc::new(a));
                }
            }
        }
    }
    let names: Vec<String> = props.iter().map(|p| p.to_string()).collect();
    let mut arrays = Vec::with_capacity(columns.len());
    for col in columns {
        arrays.push(match col {
            Column::Num(w, data) => matrix(n, w, data)?,
            Column::Class(data) => {
                let img = v.expect("checked");
                array_of(
                    e,
                    Img {
                        h: n,
                        w: 1,
                        c: 1,
                        kind: img.kind,
                        data,
                    },
                )?
            }
            Column::ClassInt(class, data) => {
                Array::Typed(TypedArray::from_ints(class, n, 1, data.into_iter())?)
            }
            Column::Cell(cells) => Array::Cell(CellArray::from_shared(n, 1, cells, &e.cancel)?),
        });
    }
    Ok(Value::Container(Array::Table(TableArray::new(
        TableParts::new(names, arrays, n),
    )?)))
}

/// Admit a scratch buffer against the engine's memory budget before allocating.
fn admit_scratch(e: &Engine, count: usize, elem_bytes: usize) -> Result<()> {
    let budget = super::limits::memory_bytes(&e.limits);
    if count
        .checked_mul(elem_bytes)
        .is_none_or(|bytes| bytes > budget)
    {
        return Err(super::limits::memory_error(NAME, &e.limits));
    }
    Ok(())
}

/// Max/min ignoring NaN (NaN only when every value is NaN).
fn extremum(values: &[f64], max: bool) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let best = values
        .iter()
        .copied()
        .filter(|x| !x.is_nan())
        .reduce(|a, b| if max { a.max(b) } else { a.min(b) });
    Some(best.unwrap_or(f64::NAN))
}

fn array_of(e: &Engine, img: Img) -> Result<Array> {
    Ok(match basic::to_value(e, img)? {
        Value::Matrix(m) => Array::Numeric(m),
        Value::Logical(l) => Array::Logical(l),
        Value::Container(a) => a,
        _ => unreachable!("to_value returns arrays"),
    })
}
