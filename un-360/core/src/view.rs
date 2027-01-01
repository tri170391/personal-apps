use std::f64::consts::PI;

use crate::gpano::PanoGeometry;

/// Diagonal of a 36 x 24 mm full-frame sensor, for 35 mm equivalent focal
/// length conversions.
pub const FULL_FRAME_DIAGONAL_MM: f64 = 43.266_615_305_567_87;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aspect {
    R16x9,
    R4x3,
    R1x1,
}

impl Aspect {
    pub const ALL: [Self; 3] = [Self::R16x9, Self::R4x3, Self::R1x1];

    pub fn ratio(self) -> f64 {
        self.numerator() as f64 / self.denominator() as f64
    }

    pub fn numerator(self) -> u32 {
        match self {
            Self::R16x9 => 16,
            Self::R4x3 => 4,
            Self::R1x1 => 1,
        }
    }

    pub fn denominator(self) -> u32 {
        match self {
            Self::R16x9 => 9,
            Self::R4x3 => 3,
            Self::R1x1 => 1,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::R16x9 => "16:9",
            Self::R4x3 => "4:3",
            Self::R1x1 => "1:1",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        match label.trim() {
            "16:9" | "16x9" | "16/9" => Some(Self::R16x9),
            "4:3" | "4x3" | "4/3" => Some(Self::R4x3),
            "1:1" | "1x1" | "1/1" => Some(Self::R1x1),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vec3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Vec3 {
    pub const fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }

    fn dot(self, other: Self) -> f64 {
        self.x * other.x + self.y * other.y + self.z * other.z
    }

    fn cross(self, other: Self) -> Self {
        Self {
            x: self.y * other.z - self.z * other.y,
            y: self.z * other.x - self.x * other.z,
            z: self.x * other.y - self.y * other.x,
        }
    }

    pub fn length(self) -> f64 {
        self.dot(self).sqrt()
    }

    pub fn normalized(self) -> Option<Self> {
        let length = self.length();
        if length > 0.0 {
            Some(Self::new(self.x / length, self.y / length, self.z / length))
        } else {
            None
        }
    }
}

impl std::ops::Neg for Vec3 {
    type Output = Self;

    fn neg(self) -> Self::Output {
        Self::new(-self.x, -self.y, -self.z)
    }
}

impl std::ops::Mul<f64> for Vec3 {
    type Output = Self;

    fn mul(self, scale: f64) -> Self::Output {
        Self::new(self.x * scale, self.y * scale, self.z * scale)
    }
}

/// Unit quaternion using the same rotation order as the design:
/// `R = R_y(yaw) * R_x(-pitch) * R_z(roll)`. It maps view-space directions
/// into source-sphere directions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quat {
    pub w: f64,
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Quat {
    pub const IDENTITY: Self = Self {
        w: 1.0,
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };

    fn from_rotation_x(angle: f64) -> Self {
        let half = angle / 2.0;
        Self {
            w: half.cos(),
            x: half.sin(),
            y: 0.0,
            z: 0.0,
        }
    }

    fn from_rotation_y(angle: f64) -> Self {
        let half = angle / 2.0;
        Self {
            w: half.cos(),
            x: 0.0,
            y: half.sin(),
            z: 0.0,
        }
    }

    fn from_rotation_z(angle: f64) -> Self {
        let half = angle / 2.0;
        Self {
            w: half.cos(),
            x: 0.0,
            y: 0.0,
            z: half.sin(),
        }
    }

    pub fn from_euler(yaw_rad: f64, pitch_rad: f64, roll_rad: f64) -> Self {
        Self::from_rotation_y(yaw_rad)
            .mul(Self::from_rotation_x(-pitch_rad))
            .mul(Self::from_rotation_z(roll_rad))
            .normalize()
    }

    fn mul(self, other: Self) -> Self {
        Self {
            w: self.w * other.w - self.x * other.x - self.y * other.y - self.z * other.z,
            x: self.w * other.x + self.x * other.w + self.y * other.z - self.z * other.y,
            y: self.w * other.y - self.x * other.z + self.y * other.w + self.z * other.x,
            z: self.w * other.z + self.x * other.y - self.y * other.x + self.z * other.w,
        }
    }

    fn dot(self, other: Self) -> f64 {
        self.w * other.w + self.x * other.x + self.y * other.y + self.z * other.z
    }

    fn normalize(self) -> Self {
        let length = self.dot(self).sqrt();
        Self {
            w: self.w / length,
            x: self.x / length,
            y: self.y / length,
            z: self.z / length,
        }
    }

    fn negated(self) -> Self {
        Self {
            w: -self.w,
            x: -self.x,
            y: -self.y,
            z: -self.z,
        }
    }

    pub fn to_mat3(self) -> [[f64; 3]; 3] {
        let (w, x, y, z) = (self.w, self.x, self.y, self.z);
        [
            [
                1.0 - 2.0 * (y * y + z * z),
                2.0 * (x * y - w * z),
                2.0 * (x * z + w * y),
            ],
            [
                2.0 * (x * y + w * z),
                1.0 - 2.0 * (x * x + z * z),
                2.0 * (y * z - w * x),
            ],
            [
                2.0 * (x * z - w * y),
                2.0 * (y * z + w * x),
                1.0 - 2.0 * (x * x + y * y),
            ],
        ]
    }

    pub fn rotate(self, vector: Vec3) -> Vec3 {
        let matrix = self.to_mat3();
        Vec3::new(
            matrix[0][0] * vector.x + matrix[0][1] * vector.y + matrix[0][2] * vector.z,
            matrix[1][0] * vector.x + matrix[1][1] * vector.y + matrix[1][2] * vector.z,
            matrix[2][0] * vector.x + matrix[2][1] * vector.y + matrix[2][2] * vector.z,
        )
    }

    pub fn yaw_pitch_roll(self) -> (f64, f64, f64) {
        let matrix = self.to_mat3();
        let yaw = matrix[0][2].atan2(matrix[2][2]);
        let pitch = matrix[1][2].clamp(-1.0, 1.0).asin();
        let roll = matrix[1][0].atan2(matrix[1][1]);
        (yaw, pitch, roll)
    }

    pub fn slerp(self, other: Self, fraction: f64) -> Self {
        let mut other = other;
        let mut dot = self.dot(other);
        if dot < 0.0 {
            other = other.negated();
            dot = -dot;
        }
        if dot > 0.9995 {
            return Self {
                w: self.w + (other.w - self.w) * fraction,
                x: self.x + (other.x - self.x) * fraction,
                y: self.y + (other.y - self.y) * fraction,
                z: self.z + (other.z - self.z) * fraction,
            }
            .normalize();
        }
        let theta = dot.clamp(-1.0, 1.0).acos();
        let sin_theta = theta.sin();
        let weight_from = ((1.0 - fraction) * theta).sin() / sin_theta;
        let weight_to = (fraction * theta).sin() / sin_theta;
        Self {
            w: self.w * weight_from + other.w * weight_to,
            x: self.x * weight_from + other.x * weight_to,
            y: self.y * weight_from + other.y * weight_to,
            z: self.z * weight_from + other.z * weight_to,
        }
    }
}

/// Camera state. `hfov_rad` is the horizontal field of view and is the
/// canonical camera value; the projection and aspect choose how it maps to a
/// frame. Output pixel dimensions are derived.
#[derive(Debug, Clone, PartialEq)]
pub struct View {
    pub orientation: Quat,
    pub hfov_rad: f64,
    pub aspect: Aspect,
    pub projection: Projection,
}

/// Output projection. Rectilinear preserves straight scene lines; cylindrical
/// uses uniform longitude/latitude spacing, producing a cropped cylinder;
/// stereographic is conformal and remains finite beyond a hemisphere.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Projection {
    #[default]
    Rectilinear,
    Cylindrical,
    Stereographic,
}

impl Projection {
    pub fn label(self) -> &'static str {
        match self {
            Self::Rectilinear => "rectilinear",
            Self::Cylindrical => "cylindrical",
            Self::Stereographic => "stereographic",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        match label {
            "rectilinear" => Some(Self::Rectilinear),
            "cylindrical" => Some(Self::Cylindrical),
            "stereographic" => Some(Self::Stereographic),
            _ => None,
        }
    }
}

impl View {
    pub fn from_euler(
        yaw_rad: f64,
        pitch_rad: f64,
        roll_rad: f64,
        hfov_rad: f64,
        aspect: Aspect,
    ) -> Self {
        Self {
            orientation: Quat::from_euler(yaw_rad, pitch_rad, roll_rad),
            hfov_rad,
            aspect,
            projection: Projection::Rectilinear,
        }
    }

    pub fn with_projection(mut self, projection: Projection) -> Self {
        self.projection = projection;
        self
    }

    pub fn yaw_pitch_roll_rad(&self) -> (f64, f64, f64) {
        self.orientation.yaw_pitch_roll()
    }

    pub fn vertical_fov_rad(&self) -> f64 {
        match self.projection {
            Projection::Rectilinear => {
                2.0 * ((self.hfov_rad / 2.0).tan() / self.aspect.ratio()).atan()
            }
            Projection::Cylindrical => self.hfov_rad / self.aspect.ratio(),
            Projection::Stereographic => {
                let quarter = (self.hfov_rad / 4.0).tan();
                4.0 * (quarter / self.aspect.ratio()).atan()
            }
        }
    }

    pub fn fov_is_valid(&self) -> bool {
        let horizontal_valid = match self.projection {
            Projection::Rectilinear => self.hfov_rad < PI,
            Projection::Cylindrical => self.hfov_rad < 2.0 * PI,
            Projection::Stereographic => self.hfov_rad < 2.0 * PI,
        };
        self.hfov_rad.is_finite()
            && self.hfov_rad > 0.0
            && horizontal_valid
            && self.vertical_fov_rad().is_finite()
            && self.vertical_fov_rad() < PI
    }

    /// Direction in source coordinates for normalised viewport coordinates
    /// `u, v` in [-1, 1], where +x is right and +y is up.
    pub fn ray_dir(&self, u: f64, v: f64) -> Vec3 {
        let camera = match self.projection {
            Projection::Rectilinear => {
                let tangent = (self.hfov_rad / 2.0).tan();
                let x = u * tangent;
                let y = v * tangent / self.aspect.ratio();
                let length = (x * x + y * y + 1.0).sqrt();
                Vec3::new(x / length, y / length, 1.0 / length)
            }
            Projection::Cylindrical => {
                let longitude = u * self.hfov_rad / 2.0;
                let latitude = v * self.vertical_fov_rad() / 2.0;
                Vec3::new(
                    longitude.sin() * latitude.cos(),
                    latitude.sin(),
                    longitude.cos() * latitude.cos(),
                )
            }
            Projection::Stereographic => {
                let quarter = (self.hfov_rad / 4.0).tan();
                let x = 2.0 * u * quarter;
                let y = 2.0 * v * quarter / self.aspect.ratio();
                let radius_squared = x * x + y * y;
                let denominator = 4.0 + radius_squared;
                Vec3::new(
                    4.0 * x / denominator,
                    4.0 * y / denominator,
                    (4.0 - radius_squared) / denominator,
                )
            }
        };
        self.orientation.rotate(camera)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SourcePoint {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OutputPlan {
    pub width: u32,
    pub height: u32,
    pub focal_px: f64,
    pub hfov_rad: f64,
    pub vfov_rad: f64,
    pub aspect: Aspect,
}

impl PanoGeometry {
    /// Source vector for the initial view. Yaw starts at 0, independent of
    /// PoseHeadingDegrees. Pitch and roll are rotated to level the horizon;
    /// the horizon bar shows the original pose roll value, so a positive bar
    /// value corresponds to a negative view roll.
    pub fn initial_view(&self, hfov_rad: f64, aspect: Aspect) -> View {
        View::from_euler(
            0.0,
            -self.pose.pitch_rad(),
            -self.pose.roll_rad(),
            hfov_rad,
            aspect,
        )
    }

    /// Initial view for a particular crop. A full sphere keeps the forward
    /// centre; a partial crop starts aimed at the middle of the available
    /// coverage so that reset cannot start outside the source. Roll is still
    /// corrected from PoseRollDegrees. For partial crops the crop geometry
    /// already locates the image direction, so PosePitchDegrees is not added
    /// on top of that centre.
    pub fn initial_view_for_coverage(&self, hfov_rad: f64, aspect: Aspect) -> View {
        if self.covers_full_sphere() {
            return self.initial_view(hfov_rad, aspect);
        }
        let (yaw, pitch) = self.coverage_center_rad();
        View::from_euler(yaw, pitch, -self.pose.roll_rad(), hfov_rad, aspect)
    }

    /// Longitude/latitude in radians of the centre of the available GPano
    /// crop. For a full sphere this is the forward direction.
    pub fn coverage_center_rad(&self) -> (f64, f64) {
        if self.covers_full_sphere() {
            return (0.0, 0.0);
        }
        let centre_x = (self.left + self.crop_w / 2.0).rem_euclid(self.full_w);
        let centre_y = self.top + self.crop_h / 2.0;
        let longitude = (centre_x / self.full_w - 0.5) * 2.0 * PI;
        let latitude = ((0.5 - centre_y / self.full_h) * PI).clamp(-PI / 2.0, PI / 2.0);
        (longitude, latitude)
    }

    /// Map a source-sphere direction to scaled source pixel coordinates.
    /// Returns None outside the available crop. Full-width crops only wrap;
    /// partial crops never do.
    pub fn source_point_for_direction(&self, direction: Vec3) -> Option<SourcePoint> {
        let direction = direction.normalized()?;
        let longitude = direction.x.atan2(direction.z);
        let latitude = direction.y.clamp(-1.0, 1.0).asin();

        let mut x_full = (longitude / (2.0 * PI) + 0.5) * self.full_w;
        if self.wraps_longitude {
            x_full = x_full.rem_euclid(self.full_w);
        }
        let mut x = x_full - self.left;
        if self.wraps_longitude {
            if x < 0.0 {
                x += self.full_w;
            }
            if x >= self.full_w {
                x -= self.full_w;
            }
        }
        let y = (0.5 - latitude / PI) * self.full_h - self.top;

        let epsilon = 1e-9 * self.full_w.max(self.full_h).max(1.0);
        if x < -epsilon || x > self.crop_w + epsilon || y < -epsilon || y > self.crop_h + epsilon {
            return None;
        }
        Some(SourcePoint { x, y })
    }

    pub fn direction_is_covered(&self, direction: Vec3) -> bool {
        self.source_point_for_direction(direction).is_some()
    }

    /// Conservative full-frame coverage check. The viewport rectangle is
    /// sampled on an inclusive grid, including all four edges and corners.
    pub fn is_fully_covered(&self, view: &View) -> bool {
        if !view.fov_is_valid() {
            return false;
        }
        const GRID: usize = 32;
        for iy in 0..=GRID {
            let v = (iy as f64 / GRID as f64) * 2.0 - 1.0;
            for ix in 0..=GRID {
                let u = (ix as f64 / GRID as f64) * 2.0 - 1.0;
                if !self.direction_is_covered(view.ray_dir(u, v)) {
                    return false;
                }
            }
        }
        true
    }

    /// Move from a known-valid view toward a target, stopping at the first
    /// coverage violation. Together with command clamping this prevents any
    /// pan, zoom or roll from framing missing source pixels. If the target is
    /// already covered it is returned unchanged.
    pub fn clamp_transition(&self, from: &View, target: &View) -> View {
        if from.aspect != target.aspect {
            return if self.is_fully_covered(target) {
                target.clone()
            } else {
                from.clone()
            };
        }
        if self.is_fully_covered(target) {
            return target.clone();
        }
        if !self.is_fully_covered(from) {
            return from.clone();
        }

        let mut low = 0.0;
        let mut high = 1.0;
        for _ in 0..24 {
            let middle = (low + high) / 2.0;
            let candidate = View {
                orientation: from.orientation.slerp(target.orientation, middle),
                hfov_rad: from.hfov_rad + (target.hfov_rad - from.hfov_rad) * middle,
                aspect: from.aspect,
                projection: from.projection,
            };
            if self.is_fully_covered(&candidate) {
                low = middle;
            } else {
                high = middle;
            }
        }
        View {
            orientation: from.orientation.slerp(target.orientation, low),
            hfov_rad: from.hfov_rad + (target.hfov_rad - from.hfov_rad) * low,
            aspect: from.aspect,
            projection: from.projection,
        }
    }

    /// Highest integer output resolution (on the selected aspect ratio's
    /// integer grid) whose center angular sampling density matches the
    /// source's native density. This is max-detail planning. Rectilinear
    /// off-axis sampling density rises with radius, so corners may be
    /// upsampled; cylindrical uses uniform longitude/latitude spacing. The
    /// native density is derived from the full-sphere width, not from the
    /// cropped source width.
    pub fn plan_output(&self, view: &View) -> Option<OutputPlan> {
        if !view.fov_is_valid() {
            return None;
        }
        let source_density = self.full_w / (2.0 * PI);
        let tangent_h = (view.hfov_rad / 2.0).tan();
        let tangent_quarter = (view.hfov_rad / 4.0).tan();
        let (width_real, focal_denominator) = match view.projection {
            Projection::Rectilinear => (2.0 * source_density * tangent_h, 2.0 * tangent_h),
            Projection::Cylindrical => (source_density * view.hfov_rad, view.hfov_rad),
            Projection::Stereographic => {
                (4.0 * source_density * tangent_quarter, 4.0 * tangent_quarter)
            }
        };
        if !width_real.is_finite() || width_real < 1.0 {
            return None;
        }

        let numerator = view.aspect.numerator() as u64;
        let denominator = view.aspect.denominator() as u64;
        let width_floor = width_real.floor().min(f64::from(u32::MAX) as f64) as u64;
        let mut width = (width_floor / numerator) * numerator;

        while width >= numerator {
            let height = (width / numerator) * denominator;
            if width > 0 && height > 0 && width <= u64::from(u32::MAX) {
                let focal = width as f64 / focal_denominator;
                if focal <= source_density * (1.0 + 1e-9) {
                    return Some(OutputPlan {
                        width: width as u32,
                        height: height as u32,
                        focal_px: focal,
                        hfov_rad: view.hfov_rad,
                        vfov_rad: view.vertical_fov_rad(),
                        aspect: view.aspect,
                    });
                }
            }
            width -= numerator;
        }
        None
    }

    /// Largest horizontal FOV whose output plan still exists, using a known
    /// valid initial field of view and a caller-supplied hard guard.
    /// Orientation does not affect output planning, so a neutral orientation
    /// is used for the probes. `initial_hfov_rad` must already plan.
    pub fn max_output_hfov(
        &self,
        aspect: Aspect,
        initial_hfov_rad: f64,
        hard_max_rad: f64,
        projection: Projection,
    ) -> f64 {
        let view = |hfov_rad| {
            View::from_euler(0.0, 0.0, 0.0, hfov_rad, aspect).with_projection(projection)
        };
        if self.plan_output(&view(hard_max_rad)).is_some() {
            return hard_max_rad;
        }
        let mut low = initial_hfov_rad.min(hard_max_rad);
        let mut high = hard_max_rad;
        for _ in 0..48 {
            let middle = 0.5 * (low + high);
            if self.plan_output(&view(middle)).is_some() {
                low = middle;
            } else {
                high = middle;
            }
        }
        low
    }

    /// Horizontal FOV at which a frame `frame_width` pixels wide reaches
    /// the source's native center pixel density (1:1). Zooming in any farther
    /// upsamples the source at the frame center. This is the source-density
    /// half of the center-native planning condition, applied to the preview
    /// frame width instead of the export plan width.
    pub fn native_detail_min_hfov(
        &self,
        projection: Projection,
        frame_width: u32,
    ) -> Option<f64> {
        if frame_width == 0 {
            return None;
        }
        let source_density = self.full_w / (2.0 * PI);
        if !source_density.is_finite() || source_density <= 0.0 {
            return None;
        }
        let width = frame_width as f64;
        let hfov = match projection {
            Projection::Rectilinear => 2.0 * (width / (2.0 * source_density)).atan(),
            Projection::Cylindrical => width / source_density,
            Projection::Stereographic => {
                4.0 * (width / (4.0 * source_density)).atan()
            }
        };
        if hfov.is_finite() && hfov > 0.0 {
            Some(hfov)
        } else {
            None
        }
    }
}

/// Horizontal field of view for a 35 mm-equivalent focal length (diagonal
/// convention) and an output aspect ratio.
pub fn hfov_from_35mm_equiv(focal_35mm: f64, aspect: Aspect) -> Option<f64> {
    if !focal_35mm.is_finite() || focal_35mm <= 0.0 {
        return None;
    }
    let tangent_diagonal = (FULL_FRAME_DIAGONAL_MM / 2.0) / focal_35mm;
    let ratio = aspect.ratio();
    let tangent_h = tangent_diagonal / (1.0 + 1.0 / (ratio * ratio)).sqrt();
    Some(2.0 * tangent_h.atan())
}

/// 35 mm-equivalent focal length (diagonal convention) for a horizontal FOV.
pub fn focal_35mm_equiv_from_hfov(hfov_rad: f64, aspect: Aspect) -> Option<f64> {
    if !hfov_rad.is_finite() || hfov_rad <= 0.0 || hfov_rad >= PI {
        return None;
    }
    let tangent_h = (hfov_rad / 2.0).tan();
    let ratio = aspect.ratio();
    let tangent_diagonal = tangent_h * (1.0 + 1.0 / (ratio * ratio)).sqrt();
    if tangent_diagonal <= 0.0 {
        return None;
    }
    Some((FULL_FRAME_DIAGONAL_MM / 2.0) / tangent_diagonal)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpano::{Pose, ValidationState};

    fn approx(left: f64, right: f64, tolerance: f64) {
        assert!(
            (left - right).abs() <= tolerance,
            "{left} vs {right} (tolerance {tolerance})"
        );
    }

    fn geometry(
        full_w: f64,
        full_h: f64,
        crop_w: f64,
        crop_h: f64,
        left: f64,
        top: f64,
        pose: Pose,
    ) -> PanoGeometry {
        PanoGeometry {
            full_w,
            full_h,
            crop_w,
            crop_h,
            left,
            top,
            source_w: crop_w as u32,
            source_h: crop_h as u32,
            wraps_longitude: (crop_w - full_w).abs() <= full_w * 0.005,
            exif_orientation: 1,
            pose,
            use_panorama_viewer: Some(true),
            warnings: Vec::new(),
            state: ValidationState::Ok,
        }
    }

    fn full_geometry() -> PanoGeometry {
        geometry(8000.0, 4000.0, 8000.0, 4000.0, 0.0, 0.0, Pose::default())
    }

    #[test]
    fn quaternion_round_trips_yaw_pitch_roll() {
        let q = Quat::from_euler(0.3, -0.2, 0.4);
        let (yaw, pitch, roll) = q.yaw_pitch_roll();
        approx(yaw, 0.3, 1e-9);
        approx(pitch, -0.2, 1e-9);
        approx(roll, 0.4, 1e-9);
    }

    #[test]
    fn positive_pitch_looks_up_and_positive_yaw_turns_right() {
        let upward = View::from_euler(0.0, 0.2, 0.0, PI / 3.0, Aspect::R16x9);
        let direction = upward.ray_dir(0.0, 0.0);
        approx(direction.y.asin(), 0.2, 1e-9);

        let right = View::from_euler(0.3, 0.0, 0.0, PI / 3.0, Aspect::R16x9);
        let direction = right.ray_dir(0.0, 0.0);
        approx(direction.x.atan2(direction.z), 0.3, 1e-9);
    }

    #[test]
    fn full_sphere_is_covered_in_all_directions() {
        let geometry = full_geometry();
        let view = View::from_euler(0.6, 0.1, 0.05, 100.0_f64.to_radians(), Aspect::R16x9);
        assert!(geometry.is_fully_covered(&view));
    }

    #[test]
    fn partial_pano_rejects_a_view_beyond_its_crop() {
        let geometry = geometry(8000.0, 4000.0, 4000.0, 2000.0, 1000.0, 1000.0, Pose::default());
        let inside = View::from_euler(0.0, 0.0, 0.0, 30.0_f64.to_radians(), Aspect::R16x9);
        assert!(geometry.is_fully_covered(&inside));
        let outside = View::from_euler(90.0_f64.to_radians(), 0.0, 0.0, 30.0_f64.to_radians(), Aspect::R16x9);
        assert!(!geometry.is_fully_covered(&outside));
    }

    #[test]
    fn transition_clamp_stops_at_the_coverage_boundary() {
        let geometry = geometry(8000.0, 4000.0, 4000.0, 2000.0, 1000.0, 1000.0, Pose::default());
        let from = View::from_euler(0.0, 0.0, 0.0, 30.0_f64.to_radians(), Aspect::R16x9);
        let target = View::from_euler(90.0_f64.to_radians(), 0.0, 0.0, 30.0_f64.to_radians(), Aspect::R16x9);
        let clamped = geometry.clamp_transition(&from, &target);
        assert!(geometry.is_fully_covered(&clamped));
        assert_ne!(clamped, target);
        let (yaw, _, _) = clamped.yaw_pitch_roll_rad();
        assert!(yaw > 0.0 && yaw < 90.0_f64.to_radians());
    }

    #[test]
    fn output_plan_uses_center_source_density_and_upsamples_corners() {
        let geometry = full_geometry();
        let view = View::from_euler(0.0, 0.0, 0.0, 90.0_f64.to_radians(), Aspect::R16x9);
        let plan = geometry.plan_output(&view).expect("native plan");
        assert_eq!(plan.width, 2544);
        assert_eq!(plan.height, 1431);
        assert_eq!(plan.height, plan.width / 16 * 9);
        let source_density = geometry.full_w / (2.0 * PI);
        assert!(plan.focal_px <= source_density * (1.0 + 1e-9));
        let radius = 0.5 * (plan.width as f64).hypot(plan.height as f64);
        let corner_density = plan.focal_px + radius * radius / plan.focal_px;
        assert!(corner_density > source_density);
    }

    #[test]
    fn fifty_megapixel_field_plan_uses_center_density() {
        let geometry = geometry(10000.0, 5000.0, 10000.0, 5000.0, 0.0, 0.0, Pose::default());
        let view = View::from_euler(0.0, 0.0, 0.0, 60.0_f64.to_radians(), Aspect::R16x9);
        let plan = geometry.plan_output(&view).expect("max-detail plan");
        assert_eq!(plan.width, 1824);
        assert_eq!(plan.height, 1026);
        let source_density = geometry.full_w / (2.0 * PI);
        assert!(plan.focal_px <= source_density * (1.0 + 1e-9));
    }

    #[test]
    fn cylindrical_plan_uses_uniform_longitude_spacing() {
        let geometry = full_geometry();
        let view = View::from_euler(0.0, 0.0, 0.0, 90.0_f64.to_radians(), Aspect::R16x9)
            .with_projection(Projection::Cylindrical);
        let plan = geometry.plan_output(&view).expect("cylindrical plan");
        assert_eq!(plan.width, 2000);
        assert_eq!(plan.height, 1125);
        approx(view.vertical_fov_rad(), 90.0_f64.to_radians() / (16.0 / 9.0), 1e-12);
        let direction = view.ray_dir(0.5, 0.0);
        approx(direction.x / direction.z, (22.5_f64).to_radians().tan(), 1e-12);
    }

    #[test]
    fn cylindrical_plan_allows_hfov_over_180() {
        let geometry = full_geometry();
        let view = View::from_euler(0.0, 0.0, 0.0, 200.0_f64.to_radians(), Aspect::R16x9)
            .with_projection(Projection::Cylindrical);
        let plan = geometry.plan_output(&view).expect("wide cylindrical plan");
        assert_eq!(plan.width, 4432);
        assert_eq!(plan.height, 2493);
        let initial = hfov_from_35mm_equiv(24.0, Aspect::R16x9).unwrap();
        let maximum = geometry.max_output_hfov(
            Aspect::R16x9,
            initial,
            (359.99_f64).to_radians(),
            Projection::Cylindrical,
        );
        assert!(maximum > 180.0_f64.to_radians());
        assert!(maximum < 359.99_f64.to_radians());
        assert!(geometry
            .plan_output(&View::from_euler(0.0, 0.0, 0.0, maximum, Aspect::R16x9)
                .with_projection(Projection::Cylindrical))
            .is_some());
        assert!(geometry
            .plan_output(&View::from_euler(0.0, 0.0, 0.0, maximum + 1e-5, Aspect::R16x9)
                .with_projection(Projection::Cylindrical))
            .is_none());
    }


    #[test]
    fn stereographic_plan_allows_hfov_over_180() {
        let geometry = full_geometry();
        let view = View::from_euler(0.0, 0.0, 0.0, 200.0_f64.to_radians(), Aspect::R16x9)
            .with_projection(Projection::Stereographic);
        let plan = geometry.plan_output(&view).expect("stereographic plan");
        assert_eq!(plan.width, 6064);
        assert_eq!(plan.height, 3411);
        let source_density = geometry.full_w / (2.0 * PI);
        assert!(plan.focal_px <= source_density * (1.0 + 1e-9));
        approx(
            view.vertical_fov_rad(),
            4.0 * ((50.0_f64.to_radians()).tan() / (16.0 / 9.0)).atan(),
            1e-12,
        );
        let direction = view.ray_dir(1.0, 0.0);
        approx(direction.x / direction.z, 100.0_f64.to_radians().tan(), 1e-12);
    }

    #[test]
    fn stereographic_maximum_hfov_is_limited_by_vertical_fov() {
        let geometry = full_geometry();
        let initial = hfov_from_35mm_equiv(24.0, Aspect::R16x9).unwrap();
        let maximum = geometry.max_output_hfov(
            Aspect::R16x9,
            initial,
            (359.99_f64).to_radians(),
            Projection::Stereographic,
        );
        let expected = 4.0 * (16.0_f64 / 9.0).atan();
        assert!(maximum > 200.0_f64.to_radians());
        assert!(maximum < expected);
        assert!(expected - maximum < 1e-6);
        assert!(geometry
            .plan_output(&View::from_euler(0.0, 0.0, 0.0, maximum, Aspect::R16x9)
                .with_projection(Projection::Stereographic))
            .is_some());
        assert!(geometry
            .plan_output(&View::from_euler(0.0, 0.0, 0.0, maximum + 1e-5, Aspect::R16x9)
                .with_projection(Projection::Stereographic))
            .is_none());
    }

    #[test]
    fn square_plan_stays_square() {
        let geometry = full_geometry();
        let view = View::from_euler(0.0, 0.0, 0.0, 60.0_f64.to_radians(), Aspect::R1x1);
        let plan = geometry.plan_output(&view).expect("native plan");
        assert_eq!(plan.width, plan.height);
    }

    #[test]
    fn invalid_or_extreme_fov_has_no_plan() {
        let geometry = full_geometry();
        let invalid = View::from_euler(0.0, 0.0, 0.0, 180.0_f64.to_radians(), Aspect::R16x9);
        assert!(geometry.plan_output(&invalid).is_none());
    }

    #[test]
    fn maximum_hfov_reaches_the_hard_guard_with_center_native_plans() {
        let geometry = full_geometry();
        let initial = hfov_from_35mm_equiv(24.0, Aspect::R16x9).unwrap();
        let hard_max = 179.99_f64.to_radians();
        assert!(geometry
            .plan_output(&View::from_euler(0.0, 0.0, 0.0, initial, Aspect::R16x9))
            .is_some());
        assert!(geometry
            .plan_output(&View::from_euler(0.0, 0.0, 0.0, hard_max, Aspect::R16x9))
            .is_some());
        let maximum = geometry.max_output_hfov(Aspect::R16x9, initial, hard_max, Projection::Rectilinear);
        assert_eq!(maximum, hard_max);
    }

    #[test]
    fn maximum_hfov_can_reach_the_hard_guard() {
        let geometry = geometry(1_000_000.0, 500_000.0, 1_000_000.0, 500_000.0, 0.0, 0.0, Pose::default());
        let initial = hfov_from_35mm_equiv(24.0, Aspect::R16x9).unwrap();
        let hard_max = 179.99_f64.to_radians();
        assert_eq!(
            geometry.max_output_hfov(Aspect::R16x9, initial, hard_max, Projection::Rectilinear),
            hard_max
        );
    }

    #[test]
    fn native_detail_min_hfov_makes_the_preview_frame_one_to_one() {
        let geometry = full_geometry();
        let source_density = geometry.full_w / (2.0 * PI);
        for projection in [
            Projection::Rectilinear,
            Projection::Cylindrical,
            Projection::Stereographic,
        ] {
            let hfov = geometry
                .native_detail_min_hfov(projection, 768)
                .expect("native detail limit");
            let view = View::from_euler(0.0, 0.0, 0.0, hfov, Aspect::R16x9)
                .with_projection(projection);
            let plan = geometry.plan_output(&view).expect("native plan");
            assert_eq!(plan.width, 768);
            approx(plan.focal_px, source_density, 1e-6);
        }
    }

    #[test]
    fn pose_seeds_the_horizon_bar_and_initial_orientation() {
        let pose = Pose {
            heading_deg: Some(123.0),
            pitch_deg: Some(2.0),
            roll_deg: Some(5.0),
        };
        let geometry = geometry(8000.0, 4000.0, 8000.0, 4000.0, 0.0, 0.0, pose);
        let view = geometry.initial_view(90.0_f64.to_radians(), Aspect::R16x9);
        let (yaw, pitch, roll) = view.yaw_pitch_roll_rad();
        approx(yaw, 0.0, 1e-9);
        approx(pitch, (-2.0_f64).to_radians(), 1e-9);
        approx(roll, (-5.0_f64).to_radians(), 1e-9);
        approx(geometry.pose.horizon_bar_deg(), 5.0, 1e-9);
    }

    #[test]
    fn partial_crop_initial_view_centres_on_coverage() {
        let pose = Pose {
            heading_deg: Some(123.0),
            pitch_deg: Some(15.0),
            roll_deg: Some(5.0),
        };
        let geometry = geometry(8000.0, 4000.0, 2000.0, 2000.0, 2000.0, 1000.0, pose);
        let view = geometry.initial_view_for_coverage(60.0_f64.to_radians(), Aspect::R16x9);
        let (yaw, pitch, roll) = view.yaw_pitch_roll_rad();
        approx(yaw, (-45.0_f64).to_radians(), 1e-9);
        approx(pitch, 0.0, 1e-9);
        approx(roll, (-5.0_f64).to_radians(), 1e-9);
    }

    #[test]
    fn focal_35mm_and_hfov_round_trip() {
        for aspect in Aspect::ALL {
            let focal = 24.0;
            let hfov = hfov_from_35mm_equiv(focal, aspect).unwrap();
            let back = focal_35mm_equiv_from_hfov(hfov, aspect).unwrap();
            approx(back, focal, 1e-9);
        }
    }

    #[test]
    fn source_mapping_uses_the_crop_origin() {
        let geometry = full_geometry();
        let point = geometry
            .source_point_for_direction(Vec3::new(0.0, 0.0, 1.0))
            .unwrap();
        approx(point.x, 4000.0, 1e-6);
        approx(point.y, 2000.0, 1e-6);
    }
}
