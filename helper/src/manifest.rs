// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 MOSSLS

//! EffectCraft API 2 manifest definition and flat-parameter mapping for `mos.warpchroma`.

use crate::engine::{self, Params, WrapMode, MAX_STEPS, MIN_STEPS};

pub const EFFECT_ID: &str = "mos.warpchroma";
pub const EFFECT_VERSION: &str = "1.0.0";

// Flat parameter indices (17 f64 slots across 16 parameters)
pub const I_CENTER_X: usize = 0;
pub const I_CENTER_Y: usize = 1;
pub const I_STEPS: usize = 2;
pub const I_CURVE: usize = 3;

pub const I_FROM_Z: usize = 4;
pub const I_FROM_ROTATE: usize = 5;
pub const I_FROM_SHIFT_X: usize = 6;
pub const I_FROM_SHIFT_Y: usize = 7;

pub const I_TO_Z: usize = 8;
pub const I_TO_ROTATE: usize = 9;
pub const I_TO_SHIFT_X: usize = 10;
pub const I_TO_SHIFT_Y: usize = 11;

pub const I_RADIAL_WARP: usize = 12;
pub const I_COLOR_BOOST: usize = 13;

pub const I_WRAP_MODE: usize = 14;
pub const I_PRESERVE_ALPHA: usize = 15;
pub const I_MIX: usize = 16;

#[allow(dead_code)]
pub const FLAT_LEN: usize = 17;

pub fn manifest() -> serde_json::Value {
    serde_json::json!({
        "api": 2,
        "id": EFFECT_ID,
        "name": "mos_色散扭曲",
        "category": "MOS 形变",
        "version": EFFECT_VERSION,
        "author": "MOSSLS",
        "description": "多波段光谱色散扭曲：对红端 (From) 与蓝端 (To) 独立配置缩放距离、旋转与偏移，中间光谱使用白平衡归一化曲线平滑积分，支持镜头径向色散、色度增强与边缘拼贴模式。",
        "params": [
            {"id": "center", "name": "扭曲中心", "type": "point", "default": [0.5, 0.5]},
            {"id": "steps", "name": "光谱步数", "type": "slider", "default": 12, "min": MIN_STEPS, "max": MAX_STEPS, "integer": true, "decimals": 0},
            {"id": "curve", "name": "光谱曲线偏移", "type": "slider", "default": 0.0, "min": -1.0, "max": 1.0, "decimals": 2},

            {"id": "from_z", "name": "缩放距离 (Z Dist)", "type": "slider", "default": 1.04, "min": 0.1, "max": 5.0, "sliderMin": 0.5, "sliderMax": 2.0, "decimals": 3, "group": "红端 (From)"},
            {"id": "from_rotate", "name": "旋转角度", "type": "angle", "default": 0.0, "group": "红端 (From)"},
            {"id": "from_shift_x", "name": "X 偏移 px", "type": "slider", "default": 0.0, "min": -2000.0, "max": 2000.0, "sliderMin": -200.0, "sliderMax": 200.0, "decimals": 1, "group": "红端 (From)"},
            {"id": "from_shift_y", "name": "Y 偏移 px", "type": "slider", "default": 0.0, "min": -2000.0, "max": 2000.0, "sliderMin": -200.0, "sliderMax": 200.0, "decimals": 1, "group": "红端 (From)"},

            {"id": "to_z", "name": "缩放距离 (Z Dist)", "type": "slider", "default": 0.96, "min": 0.1, "max": 5.0, "sliderMin": 0.5, "sliderMax": 2.0, "decimals": 3, "group": "蓝端 (To)"},
            {"id": "to_rotate", "name": "旋转角度", "type": "angle", "default": 0.0, "group": "蓝端 (To)"},
            {"id": "to_shift_x", "name": "X 偏移 px", "type": "slider", "default": 0.0, "min": -2000.0, "max": 2000.0, "sliderMin": -200.0, "sliderMax": 200.0, "decimals": 1, "group": "蓝端 (To)"},
            {"id": "to_shift_y", "name": "Y 偏移 px", "type": "slider", "default": 0.0, "min": -2000.0, "max": 2000.0, "sliderMin": -200.0, "sliderMax": 200.0, "decimals": 1, "group": "蓝端 (To)"},

            {"id": "radial_warp", "name": "径向镜头色散", "type": "slider", "default": 0.0, "min": -1.0, "max": 1.0, "sliderMin": -0.5, "sliderMax": 0.5, "decimals": 3, "group": "光谱与镜头"},
            {"id": "color_boost", "name": "色度增强 %", "type": "slider", "default": 0.0, "min": -100.0, "max": 200.0, "sliderMin": -100.0, "sliderMax": 100.0, "decimals": 1, "group": "光谱与镜头"},

            {"id": "wrap_mode", "name": "边缘模式", "type": "popup", "options": ["镜像边缘 (Mirror)", "边缘延展 (Clamp)", "平铺重复 (Repeat)", "透明边界 (Transparent)"], "default": 0, "group": "采样与输出"},
            {"id": "preserve_alpha", "name": "保持原 Alpha", "type": "checkbox", "default": true, "group": "采样与输出"},
            {"id": "mix", "name": "总体混合 %", "type": "slider", "default": 100.0, "min": 0.0, "max": 100.0, "decimals": 1, "group": "采样与输出"}
        ]
    })
}

#[inline]
fn get_f64(flat: &[f64], idx: usize, default: f64) -> f64 {
    flat.get(idx)
        .copied()
        .filter(|v| v.is_finite())
        .unwrap_or(default)
}

/// Convert EffectCraft API 2 flattened parameter array into typed `engine::Params`.
///
/// Note: `point` coordinates (`center`) arrive already in buffer pixels relative to `frame.origin`.
/// Pixel-distance parameters (`from_shift_*`, `to_shift_*`) arrive in layer pixels and are scaled
/// by `scale` here.
pub fn parse_params(
    flat: &[f64],
    _texts: &[String],
    origin: [f64; 2],
    layer_size: [f64; 2],
    scale: f64,
) -> Params {
    let eff_scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let lw = (layer_size[0].max(1.0)) * eff_scale;
    let lh = (layer_size[1].max(1.0)) * eff_scale;
    let default_cx = origin[0] + lw * 0.5;
    let default_cy = origin[1] + lh * 0.5;

    let center_px = [
        get_f64(flat, I_CENTER_X, default_cx) as f32,
        get_f64(flat, I_CENTER_Y, default_cy) as f32,
    ];
    let steps = (get_f64(flat, I_STEPS, 12.0).round() as i32).clamp(MIN_STEPS as i32, MAX_STEPS as i32)
        as usize;
    let curve = get_f64(flat, I_CURVE, 0.0).clamp(-1.0, 1.0) as f32;

    let from_z = get_f64(flat, I_FROM_Z, 1.04).clamp(0.1, 5.0) as f32;
    let from_rotate_deg = get_f64(flat, I_FROM_ROTATE, 0.0) as f32;
    let from_shift_px = [
        (get_f64(flat, I_FROM_SHIFT_X, 0.0) * eff_scale) as f32,
        (get_f64(flat, I_FROM_SHIFT_Y, 0.0) * eff_scale) as f32,
    ];

    let to_z = get_f64(flat, I_TO_Z, 0.96).clamp(0.1, 5.0) as f32;
    let to_rotate_deg = get_f64(flat, I_TO_ROTATE, 0.0) as f32;
    let to_shift_px = [
        (get_f64(flat, I_TO_SHIFT_X, 0.0) * eff_scale) as f32,
        (get_f64(flat, I_TO_SHIFT_Y, 0.0) * eff_scale) as f32,
    ];

    let radial_warp = get_f64(flat, I_RADIAL_WARP, 0.0).clamp(-1.0, 1.0) as f32;
    let ref_radius_px = (0.5 * (lw * lw + lh * lh).sqrt()).max(1.0) as f32;
    let color_boost = get_f64(flat, I_COLOR_BOOST, 0.0).clamp(-100.0, 200.0) as f32;

    let wrap_mode = WrapMode::from_index(get_f64(flat, I_WRAP_MODE, 0.0).round() as i32);
    let preserve_alpha = get_f64(flat, I_PRESERVE_ALPHA, 1.0) >= 0.5;
    let mix = (get_f64(flat, I_MIX, 100.0) / 100.0).clamp(0.0, 1.0) as f32;

    Params {
        center_px,
        steps,
        curve,
        from_z,
        from_rotate_deg,
        from_shift_px,
        to_z,
        to_rotate_deg,
        to_shift_px,
        radial_warp,
        ref_radius_px,
        color_boost,
        wrap_mode,
        preserve_alpha,
        mix,
    }
}

#[allow(dead_code)]
pub fn padding_from_flat(flat: &[f64], scale: f64) -> u32 {
    let params = parse_params(flat, &[], [0.0, 0.0], [1.0, 1.0], scale);
    engine::padding(&params, scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_slider_and_popup_bounds_are_valid() {
        let m = manifest();
        assert_eq!(m["api"], 2);
        assert_eq!(m["id"], EFFECT_ID);
        let params = m["params"].as_array().unwrap();
        let mut flat_count = 0usize;
        for p in params {
            match p["type"].as_str().unwrap() {
                "slider" => {
                    let min = p["min"].as_f64().unwrap();
                    let def = p["default"].as_f64().unwrap();
                    let max = p["max"].as_f64().unwrap();
                    assert!(min <= def && def <= max, "invalid slider {}", p["id"]);
                    if let (Some(smin), Some(smax)) =
                        (p.get("sliderMin").and_then(|v| v.as_f64()), p.get("sliderMax").and_then(|v| v.as_f64()))
                    {
                        assert!(smin <= smax, "invalid slider range {}", p["id"]);
                    }
                    flat_count += 1;
                }
                "angle" | "checkbox" | "layer" => flat_count += 1,
                "popup" => {
                    let opts = p["options"].as_array().unwrap();
                    let def = p["default"].as_i64().unwrap();
                    assert!(def >= 0 && (def as usize) < opts.len());
                    flat_count += 1;
                }
                "point" => flat_count += 2,
                "point3" => flat_count += 3,
                "color" => flat_count += 4,
                "text" | "hidden" => {}
                other => panic!("unexpected type {other}"),
            }
        }
        assert_eq!(flat_count, FLAT_LEN);
    }

    #[test]
    fn parse_params_scales_shifts_and_keeps_center_in_buffer_px() {
        let flat = vec![
            120.0, 90.0, // center already in buffer px
            16.0, -0.5, // steps, curve
            1.1, 5.0, 20.0, -10.0, // from
            0.9, -5.0, -30.0, 15.0, // to
            0.2, 50.0, // radial, color_boost
            2.0, 0.0, 75.0, // wrap=Repeat, preserve_alpha=false, mix=75%
        ];
        let p = parse_params(&flat, &[], [10.0, 20.0], [1920.0, 1080.0], 0.5);
        assert_eq!(p.center_px, [120.0, 90.0]);
        assert_eq!(p.steps, 16);
        assert!((p.curve + 0.5).abs() < 1e-6);
        assert_eq!(p.from_shift_px, [10.0, -5.0]);
        assert_eq!(p.to_shift_px, [-15.0, 7.5]);
        assert_eq!(p.wrap_mode, WrapMode::Repeat);
        assert!(!p.preserve_alpha);
        assert!((p.mix - 0.75).abs() < 1e-6);
        // Half diagonal of 960x540 buffer.
        assert!((p.ref_radius_px - 0.5 * (960.0_f32 * 960.0 + 540.0 * 540.0).sqrt()).abs() < 0.1);
    }
}
