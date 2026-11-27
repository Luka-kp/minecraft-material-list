//! Tiny affine math used by the icon renderer.

pub type V3 = [f32; 3];

/// Row-major 3x4 affine matrix: p' = M[0..3][0..3] * p + M[..][3].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat(pub [[f32; 4]; 3]);

impl Mat {
    pub const IDENTITY: Mat = Mat([[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]);

    pub fn translate(t: V3) -> Mat {
        let mut m = Mat::IDENTITY;
        m.0[0][3] = t[0];
        m.0[1][3] = t[1];
        m.0[2][3] = t[2];
        m
    }

    pub fn scale(s: V3) -> Mat {
        Mat([[s[0], 0.0, 0.0, 0.0], [0.0, s[1], 0.0, 0.0], [0.0, 0.0, s[2], 0.0]])
    }

    pub fn rot_x(deg: f32) -> Mat {
        let (s, c) = deg.to_radians().sin_cos();
        Mat([[1.0, 0.0, 0.0, 0.0], [0.0, c, -s, 0.0], [0.0, s, c, 0.0]])
    }

    pub fn rot_y(deg: f32) -> Mat {
        let (s, c) = deg.to_radians().sin_cos();
        Mat([[c, 0.0, s, 0.0], [0.0, 1.0, 0.0, 0.0], [-s, 0.0, c, 0.0]])
    }

    pub fn rot_z(deg: f32) -> Mat {
        let (s, c) = deg.to_radians().sin_cos();
        Mat([[c, -s, 0.0, 0.0], [s, c, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]])
    }

    /// Quaternion [x, y, z, w] to rotation matrix.
    pub fn quat(q: [f32; 4]) -> Mat {
        let len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
        if len < 1e-6 {
            return Mat::IDENTITY;
        }
        let [x, y, z, w] = [q[0] / len, q[1] / len, q[2] / len, q[3] / len];
        Mat([
            [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w), 0.0],
            [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w), 0.0],
            [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y), 0.0],
        ])
    }

    /// Axis-angle (radians) rotation.
    pub fn axis_angle(axis: V3, angle: f32) -> Mat {
        let len = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt().max(1e-6);
        let half = angle * 0.5;
        let s = half.sin() / len;
        Mat::quat([axis[0] * s, axis[1] * s, axis[2] * s, half.cos()])
    }

    pub fn mul(&self, o: &Mat) -> Mat {
        let a = &self.0;
        let b = &o.0;
        let mut r = [[0.0f32; 4]; 3];
        for i in 0..3 {
            for j in 0..4 {
                let mut v = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
                if j == 3 {
                    v += a[i][3];
                }
                r[i][j] = v;
            }
        }
        Mat(r)
    }

    pub fn apply(&self, p: V3) -> V3 {
        let m = &self.0;
        [
            m[0][0] * p[0] + m[0][1] * p[1] + m[0][2] * p[2] + m[0][3],
            m[1][0] * p[0] + m[1][1] * p[1] + m[1][2] * p[2] + m[1][3],
            m[2][0] * p[0] + m[2][1] * p[1] + m[2][2] * p[2] + m[2][3],
        ]
    }

    /// Transforms a direction (no translation).
    #[allow(dead_code)]
    pub fn apply_dir(&self, p: V3) -> V3 {
        let m = &self.0;
        [
            m[0][0] * p[0] + m[0][1] * p[1] + m[0][2] * p[2],
            m[1][0] * p[0] + m[1][1] * p[1] + m[1][2] * p[2],
            m[2][0] * p[0] + m[2][1] * p[1] + m[2][2] * p[2],
        ]
    }
}

pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

pub fn normalize(a: V3) -> V3 {
    let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    if l < 1e-9 { [0.0, 0.0, 0.0] } else { [a[0] / l, a[1] / l, a[2] / l] }
}

/// Parses a vanilla `transformation` object (or 16-float matrix) into a matrix.
pub fn parse_transformation(v: &serde_json::Value) -> Mat {
    if let Some(arr) = v.as_array() {
        if arr.len() == 16 {
            let f: Vec<f32> = arr.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect();
            // JOML/vanilla serializes row-major.
            return Mat([
                [f[0], f[1], f[2], f[3]],
                [f[4], f[5], f[6], f[7]],
                [f[8], f[9], f[10], f[11]],
            ]);
        }
        return Mat::IDENTITY;
    }
    let vec3 = |key: &str, def: f32| -> V3 {
        v.get(key)
            .and_then(|a| a.as_array())
            .map(|a| {
                let g = |i: usize| a.get(i).and_then(|x| x.as_f64()).unwrap_or(def as f64) as f32;
                [g(0), g(1), g(2)]
            })
            .unwrap_or([def, def, def])
    };
    let rot = |key: &str| -> Mat {
        match v.get(key) {
            Some(serde_json::Value::Array(a)) if a.len() == 4 => {
                let g = |i: usize| a[i].as_f64().unwrap_or(0.0) as f32;
                Mat::quat([g(0), g(1), g(2), g(3)])
            }
            Some(obj @ serde_json::Value::Object(_)) => {
                let angle = obj.get("angle").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
                let axis = obj
                    .get("axis")
                    .and_then(|a| a.as_array())
                    .map(|a| {
                        let g = |i: usize| a.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
                        [g(0), g(1), g(2)]
                    })
                    .unwrap_or([0.0, 1.0, 0.0]);
                Mat::axis_angle(axis, angle)
            }
            _ => Mat::IDENTITY,
        }
    };
    Mat::translate(vec3("translation", 0.0))
        .mul(&rot("left_rotation"))
        .mul(&Mat::scale(vec3("scale", 1.0)))
        .mul(&rot("right_rotation"))
}
