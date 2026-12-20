//! 3-D spatial reference: intrinsic x/y/z align with column/row/plane.
//! Doc formulas, independently replicated by tool/refs/image/registration3d.py.
use crate::Result;

#[derive(Clone, Debug, PartialEq)]
pub(in crate::engine) struct Imref3d {
    pub size: [f64; 3],
    pub limits: [[f64; 2]; 3],
}

pub(super) fn image_size(v: &[f64]) -> Result<[f64; 3]> {
    if v.len() != 3
        || v.iter()
            .any(|x| !x.is_finite() || *x < 1. || x.fract() != 0. || *x > 2f64.powi(53))
    {
        return Err("imref3d: ImageSize must be a 3-element vector of positive integers".into());
    }
    Ok([v[0], v[1], v[2]])
}
fn checked_limits(l: [f64; 2]) -> Result<[f64; 2]> {
    if l.iter().any(|x| !x.is_finite()) || l[1] <= l[0] || !(l[1] - l[0]).is_finite() {
        return Err(
            "imref3d: world limits must be finite and increasing with finite extent".into(),
        );
    }
    Ok(l)
}
impl Imref3d {
    pub fn new(size: [f64; 3]) -> Self {
        Self {
            size,
            limits: [
                [0.5, size[1] + 0.5],
                [0.5, size[0] + 0.5],
                [0.5, size[2] + 0.5],
            ],
        }
    }
    pub fn with_limits(size: [f64; 3], limits: [[f64; 2]; 3]) -> Result<Self> {
        for l in limits {
            checked_limits(l)?;
        }
        let r = Self { size, limits };
        if r.extents().iter().any(|x| *x <= 0.) {
            return Err("imref3d: pixel extents must be positive".into());
        }
        Ok(r)
    }
    pub fn with_extents(size: [f64; 3], extents: [f64; 3]) -> Result<Self> {
        if extents.iter().any(|x| !x.is_finite() || *x <= 0.) {
            return Err("imref3d: pixel extents must be positive finite scalars".into());
        }
        let lengths = [size[1], size[0], size[2]];
        Self::with_limits(
            size,
            std::array::from_fn(|j| [0.5 * extents[j], (lengths[j] + 0.5) * extents[j]]),
        )
    }
    pub fn extents(&self) -> [f64; 3] {
        let lengths = [self.size[1], self.size[0], self.size[2]];
        std::array::from_fn(|j| (self.limits[j][1] - self.limits[j][0]) / lengths[j])
    }
    pub fn world_to_intrinsic(&self, p: [f64; 3]) -> [f64; 3] {
        let d = self.extents();
        std::array::from_fn(|j| 0.5 + (p[j] - self.limits[j][0]) / d[j])
    }
    pub fn intrinsic_to_world(&self, p: [f64; 3]) -> [f64; 3] {
        let d = self.extents();
        std::array::from_fn(|j| self.limits[j][0] + (p[j] - 0.5) * d[j])
    }
    pub fn contains(&self, p: [f64; 3]) -> bool {
        (0..3).all(|j| self.limits[j][0] <= p[j] && p[j] <= self.limits[j][1])
    }
    pub fn world_to_subscript(&self, p: [f64; 3]) -> [f64; 3] {
        if !self.contains(p) {
            return [f64::NAN; 3];
        }
        let q = self.world_to_intrinsic(p);
        [
            q[1].round().clamp(1., self.size[0]),
            q[0].round().clamp(1., self.size[1]),
            q[2].round().clamp(1., self.size[2]),
        ]
    }
    pub const PROPERTIES: [&'static str; 13] = [
        "XWorldLimits",
        "YWorldLimits",
        "ZWorldLimits",
        "ImageSize",
        "PixelExtentInWorldX",
        "PixelExtentInWorldY",
        "PixelExtentInWorldZ",
        "ImageExtentInWorldX",
        "ImageExtentInWorldY",
        "ImageExtentInWorldZ",
        "XIntrinsicLimits",
        "YIntrinsicLimits",
        "ZIntrinsicLimits",
    ];
    pub fn property(&self, name: &str) -> Option<Vec<f64>> {
        if name == "ImageSize" {
            return Some(self.size.to_vec());
        }
        for (j, axis) in ["X", "Y", "Z"].iter().enumerate() {
            if name == format!("{axis}WorldLimits") {
                return Some(self.limits[j].to_vec());
            }
            if name == format!("PixelExtentInWorld{axis}") {
                return Some(vec![self.extents()[j]]);
            }
            if name == format!("ImageExtentInWorld{axis}") {
                return Some(vec![self.limits[j][1] - self.limits[j][0]]);
            }
            if name == format!("{axis}IntrinsicLimits") {
                return Some(vec![
                    0.5,
                    [self.size[1], self.size[0], self.size[2]][j] + 0.5,
                ]);
            }
        }
        None
    }
    pub fn with_property(&self, name: &str, data: &[f64]) -> Result<Self> {
        let mut r = self.clone();
        match name {
            "ImageSize" => r.size = image_size(data)?,
            "XWorldLimits" | "YWorldLimits" | "ZWorldLimits" => {
                if data.len() != 2 {
                    return Err("imref3d: world limits must be 2-element vectors".into());
                }
                let j = match name {
                    "XWorldLimits" => 0,
                    "YWorldLimits" => 1,
                    _ => 2,
                };
                r.limits[j] = checked_limits([data[0], data[1]])?;
            }
            _ => {
                return Err(format!(
                    "You cannot set the read-only property '{name}' of imref3d."
                ));
            }
        }
        Self::with_limits(r.size, r.limits)
    }
}
