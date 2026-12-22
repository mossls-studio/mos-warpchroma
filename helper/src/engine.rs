// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 MOSSLS

//! Pure-Rust multi-band spectral chromatic warp rendering engine (`mos.warpchroma`).
//!
//! Decoupled from EffectCraft protocol, JSON serialization, I/O, and localization so
//! it can be embedded directly in future `storytold/craft-extensions` targets.

use std::f32::consts::PI;
use std::thread;

pub const MIN_STEPS: usize = 3;
pub const MAX_STEPS: usize = 32;
const PARALLEL_PIXEL_THRESHOLD: usize = 16_384;
const MAX_THREADS: usize = 16;

/// Boundary sampling behavior when warped coordinates fall outside `[0, width - 1] × [0, height - 1]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WrapMode {
    /// Seamless ping-pong reflection (`0, 1, ..., n-1, n-2, ..., 0`).
    Mirror,
    /// Clamp to the nearest edge pixel.
    Clamp,
    /// Tile periodically modulo layer dimensions.
    Repeat,
    /// Treat out-of-bounds samples as transparent black `(0, 0, 0, 0)`.
    Transparent,
}

impl WrapMode {
    pub fn from_index(idx: i32) -> Self {
        match idx {
            1 => WrapMode::Clamp,
            2 => WrapMode::Repeat,
            3 => WrapMode::Transparent,
            _ => WrapMode::Mirror,
        }
    }
}

/// Typed render parameters for a single frame (all spatial quantities in buffer pixels).
#[derive(Clone, Copy, Debug)]
pub struct Params {
    /// Transform pivot in buffer pixel coordinates (layer pixel `(0, 0)` lies at `frame.origin`).
    pub center_px: [f32; 2],
    /// Number of evenly spaced spectral integration bands (`3..=32`).
    pub steps: usize,
    /// Monotonic spectral spacing bias in `[-1.0, 1.0]` (`0.0` = linear).
    pub curve: f32,
    /// Red-end (`t = 0`) Z-distance zoom multiplier around `center_px` (`> 1` zooms out / pulls away).
    pub from_z: f32,
    /// Red-end (`t = 0`) rotation in degrees.
    pub from_rotate_deg: f32,
    /// Red-end (`t = 0`) translation offset in buffer pixels.
    pub from_shift_px: [f32; 2],
    /// Blue-end (`t = 1`) Z-distance zoom multiplier around `center_px`.
    pub to_z: f32,
    /// Blue-end (`t = 1`) rotation in degrees.
    pub to_rotate_deg: f32,
    /// Blue-end (`t = 1`) translation offset in buffer pixels.
    pub to_shift_px: [f32; 2],
    /// Differential radial barrel/pincushion dispersion coefficient (`(t - 0.5) * 2.0 * radial_warp`).
    pub radial_warp: f32,
    /// Normalization radius in buffer pixels for `radial_warp` (typically half layer diagonal).
    pub ref_radius_px: f32,
    /// Chroma/saturation boost percentage in `[-100.0, 200.0]` (`0.0` = unchanged).
    pub color_boost: f32,
    /// Edge sampling policy outside the frame.
    pub wrap_mode: WrapMode,
    /// Keep the original pixel alpha channel (zeroing RGB where original alpha is 0).
    pub preserve_alpha: bool,
    /// Dry/wet blend fraction in `[0.0, 1.0]` (`0.0` = bit-exact identity).
    pub mix: f32,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            center_px: [0.0, 0.0],
            steps: 12,
            curve: 0.0,
            from_z: 1.04,
            from_rotate_deg: 0.0,
            from_shift_px: [0.0, 0.0],
            to_z: 0.96,
            to_rotate_deg: 0.0,
            to_shift_px: [0.0, 0.0],
            radial_warp: 0.0,
            ref_radius_px: 1.0,
            color_boost: 0.0,
            wrap_mode: WrapMode::Mirror,
            preserve_alpha: true,
            mix: 1.0,
        }
    }
}

/// Spectral warp stays strictly inside the layer frame.
pub fn padding(_params: &Params, _scale: f64) -> u32 {
    0
}

#[derive(Clone, Copy, Debug)]
struct StepTransform {
    z: f32,
    cos_a: f32,
    sin_a: f32,
    shift_x: f32,
    shift_y: f32,
    k_radial: f32,
    wr: f32,
    wg: f32,
    wb: f32,
    wa: f32,
}

#[inline]
fn sanitize(v: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

#[inline]
fn raised_cosine(t: f32, center: f32, half_width: f32) -> f32 {
    let u = (t - center) / half_width;
    if u.abs() >= 1.0 {
        0.0
    } else {
        0.5 * (1.0 + (PI * u).cos())
    }
}

/// Compute white-balanced CIE-inspired smooth spectral RGB weights across `steps` bands
/// (`t` evenly spaced in `[0, 1]` from Red end to Blue end).
///
/// Guarantees `∑ w_r = ∑ w_g = ∑ w_b = 1.0` so flat neutral colors remain pure neutral
/// for every valid step count.
pub fn spectral_weights(steps: usize) -> Vec<[f32; 3]> {
    let n = steps.clamp(MIN_STEPS, MAX_STEPS);
    let mut weights = Vec::with_capacity(n);
    let mut sum_r = 0.0_f64;
    let mut sum_g = 0.0_f64;
    let mut sum_b = 0.0_f64;

    let denom = (n - 1) as f32;
    for i in 0..n {
        let t = (i as f32) / denom;
        let r = raised_cosine(t, 0.08, 0.52);
        let g = raised_cosine(t, 0.48, 0.46);
        let b = raised_cosine(t, 0.92, 0.52);
        sum_r += r as f64;
        sum_g += g as f64;
        sum_b += b as f64;
        weights.push([r, g, b]);
    }

    let inv_r = if sum_r > 0.0 { 1.0 / sum_r } else { 0.0 };
    let inv_g = if sum_g > 0.0 { 1.0 / sum_g } else { 0.0 };
    let inv_b = if sum_b > 0.0 { 1.0 / sum_b } else { 0.0 };

    for w in &mut weights {
        w[0] = (w[0] as f64 * inv_r) as f32;
        w[1] = (w[1] as f64 * inv_g) as f32;
        w[2] = (w[2] as f64 * inv_b) as f32;
    }
    weights
}

#[inline]
fn apply_curve(u: f32, curve: f32) -> f32 {
    if u <= 0.0 {
        return 0.0;
    }
    if u >= 1.0 {
        return 1.0;
    }
    let exp = 2.0_f32.powf(-curve.clamp(-1.0, 1.0));
    u.powf(exp)
}

fn build_steps(params: &Params) -> Vec<StepTransform> {
    let n = params.steps.clamp(MIN_STEPS, MAX_STEPS);
    let weights = spectral_weights(n);
    let denom = (n - 1) as f32;

    let curve = sanitize(params.curve).clamp(-1.0, 1.0);
    let from_z = if params.from_z.is_finite() {
        params.from_z.clamp(0.05, 20.0)
    } else {
        1.0
    };
    let to_z = if params.to_z.is_finite() {
        params.to_z.clamp(0.05, 20.0)
    } else {
        1.0
    };
    let from_rot = sanitize(params.from_rotate_deg);
    let to_rot = sanitize(params.to_rotate_deg);
    let from_sx = sanitize(params.from_shift_px[0]);
    let from_sy = sanitize(params.from_shift_px[1]);
    let to_sx = sanitize(params.to_shift_px[0]);
    let to_sy = sanitize(params.to_shift_px[1]);
    let radial = sanitize(params.radial_warp).clamp(-2.0, 2.0);

    let mut steps = Vec::with_capacity(n);
    for (i, w) in weights.iter().enumerate() {
        let u = (i as f32) / denom;
        let t = apply_curve(u, curve);
        let z = from_z + (to_z - from_z) * t;
        let rot_rad = (from_rot + (to_rot - from_rot) * t).to_radians();
        let (sin_a, cos_a) = rot_rad.sin_cos();
        let shift_x = from_sx + (to_sx - from_sx) * t;
        let shift_y = from_sy + (to_sy - from_sy) * t;
        let k_radial = (t - 0.5) * 2.0 * radial;
        let wa = (w[0] + w[1] + w[2]) * (1.0 / 3.0);

        steps.push(StepTransform {
            z,
            cos_a,
            sin_a,
            shift_x,
            shift_y,
            k_radial,
            wr: w[0],
            wg: w[1],
            wb: w[2],
            wa,
        });
    }
    steps
}

#[inline]
fn wrap_index(idx: i64, len: i64, mode: WrapMode) -> Option<usize> {
    if len <= 0 {
        return None;
    }
    match mode {
        WrapMode::Clamp => Some(idx.clamp(0, len - 1) as usize),
        WrapMode::Repeat => Some(idx.rem_euclid(len) as usize),
        WrapMode::Mirror => {
            if len == 1 {
                Some(0)
            } else {
                let period = 2 * (len - 1);
                let m = idx.rem_euclid(period);
                let reflected = if m >= len { period - m } else { m };
                Some(reflected as usize)
            }
        }
        WrapMode::Transparent => {
            if idx < 0 || idx >= len {
                None
            } else {
                Some(idx as usize)
            }
        }
    }
}

#[inline]
fn fetch_pixel(
    src: &[f32],
    width: usize,
    ix: i64,
    iy: i64,
    w_i64: i64,
    h_i64: i64,
    mode: WrapMode,
) -> [f32; 4] {
    let Some(x) = wrap_index(ix, w_i64, mode) else {
        return [0.0; 4];
    };
    let Some(y) = wrap_index(iy, h_i64, mode) else {
        return [0.0; 4];
    };
    let off = (y * width + x) * 4;
    [src[off], src[off + 1], src[off + 2], src[off + 3]]
}

#[inline]
fn wrap_coord_before_floor(v: f32, len: i64, mode: WrapMode) -> (i64, f32) {
    let vd = v as f64;
    match mode {
        WrapMode::Mirror => {
            if len <= 1 {
                return (0, 0.0);
            }
            let period = (2 * (len - 1)) as f64;
            let wrapped = vd.rem_euclid(period);
            let base = wrapped.floor();
            let frac = (wrapped - base) as f32;
            (base as i64, frac)
        }
        WrapMode::Repeat => {
            let period = len as f64;
            let wrapped = vd.rem_euclid(period);
            let base = wrapped.floor();
            let frac = (wrapped - base) as f32;
            (base as i64, frac)
        }
        WrapMode::Clamp | WrapMode::Transparent => {
            let max_c = (len as f64) + 1.0;
            let clamped = vd.clamp(-2.0, max_c);
            let base = clamped.floor();
            let frac = (clamped - base) as f32;
            (base as i64, frac)
        }
    }
}

#[inline]
fn sample_bilinear(
    src: &[f32],
    width: usize,
    height: usize,
    sx: f32,
    sy: f32,
    mode: WrapMode,
) -> [f32; 4] {
    if !sx.is_finite() || !sy.is_finite() {
        return [0.0; 4];
    }
    let w_i64 = width as i64;
    let h_i64 = height as i64;

    if mode == WrapMode::Transparent
        && (sx <= -1.0 || sy <= -1.0 || sx >= width as f32 || sy >= height as f32)
    {
        return [0.0; 4];
    }

    let (x0, fx) = wrap_coord_before_floor(sx, w_i64, mode);
    let (y0, fy) = wrap_coord_before_floor(sy, h_i64, mode);
    let x1 = x0 + 1;
    let y1 = y0 + 1;

    let p00 = fetch_pixel(src, width, x0, y0, w_i64, h_i64, mode);
    let p10 = fetch_pixel(src, width, x1, y0, w_i64, h_i64, mode);
    let p01 = fetch_pixel(src, width, x0, y1, w_i64, h_i64, mode);
    let p11 = fetch_pixel(src, width, x1, y1, w_i64, h_i64, mode);

    let ox = 1.0 - fx;
    let oy = 1.0 - fy;
    let w00 = ox * oy;
    let w10 = fx * oy;
    let w01 = ox * fy;
    let w11 = fx * fy;

    [
        p00[0] * w00 + p10[0] * w10 + p01[0] * w01 + p11[0] * w11,
        p00[1] * w00 + p10[1] * w10 + p01[1] * w01 + p11[1] * w11,
        p00[2] * w00 + p10[2] * w10 + p01[2] * w01 + p11[2] * w11,
        p00[3] * w00 + p10[3] * w10 + p01[3] * w01 + p11[3] * w11,
    ]
}

#[allow(clippy::too_many_arguments)]
fn render_rows(
    src: &[f32],
    dst: &mut [f32],
    width: usize,
    height: usize,
    start_y: usize,
    steps: &[StepTransform],
    center_x: f32,
    center_y: f32,
    inv_ref_r2: f32,
    has_radial: bool,
    sat: f32,
    apply_sat: bool,
    wrap_mode: WrapMode,
    preserve_alpha: bool,
    mix: f32,
) {
    let blend_mix = mix < 1.0 - 1e-6;
    let row_stride = width * 4;

    for (local_y, row_dst) in dst.chunks_exact_mut(row_stride).enumerate() {
        let y = start_y + local_y;
        let dy_base = (y as f32 + 0.5) - center_y;
        let row_src = &src[y * row_stride..(y + 1) * row_stride];

        for x in 0..width {
            let off = x * 4;
            let orig_r = row_src[off];
            let orig_g = row_src[off + 1];
            let orig_b = row_src[off + 2];
            let orig_a = row_src[off + 3];

            if preserve_alpha && orig_a <= 1e-6 {
                row_dst[off] = 0.0;
                row_dst[off + 1] = 0.0;
                row_dst[off + 2] = 0.0;
                row_dst[off + 3] = 0.0;
                continue;
            }

            let dx_base = (x as f32 + 0.5) - center_x;
            let r2_norm = if has_radial {
                (dx_base * dx_base + dy_base * dy_base) * inv_ref_r2
            } else {
                0.0
            };

            let mut acc_r = 0.0_f32;
            let mut acc_g = 0.0_f32;
            let mut acc_b = 0.0_f32;
            let mut acc_a = 0.0_f32;

            for s in steps {
                let (dx, dy) = if has_radial {
                    let rf = (1.0 + s.k_radial * r2_norm).max(0.05);
                    (dx_base * rf, dy_base * rf)
                } else {
                    (dx_base, dy_base)
                };

                let rx = (dx * s.cos_a - dy * s.sin_a) * s.z + s.shift_x;
                let ry = (dx * s.sin_a + dy * s.cos_a) * s.z + s.shift_y;
                let sx = center_x + rx - 0.5;
                let sy = center_y + ry - 0.5;

                let sample = sample_bilinear(src, width, height, sx, sy, wrap_mode);
                acc_r += sample[0] * s.wr;
                acc_g += sample[1] * s.wg;
                acc_b += sample[2] * s.wb;
                acc_a += sample[3] * s.wa;
            }

            let mut out_r = sanitize(acc_r);
            let mut out_g = sanitize(acc_g);
            let mut out_b = sanitize(acc_b);
            let out_a = if preserve_alpha {
                orig_a
            } else {
                sanitize(acc_a).clamp(0.0, 1.0)
            };

            if apply_sat && out_a > 1e-6 {
                // Linear Rec.709 saturation directly in premultiplied space:
                // avoids dividing by small alpha and keeps neutral grays exact.
                let luma = 0.2126 * out_r + 0.7152 * out_g + 0.0722 * out_b;
                out_r = sanitize(luma + (out_r - luma) * sat).max(0.0);
                out_g = sanitize(luma + (out_g - luma) * sat).max(0.0);
                out_b = sanitize(luma + (out_b - luma) * sat).max(0.0);
            }

            if blend_mix {
                out_r = sanitize(orig_r + (out_r - orig_r) * mix);
                out_g = sanitize(orig_g + (out_g - orig_g) * mix);
                out_b = sanitize(orig_b + (out_b - orig_b) * mix);
                let blended_a = sanitize(orig_a + (out_a - orig_a) * mix).clamp(0.0, 1.0);
                row_dst[off] = out_r;
                row_dst[off + 1] = out_g;
                row_dst[off + 2] = out_b;
                row_dst[off + 3] = blended_a;
            } else {
                row_dst[off] = out_r;
                row_dst[off + 1] = out_g;
                row_dst[off + 2] = out_b;
                row_dst[off + 3] = out_a;
            }
        }
    }
}

/// Render `mos.warpchroma` in place on a premultiplied RGBA `f32` buffer.
pub fn render(
    pixels: &mut [f32],
    width: usize,
    height: usize,
    params: &Params,
) -> Result<(), String> {
    let expected = width
        .checked_mul(height)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| "image dimensions overflow usize".to_string())?;
    if pixels.len() < expected {
        return Err(format!(
            "pixel buffer too small: got {} floats, expected at least {expected}",
            pixels.len()
        ));
    }
    if width == 0 || height == 0 {
        return Ok(());
    }

    // Strict bit-exact identity when mix <= 0 or NaN.
    if !params.mix.is_finite() || params.mix <= 0.0 {
        return Ok(());
    }
    let mix = params.mix.clamp(0.0, 1.0);

    // Copy and sanitize source buffer so workers read clean finite premultiplied pixels.
    let mut src = Vec::with_capacity(expected);
    src.extend(pixels[..expected].iter().map(|&v| sanitize(v)));

    let steps = build_steps(params);
    let center_x = if params.center_px[0].is_finite() {
        params.center_px[0]
    } else {
        width as f32 * 0.5
    };
    let center_y = if params.center_px[1].is_finite() {
        params.center_px[1]
    } else {
        height as f32 * 0.5
    };
    let ref_r = if params.ref_radius_px.is_finite() {
        params.ref_radius_px.max(1.0)
    } else {
        0.5 * ((width * width + height * height) as f32).sqrt().max(1.0)
    };
    let inv_ref_r2 = 1.0 / (ref_r * ref_r);
    let has_radial = params.radial_warp.is_finite() && params.radial_warp.abs() > 1e-6;
    let sat = (1.0 + sanitize(params.color_boost).clamp(-100.0, 200.0) / 100.0).max(0.0);
    let apply_sat = (sat - 1.0).abs() > 1e-5;
    let wrap_mode = params.wrap_mode;
    let preserve_alpha = params.preserve_alpha;

    let total_pixels = width * height;
    let num_threads = if total_pixels < PARALLEL_PIXEL_THRESHOLD {
        1
    } else {
        thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .min(MAX_THREADS)
            .min(height)
            .max(1)
    };

    let dst = &mut pixels[..expected];
    if num_threads == 1 {
        render_rows(
            &src,
            dst,
            width,
            height,
            0,
            &steps,
            center_x,
            center_y,
            inv_ref_r2,
            has_radial,
            sat,
            apply_sat,
            wrap_mode,
            preserve_alpha,
            mix,
        );
    } else {
        let rows_per_chunk = height.div_ceil(num_threads);
        let chunk_floats = rows_per_chunk * width * 4;
        thread::scope(|scope| {
            for (chunk_idx, chunk) in dst.chunks_mut(chunk_floats).enumerate() {
                let start_y = chunk_idx * rows_per_chunk;
                let src_ref = &src;
                let steps_ref = &steps;
                scope.spawn(move || {
                    render_rows(
                        src_ref,
                        chunk,
                        width,
                        height,
                        start_y,
                        steps_ref,
                        center_x,
                        center_y,
                        inv_ref_r2,
                        has_radial,
                        sat,
                        apply_sat,
                        wrap_mode,
                        preserve_alpha,
                        mix,
                    );
                });
            }
        });
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_solid(w: usize, h: usize, rgba: [f32; 4]) -> Vec<f32> {
        let mut buf = Vec::with_capacity(w * h * 4);
        for _ in 0..(w * h) {
            buf.extend_from_slice(&rgba);
        }
        buf
    }

    fn make_checker(w: usize, h: usize, cell: usize) -> Vec<f32> {
        let mut buf = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let on = ((x / cell) + (y / cell)) % 2 == 0;
                let c = if on { 1.0 } else { 0.0 };
                buf.extend_from_slice(&[c, c, c, 1.0]);
            }
        }
        buf
    }

    fn make_white_dot(w: usize, h: usize, cx: f32, cy: f32, radius: f32) -> Vec<f32> {
        let mut buf = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let dx = (x as f32 + 0.5) - cx;
                let dy = (y as f32 + 0.5) - cy;
                let v = if dx * dx + dy * dy <= radius * radius {
                    1.0
                } else {
                    0.0
                };
                buf.extend_from_slice(&[v, v, v, v]);
            }
        }
        buf
    }

    #[test]
    fn spectral_weights_are_normalized_and_ordered() {
        for n in MIN_STEPS..=MAX_STEPS {
            let w = spectral_weights(n);
            assert_eq!(w.len(), n);
            let sr: f64 = w.iter().map(|c| c[0] as f64).sum();
            let sg: f64 = w.iter().map(|c| c[1] as f64).sum();
            let sb: f64 = w.iter().map(|c| c[2] as f64).sum();
            assert!((sr - 1.0).abs() < 1e-5, "steps={n} sum_r={sr}");
            assert!((sg - 1.0).abs() < 1e-5, "steps={n} sum_g={sg}");
            assert!((sb - 1.0).abs() < 1e-5, "steps={n} sum_b={sb}");
            for c in &w {
                assert!(c[0] >= 0.0 && c[1] >= 0.0 && c[2] >= 0.0);
            }
            // Red dominates at start, Blue dominates at end.
            assert!(w[0][0] > w[0][1] && w[0][0] > w[0][2]);
            assert!(w[n - 1][2] > w[n - 1][1] && w[n - 1][2] > w[n - 1][0]);
            // Green peaks near the middle.
            let mid = n / 2;
            assert!(w[mid][1] > w[0][1] && w[mid][1] > w[n - 1][1]);
        }
        assert_eq!(spectral_weights(1).len(), MIN_STEPS);
        assert_eq!(spectral_weights(999).len(), MAX_STEPS);
    }

    #[test]
    fn mix_zero_is_bit_exact_identity() {
        let orig = make_checker(32, 32, 4);
        let mut buf = orig.clone();
        let params = Params {
            center_px: [16.0, 16.0],
            from_z: 1.5,
            to_z: 0.6,
            from_rotate_deg: 25.0,
            to_rotate_deg: -18.0,
            from_shift_px: [12.0, -7.0],
            to_shift_px: [-9.0, 11.0],
            radial_warp: 0.4,
            color_boost: 80.0,
            mix: 0.0,
            ..Params::default()
        };
        render(&mut buf, 32, 32, &params).unwrap();
        assert_eq!(
            buf.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            orig.iter().map(|v| v.to_bits()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn from_equals_to_preserves_image_and_flat_white_stays_white() {
        let w = 64;
        let h = 48;
        let orig = make_checker(w, h, 8);
        let mut buf = orig.clone();
        let params = Params {
            center_px: [32.0, 24.0],
            steps: 12,
            curve: 0.35,
            from_z: 1.0,
            to_z: 1.0,
            from_rotate_deg: 0.0,
            to_rotate_deg: 0.0,
            from_shift_px: [0.0, 0.0],
            to_shift_px: [0.0, 0.0],
            radial_warp: 0.0,
            ref_radius_px: 40.0,
            color_boost: 0.0,
            wrap_mode: WrapMode::Mirror,
            preserve_alpha: true,
            mix: 1.0,
        };
        render(&mut buf, w, h, &params).unwrap();
        let max_err = buf
            .iter()
            .zip(orig.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0_f32, f32::max);
        assert!(max_err < 1e-5, "max_err={max_err}");

        // Even with strong warp, flat white remains pure white under Mirror/Clamp/Repeat.
        for mode in [WrapMode::Mirror, WrapMode::Clamp, WrapMode::Repeat] {
            let mut white = make_solid(w, h, [1.0, 1.0, 1.0, 1.0]);
            let p_warp = Params {
                from_z: 1.35,
                to_z: 0.72,
                from_rotate_deg: 12.0,
                to_rotate_deg: -12.0,
                from_shift_px: [15.0, -8.0],
                to_shift_px: [-10.0, 14.0],
                radial_warp: 0.35,
                color_boost: 100.0,
                wrap_mode: mode,
                ..params
            };
            render(&mut white, w, h, &p_warp).unwrap();
            for px in white.chunks_exact(4) {
                for &c in px {
                    assert!((c - 1.0).abs() < 1e-4, "mode={mode:?} pixel={px:?}");
                }
            }
        }
    }

    #[test]
    fn chromatic_shift_separates_red_and_blue_in_expected_directions() {
        let w = 96;
        let h = 48;
        // Vertical white bar centered at x=48..56 on opaque black.
        let mut buf = make_solid(w, h, [0.0, 0.0, 0.0, 1.0]);
        for y in 0..h {
            for x in 46..50 {
                let off = (y * w + x) * 4;
                buf[off] = 1.0;
                buf[off + 1] = 1.0;
                buf[off + 2] = 1.0;
            }
        }
        // Source shift: from_shift = +10 samples right -> red appears at x ~ 38.
        // to_shift = -10 samples left -> blue appears at x ~ 58.
        let params = Params {
            center_px: [48.0, 24.0],
            steps: 16,
            from_z: 1.0,
            to_z: 1.0,
            from_shift_px: [10.0, 0.0],
            to_shift_px: [-10.0, 0.0],
            ref_radius_px: 54.0,
            wrap_mode: WrapMode::Clamp,
            preserve_alpha: true,
            mix: 1.0,
            ..Params::default()
        };
        render(&mut buf, w, h, &params).unwrap();

        let left_off = (24 * w + 38) * 4;
        let right_off = (24 * w + 58) * 4;
        assert!(
            buf[left_off] > buf[left_off + 2] + 0.15,
            "expected red on left: {:?}",
            &buf[left_off..left_off + 4]
        );
        assert!(
            buf[right_off + 2] > buf[right_off] + 0.15,
            "expected blue on right: {:?}",
            &buf[right_off..right_off + 4]
        );
    }

    #[test]
    fn zoom_rotation_radial_curve_and_saturation_all_produce_valid_separation() {
        let w = 160;
        let h = 160;
        let orig = make_checker(w, h, 16);

        // Zoom + rotate separation (also exercises multithreaded path since 160*160 >= 16384).
        let mut a = orig.clone();
        let pa = Params {
            center_px: [80.0, 80.0],
            steps: 12,
            from_z: 1.08,
            to_z: 0.92,
            from_rotate_deg: 4.0,
            to_rotate_deg: -4.0,
            ref_radius_px: 113.0,
            ..Params::default()
        };
        render(&mut a, w, h, &pa).unwrap();
        let max_chroma_a = a
            .chunks_exact(4)
            .map(|p| (p[0] - p[2]).abs())
            .fold(0.0_f32, f32::max);
        assert!(max_chroma_a > 0.3, "expected chroma separation: {max_chroma_a}");

        // Color boost amplifies chroma separation.
        let mut b = orig.clone();
        let pb = Params {
            color_boost: 100.0,
            ..pa
        };
        render(&mut b, w, h, &pb).unwrap();
        let sum_chroma_a: f64 = a.chunks_exact(4).map(|p| (p[0] - p[2]).abs() as f64).sum();
        let sum_chroma_b: f64 = b.chunks_exact(4).map(|p| (p[0] - p[2]).abs() as f64).sum();
        assert!(
            sum_chroma_b > sum_chroma_a * 1.2,
            "boost should amplify chroma: a={sum_chroma_a}, b={sum_chroma_b}"
        );

        // Curve bias changes output when From != To.
        let mut c = orig.clone();
        let pc = Params {
            curve: 0.8,
            ..pa
        };
        render(&mut c, w, h, &pc).unwrap();
        let diff_curve: f32 = a
            .iter()
            .zip(c.iter())
            .map(|(x, y)| (x - y).abs())
            .fold(0.0_f32, f32::max);
        assert!(diff_curve > 0.05, "curve should shift spectral blend: {diff_curve}");

        // Radial warp alone produces lens chromatic dispersion.
        let mut d = orig;
        let pd = Params {
            center_px: [80.0, 80.0],
            steps: 12,
            from_z: 1.0,
            to_z: 1.0,
            radial_warp: 0.25,
            ref_radius_px: 113.0,
            ..Params::default()
        };
        render(&mut d, w, h, &pd).unwrap();
        let max_chroma_d = d
            .chunks_exact(4)
            .map(|p| (p[0] - p[2]).abs())
            .fold(0.0_f32, f32::max);
        assert!(max_chroma_d > 0.2, "radial warp should separate chroma: {max_chroma_d}");
    }

    #[test]
    fn wrap_modes_behave_distinctly() {
        let w = 40;
        let h = 40;
        // Horizontal gradient left=red, right=blue (alpha=1).
        let mut base = vec![0.0_f32; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let u = x as f32 / (w - 1) as f32;
                let off = (y * w + x) * 4;
                base[off] = 1.0 - u;
                base[off + 1] = 0.2;
                base[off + 2] = u;
                base[off + 3] = 1.0;
            }
        }
        // Shift left by 10 px so x=0..9 samples negative x coordinates (-10..-1).
        let run = |mode: WrapMode| {
            let mut buf = base.clone();
            let p = Params {
                center_px: [20.0, 20.0],
                steps: 6,
                from_z: 1.0,
                to_z: 1.0,
                from_shift_px: [-10.0, 0.0],
                to_shift_px: [-10.0, 0.0],
                wrap_mode: mode,
                preserve_alpha: false,
                mix: 1.0,
                ..Params::default()
            };
            render(&mut buf, w, h, &p).unwrap();
            [buf[0], buf[1], buf[2], buf[3]]
        };

        let p_mirror = run(WrapMode::Mirror);
        let p_clamp = run(WrapMode::Clamp);
        let p_repeat = run(WrapMode::Repeat);
        let p_trans = run(WrapMode::Transparent);

        // Clamp gets x=0 (pure red).
        assert!(p_clamp[0] > 0.98 && p_clamp[2] < 0.02, "clamp={p_clamp:?}");
        // Mirror reflects to x=10 (reddish-purple).
        assert!(p_mirror[0] > 0.65 && p_mirror[2] > 0.20, "mirror={p_mirror:?}");
        // Repeat wraps to x=30 (bluish).
        assert!(p_repeat[2] > 0.65 && p_repeat[0] < 0.35, "repeat={p_repeat:?}");
        // Transparent yields zero.
        assert_eq!(p_trans, [0.0, 0.0, 0.0, 0.0], "transparent={p_trans:?}");
    }

    #[test]
    fn preserve_alpha_and_hdr_nan_sanitization() {
        let w = 64;
        let h = 64;
        let dot = make_white_dot(w, h, 32.0, 32.0, 12.0);
        let p_base = Params {
            center_px: [32.0, 32.0],
            steps: 12,
            from_z: 1.25,
            to_z: 0.78,
            ref_radius_px: 45.0,
            preserve_alpha: true,
            mix: 1.0,
            ..Params::default()
        };

        // preserve_alpha = true: corners (orig_a == 0) remain exact zero.
        let mut kept = dot.clone();
        render(&mut kept, w, h, &p_base).unwrap();
        assert_eq!(&kept[0..4], &[0.0, 0.0, 0.0, 0.0]);
        for (dst, src) in kept.chunks_exact(4).zip(dot.chunks_exact(4)) {
            assert_eq!(dst[3], src[3]);
            if src[3] == 0.0 {
                assert_eq!(dst, &[0.0, 0.0, 0.0, 0.0]);
            }
        }

        // preserve_alpha = false: dispersion spills cleanly into transparent region around dot.
        let mut expanded = dot;
        render(
            &mut expanded,
            w,
            h,
            &Params {
                preserve_alpha: false,
                ..p_base
            },
        )
        .unwrap();
        let outer_off = (32 * w + 46) * 4;
        assert!(
            expanded[outer_off + 3] > 0.01 && expanded[outer_off + 2] > 0.01,
            "expected outer dispersion halo: {:?}",
            &expanded[outer_off..outer_off + 4]
        );

        // HDR values > 1.0 preserved, NaN/Inf sanitized to 0.
        let mut hdr = make_solid(16, 16, [2.5, 1.5, 0.5, 1.0]);
        hdr[0] = f32::NAN;
        hdr[1] = f32::INFINITY;
        hdr[2] = f32::NEG_INFINITY;
        render(
            &mut hdr,
            16,
            16,
            &Params {
                center_px: [8.0, 8.0],
                from_z: 1.0,
                to_z: 1.0,
                preserve_alpha: true,
                mix: 1.0,
                ..Params::default()
            },
        )
        .unwrap();
        assert!(hdr.iter().all(|v| v.is_finite()));
        assert!((hdr[16] - 2.5).abs() < 1e-4);
    }

    #[test]
    fn buffer_size_mismatch_and_origin_offset_center() {
        let mut tiny = vec![0.0_f32; 8];
        assert!(render(&mut tiny, 4, 4, &Params::default()).is_err());

        // Center already in buffer pixels (shifted as if frame.origin = [20, 10]).
        let w = 64;
        let h = 48;
        let mut buf = make_solid(w, h, [0.0, 0.0, 0.0, 1.0]);
        // Small white square centered at buffer pixel (40, 24).
        for y in 22..26 {
            for x in 38..42 {
                let off = (y * w + x) * 4;
                buf[off] = 1.0;
                buf[off + 1] = 1.0;
                buf[off + 2] = 1.0;
            }
        }
        let p = Params {
            center_px: [40.0, 24.0],
            steps: 12,
            from_z: 1.2,
            to_z: 0.8,
            ref_radius_px: 40.0,
            ..Params::default()
        };
        render(&mut buf, w, h, &p).unwrap();
        // Symmetric around x=40: (40 - 4) and (40 + 3) match.
        let l = (24 * w + 36) * 4;
        let r = (24 * w + 43) * 4;
        assert!((buf[l] - buf[r]).abs() < 1e-4);
        assert!((buf[l + 2] - buf[r + 2]).abs() < 1e-4);
    }
}
