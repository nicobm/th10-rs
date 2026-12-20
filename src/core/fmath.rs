//! Pinned math helpers for the x87/MSVC 7.1 behaviour used by TH10.

pub const PI: f32 = 3.1415927;
pub const TWO_PI: f32 = 6.2831855;

pub fn sin_f(a: f32) -> f32 {
    libm::sin(f64::from(a)) as f32
}

pub fn cos_f(a: f32) -> f32 {
    libm::cos(f64::from(a)) as f32
}

pub fn tan_f(a: f32) -> f32 {
    libm::tan(f64::from(a)) as f32
}

pub fn acos_f(a: f32) -> f32 {
    libm::acos(f64::from(a)) as f32
}

pub fn atan_f(a: f32) -> f32 {
    libm::atan(f64::from(a)) as f32
}

pub fn atan2_f(y: f32, x: f32) -> f32 {
    libm::atan2(f64::from(y), f64::from(x)) as f32
}

pub fn fmod_f(a: f32, b: f32) -> f32 {
    libm::fmodf(a, b)
}

pub fn sqrt_f(a: f32) -> f32 {
    libm::sqrtf(a)
}

pub fn floor_f(a: f32) -> f32 {
    libm::floorf(a)
}

/// `__ftol2` truncation helper. VC7.1 truncates toward zero and preserves the
/// wrapped 32-bit result on out-of-range values; in-range behaviour is `as i32`.
pub fn ftol(a: f32) -> i32 {
    a as i32
}

/// `AddNormalizeAngle` (TH10 0x44BC10): adds delta and wraps to [-pi, pi].
pub fn add_normalize_angle(mut angle: f32, delta: f32) -> f32 {
    let mut i = 0;
    angle += delta;
    while angle > PI {
        angle -= TWO_PI;
        if i > 32 {
            break;
        }
        i += 1;
    }
    while angle < -PI {
        angle += TWO_PI;
        if i > 32 {
            break;
        }
        i += 1;
    }
    angle
}

/// `CalculateAnmInterpolation` (TH10 0x44C350).
pub fn calculate_anm_interpolation(mode: i32, current: f32, duration: f32) -> f32 {
    let mut value = current / duration;
    match mode {
        1 => value * value,
        4 => 1.0 - (1.0 - value) * (1.0 - value),
        2 => value * value * value,
        5 => 1.0 - (1.0 - value) * (1.0 - value) * (1.0 - value),
        3 => value * value * value * value,
        6 => 1.0 - (1.0 - value) * (1.0 - value) * (1.0 - value) * (1.0 - value),
        9 => {
            value += value;
            if value < 1.0 {
                value * value * 0.5
            } else {
                (2.0 - (2.0 - value) * (2.0 - value)) * 0.5
            }
        }
        12 => {
            value += value;
            if value < 1.0 {
                0.5 - (1.0 - value) * (1.0 - value) * 0.5
            } else {
                value -= 1.0;
                value * value * 0.5 + 0.5
            }
        }
        10 => {
            value += value;
            if value < 1.0 {
                value * value * value * 0.5
            } else {
                (2.0 - (2.0 - value) * (2.0 - value) * (2.0 - value)) * 0.5
            }
        }
        13 => {
            value += value;
            if value < 1.0 {
                0.5 - (1.0 - value) * (1.0 - value) * (1.0 - value) * 0.5
            } else {
                (value - 1.0) * (value - 1.0) * (value - 1.0) * 0.5 + 0.5
            }
        }
        11 => {
            value += value;
            if value < 1.0 {
                value * value * value * value * 0.5
            } else {
                (2.0
                    - (2.0 - value)
                        * (2.0 - value)
                        * (2.0 - value)
                        * (2.0 - value))
                    * 0.5
            }
        }
        14 => {
            value += value;
            if value < 1.0 {
                0.5
                    - (1.0 - value)
                        * (1.0 - value)
                        * (1.0 - value)
                        * (1.0 - value)
                        * 0.5
            } else {
                (value - 1.0)
                    * (value - 1.0)
                    * (value - 1.0)
                    * (value - 1.0)
                    * 0.5
                    + 0.5
            }
        }
        15 => 0.0,
        16 => 1.0,
        _ => value,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn angle_wraps_are_bounded() {
        for i in -100..=100 {
            let a = i as f32 * 0.37;
            let r = add_normalize_angle(a, 0.0);
            assert!(r <= PI + 1e-5 && r >= -PI - 1e-5);
        }
        assert!((add_normalize_angle(PI, 0.5) - (PI + 0.5 - TWO_PI)).abs() < 1e-4);
    }

    #[test]
    fn interpolation_endpoints() {
        assert_eq!(calculate_anm_interpolation(15, 2.0, 5.0), 0.0);
        assert_eq!(calculate_anm_interpolation(16, 2.0, 5.0), 1.0);
        assert_eq!(calculate_anm_interpolation(0, 2.0, 4.0), 0.5);
        assert!((calculate_anm_interpolation(1, 2.0, 4.0) - 0.25).abs() < 1e-6);
    }
}
